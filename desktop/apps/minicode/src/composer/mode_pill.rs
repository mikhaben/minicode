use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::motion::CubicBezier;
use minicode_ui::redraw::repaint_next_frame;
use minicode_ui::sweep::{Band, glint_high, sweep};
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_11, TextStep, TypeScaled};

const PILL_HEIGHT: f32 = 26.;
const PILL_PAD: f32 = 6.;
const PILL_GAP: f32 = 4.;
const PILL_TEXT: TextStep = PX_11;
const PILL_ICON: f32 = 14.;
const PILL_CLEAR: f32 = 12.;
const LINK_FILL: f32 = 0.1;
const LINK_HOVER: f32 = 0.15;
const GLINT: Duration = Duration::from_millis(900);
const GLINT_EASE: CubicBezier = CubicBezier::new(0., 0., 0.58, 1.);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ModeLook {
    Quiet,
    Dashed,
    Link,
}

type Clear = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub(super) struct ModePill {
    id: &'static str,
    icon: HugeIcon,
    label: SharedString,
    clear_label: SharedString,
    look: ModeLook,
    clear: Clear,
}

impl ModePill {
    pub(super) fn new(
        id: &'static str,
        icon: HugeIcon,
        label: impl Into<SharedString>,
        clear_label: impl Into<SharedString>,
        look: ModeLook,
        clear: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id,
            icon,
            label: label.into(),
            clear_label: clear_label.into(),
            look,
            clear: Rc::new(clear),
        }
    }
}

fn glint(id: &'static str, label: &SharedString, window: &mut Window, cx: &mut App) -> Option<f32> {
    let shown = *window
        .use_keyed_state(
            ElementId::Name(format!("{id}-{label}").into()),
            cx,
            |_, _| Instant::now(),
        )
        .read(cx);
    if minicode_ui::motion::still(cx).is_some() {
        return None;
    }
    let progress = glint_at(shown.elapsed())?;
    repaint_next_frame(window);
    Some(progress)
}

fn glint_at(elapsed: Duration) -> Option<f32> {
    let progress = elapsed.as_secs_f32() / GLINT.as_secs_f32();
    (progress < 1.).then(|| GLINT_EASE.at(progress))
}

impl RenderOnce for ModePill {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *theme(cx);
        let (ink, fill, hover, hover_ink) = match self.look {
            ModeLook::Quiet => (
                theme.text_secondary,
                theme.fill_subtle,
                theme.fill_control,
                theme.text_secondary,
            ),
            ModeLook::Dashed => (
                theme.text_secondary,
                theme.fill_subtle,
                theme.fill_control,
                theme.text,
            ),
            ModeLook::Link => (
                theme.link,
                theme.link.opacity(LINK_FILL),
                theme.link.opacity(LINK_HOVER),
                theme.link,
            ),
        };
        let label = match glint(self.id, &self.label, window, cx) {
            Some(progress) => sweep(
                self.label.clone(),
                ink,
                glint_high(ink),
                Band::glint(progress),
            )
            .into_any_element(),
            None => div().child(self.label.clone()).into_any_element(),
        };
        let clear = self.clear;
        let icon = |glyph: HugeIcon, size: f32| {
            Icon::new(glyph, px(size), ink).group_hover_color(self.id, hover_ink)
        };
        div()
            .id(self.id)
            .group(self.id)
            .debug_selector(|| self.id.to_owned())
            .flex()
            .flex_none()
            .h(px(PILL_HEIGHT))
            .items_center()
            .gap(px(PILL_GAP))
            .px(px(PILL_PAD))
            .rounded(RADIUS_DESKTOP.sm)
            .bg(fill)
            .when(self.look == ModeLook::Dashed, |pill| {
                pill.border_1()
                    .border_dashed()
                    .border_color(theme.stroke_strong)
            })
            .when(self.look == ModeLook::Link, |pill| {
                pill.font_weight(FontWeight::MEDIUM)
            })
            .hover(move |pill| pill.bg(hover).text_color(hover_ink))
            .text_step(PILL_TEXT)
            .text_color(ink)
            .cursor_pointer()
            .reachable(minicode_outline(&theme))
            .named(gpui::Role::Button, self.clear_label.clone())
            .tooltip(tooltip(self.clear_label))
            .on_click(move |_, window, cx| clear(window, cx))
            .child(icon(self.icon, PILL_ICON))
            .child(label)
            .child(icon(HugeIcon::X, PILL_CLEAR))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pill_glints_once_for_900_ms_easing_out_then_rests_plain() {
        assert_eq!(glint_at(Duration::ZERO), Some(0.));
        let halfway = glint_at(GLINT / 2).expect("still glinting halfway");
        assert!(halfway > 0.5, "ease-out runs ahead of linear: {halfway}");
        assert!(glint_at(GLINT - Duration::from_millis(1)).is_some());
        assert_eq!(glint_at(GLINT), None, "the glint does not loop");
    }
}

use crate::focus::TracksButton;
use std::rc::Rc;

use gpui::{
    App, ClickEvent, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use minicode_theme::{OPACITY, RADIUS_DESKTOP, Theme};

use crate::a11y::Named;
use crate::focus;
use crate::icon::{Glyph, Icon};
use crate::locator::{Target, locator};
use crate::orb::Orb;
use crate::press::{BUTTON_PRESS_SCALE, press_fill};
use crate::theme::theme;
use crate::tooltip::tooltip;
use crate::type_scale::{PX_12, TextStep, TypeScaled};

const TEXT_SIZE: TextStep = PX_12;
const GAP: Pixels = px(6.);
const ICON: Pixels = px(14.);
const TRAILING_ICON: Pixels = px(12.);
const HOVER_GROUP: &str = "minicode-ui-button";

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Ghost,
    Secondary,
    Outline,
    Quiet,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonSize {
    #[default]
    Regular,
    Compact,
}

impl ButtonSize {
    pub const fn height(self, kind: ButtonKind) -> Pixels {
        match (self, kind) {
            (ButtonSize::Regular, ButtonKind::Outline) | (ButtonSize::Compact, _) => px(26.),
            (ButtonSize::Regular, _) => px(28.),
        }
    }

    const fn padding_x(self, kind: ButtonKind) -> Pixels {
        match (self, kind) {
            (ButtonSize::Compact, _) => px(8.),
            (ButtonSize::Regular, ButtonKind::Primary | ButtonKind::Ghost) => px(12.),
            (ButtonSize::Regular, ButtonKind::Secondary) => px(11.),
            (ButtonSize::Regular, ButtonKind::Outline | ButtonKind::Quiet) => px(8.),
        }
    }
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    kind: ButtonKind,
    size: ButtonSize,
    label: SharedString,
    name: Option<SharedString>,
    tooltip: Option<SharedString>,
    icon: Option<Glyph>,
    trailing: Option<Glyph>,
    danger: bool,
    disabled: bool,
    loading: bool,
    orb: Option<Orb>,
    focus: Option<focus::ButtonFocus>,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, kind: ButtonKind, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            kind,
            size: ButtonSize::Regular,
            label: label.into(),
            name: None,
            tooltip: None,
            icon: None,
            trailing: None,
            danger: false,
            disabled: false,
            loading: false,
            orb: None,
            focus: None,
            on_click: None,
        }
    }

    pub fn primary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self::new(id, ButtonKind::Primary, label)
    }

    pub fn ghost(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self::new(id, ButtonKind::Ghost, label)
    }

    pub fn secondary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self::new(id, ButtonKind::Secondary, label)
    }

    pub fn outline(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self::new(id, ButtonKind::Outline, label)
    }

    pub fn quiet(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self::new(id, ButtonKind::Quiet, label)
    }

    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    pub fn icon(mut self, glyph: impl Into<Glyph>) -> Self {
        self.icon = Some(glyph.into());
        self
    }

    pub fn trailing(mut self, glyph: impl Into<Glyph>) -> Self {
        self.trailing = Some(glyph.into());
        self
    }

    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    pub fn busy_orb(mut self, orb: Orb) -> Self {
        self.orb = Some(orb.size(ICON));
        self
    }

    pub fn focus(mut self, focus: &focus::ButtonFocus) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

struct Look {
    fill: Option<Hsla>,
    hover_fill: Option<Hsla>,
    ink: Hsla,
    hover_ink: Hsla,
}

fn look(kind: ButtonKind, danger: bool, theme: &Theme) -> Look {
    match (kind, danger) {
        (ButtonKind::Primary | ButtonKind::Secondary | ButtonKind::Outline, true) => Look {
            fill: Some(theme.failed_soft),
            hover_fill: Some(theme.failed_soft_hover),
            ink: theme.failed,
            hover_ink: theme.failed,
        },
        (ButtonKind::Primary, false) => Look {
            fill: Some(theme.accent),
            hover_fill: Some(theme.accent_hover),
            ink: theme.on_accent,
            hover_ink: theme.on_accent,
        },
        (ButtonKind::Secondary, false) => Look {
            fill: Some(theme.fill_control),
            hover_fill: Some(theme.fill_strong),
            ink: theme.text,
            hover_ink: theme.text,
        },
        (ButtonKind::Outline, false) => Look {
            fill: None,
            hover_fill: Some(theme.fill_control),
            ink: theme.text_secondary,
            hover_ink: theme.text,
        },
        (ButtonKind::Quiet, true) => Look {
            fill: None,
            hover_fill: Some(theme.fill_control),
            ink: theme.failed,
            hover_ink: theme.failed,
        },
        (ButtonKind::Quiet, false) => Look {
            fill: None,
            hover_fill: Some(theme.fill_control),
            ink: theme.text_tertiary,
            hover_ink: theme.text,
        },
        (ButtonKind::Ghost, true) => Look {
            fill: None,
            hover_fill: Some(theme.fill_hover),
            ink: theme.failed,
            hover_ink: theme.failed,
        },
        (ButtonKind::Ghost, false) => Look {
            fill: None,
            hover_fill: Some(theme.fill_hover),
            ink: theme.text_secondary,
            hover_ink: theme.text,
        },
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = self
            .focus
            .clone()
            .unwrap_or_else(|| focus::tab_stop(self.id.clone(), window, cx));
        let ring_offset = match self.kind {
            ButtonKind::Primary | ButtonKind::Ghost => px(2.),
            ButtonKind::Secondary | ButtonKind::Outline | ButtonKind::Quiet => px(0.),
        };
        let ring = focus
            .is_focus_visible(window)
            .then(|| focus::ring(RADIUS_DESKTOP.sm, ring_offset, theme(cx).accent));
        let theme = theme(cx);
        let look = look(self.kind, self.danger, theme);
        let name = self.name.unwrap_or_else(|| self.label.clone());
        let inert = self.disabled || self.loading || self.orb.is_some();
        let locator = locator(
            cx,
            if inert {
                Target::Surface
            } else {
                Target::Press
            },
            Some(self.id.to_string().into()),
            name.clone(),
        );
        let pressable = !inert && !matches!(self.kind, ButtonKind::Outline | ButtonKind::Quiet);
        let fill = pressable.then(|| {
            press_fill(
                HOVER_GROUP,
                RADIUS_DESKTOP.sm,
                look.fill,
                look.hover_fill,
                BUTTON_PRESS_SCALE,
            )
        });
        let spinner = self.loading.then(|| {
            crate::spinner::loader(
                ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "loader".into()),
                ICON,
                look.ink,
            )
        });
        let base = div()
            .id(self.id)
            .group(HOVER_GROUP)
            .named(Role::Button, name)
            .relative()
            .children(fill)
            .children(locator)
            .flex()
            .flex_none()
            .items_center()
            .gap(GAP)
            .h(self.size.height(self.kind))
            .px(self.size.padding_x(self.kind))
            .rounded(RADIUS_DESKTOP.sm)
            .text_step(TEXT_SIZE)
            .whitespace_nowrap()
            .text_color(look.ink);
        let base = match self.kind {
            ButtonKind::Primary => base.font_weight(FontWeight::MEDIUM),
            ButtonKind::Outline => base.border_1().border_color(theme.stroke_control),
            ButtonKind::Ghost | ButtonKind::Secondary | ButtonKind::Quiet => base,
        };
        let base = match look.fill {
            Some(fill) if !pressable => base.bg(fill),
            _ => base,
        };
        let orb = self.orb.map(|orb| {
            let ground = look.fill.filter(|fill| fill.a >= 1.).unwrap_or(theme.bg);
            orb.on(ground, look.ink)
        });
        let base = match (spinner, orb, self.icon) {
            (Some(spinner), _, _) => base.child(spinner),
            (None, Some(orb), _) => base.child(orb),
            (None, None, Some(glyph)) if inert => base.child(Icon::new(glyph, ICON, look.ink)),
            (None, None, Some(glyph)) => base.child(
                Icon::new(glyph, ICON, look.ink).group_hover_color(HOVER_GROUP, look.hover_ink),
            ),
            (None, None, None) => base,
        };
        let base = base.child(self.label).children(
            self.trailing
                .map(|glyph| Icon::new(glyph, TRAILING_ICON, theme.text_faint)),
        );
        let base = match self.tooltip {
            Some(text) => base.tooltip(tooltip(text)),
            None => base,
        };
        if inert {
            return base.cursor_default().opacity(OPACITY.disabled);
        }
        let base = base.track_button(&focus).children(ring);
        let hover_fill = look.hover_fill.filter(|_| !pressable);
        let hover_ink = look.hover_ink;
        let base = base.hover(move |style| {
            let style = style.text_color(hover_ink);
            match hover_fill {
                Some(fill) => style.bg(fill),
                None => style,
            }
        });
        match self.on_click {
            Some(handler) => base.on_click(move |event, window, cx| handler(event, window, cx)),
            None => base,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconButtonTone {
    Quiet,
    Active,
    Accent,
    Done,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconButtonSize {
    Tiny,
    Small,
    Medium,
    #[default]
    Regular,
    Large,
    Huge,
}

impl IconButtonSize {
    pub const fn side(self) -> Pixels {
        match self {
            IconButtonSize::Tiny => px(16.),
            IconButtonSize::Small => px(20.),
            IconButtonSize::Medium => px(24.),
            IconButtonSize::Regular => px(26.),
            IconButtonSize::Large => px(28.),
            IconButtonSize::Huge => px(32.),
        }
    }
}

#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    glyph: Glyph,
    icon_size: Pixels,
    size: IconButtonSize,
    label: SharedString,
    tone: IconButtonTone,
    danger: bool,
    disabled: bool,
    disabled_focusable: bool,
    loading: bool,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    pub fn new(
        id: impl Into<ElementId>,
        glyph: impl Into<Glyph>,
        icon_size: Pixels,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            glyph: glyph.into(),
            icon_size,
            size: IconButtonSize::Regular,
            label: label.into(),
            tone: IconButtonTone::Quiet,
            danger: false,
            disabled: false,
            disabled_focusable: false,
            loading: false,
            on_click: None,
        }
    }

    pub fn size(mut self, size: IconButtonSize) -> Self {
        self.size = size;
        self
    }

    pub fn tone(mut self, tone: IconButtonTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn disabled_focusable(mut self, focusable: bool) -> Self {
        self.disabled_focusable = focusable;
        self
    }

    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl IconButton {
    fn build(self, window: &mut Window, cx: &mut App) -> gpui::Stateful<gpui::Div> {
        let focus = focus::tab_stop(self.id.clone(), window, cx);
        let ring = focus
            .is_focus_visible(window)
            .then(|| focus::ring(RADIUS_DESKTOP.sm, px(0.), theme(cx).accent));
        let theme = theme(cx);
        let ink = match (self.disabled, self.danger, self.tone) {
            (true, _, _) => theme.text_tertiary,
            (false, true, _) => theme.failed,
            (false, false, IconButtonTone::Accent) => theme.accent,
            (false, false, IconButtonTone::Done) => theme.done,
            (false, false, IconButtonTone::Active) => theme.text,
            (false, false, IconButtonTone::Quiet) => theme.text_tertiary,
        };
        let hover_ink = match (self.danger, self.tone) {
            (true, _) => theme.failed,
            (false, IconButtonTone::Accent) => theme.accent,
            (false, IconButtonTone::Done) => theme.done,
            (false, IconButtonTone::Active | IconButtonTone::Quiet) => theme.text,
        };
        let hover_fill = theme.fill_control;
        let icon = Icon::new(self.glyph, self.icon_size, ink);
        let icon = if self.loading {
            let selector = format!("{}-loading", self.id);
            div()
                .flex_none()
                .debug_selector(move || selector)
                .child(crate::spinner::loader(
                    ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "loader".into()),
                    self.icon_size,
                    ink,
                ))
                .into_any_element()
        } else if self.disabled {
            icon.into_any_element()
        } else {
            icon.group_hover_color(HOVER_GROUP, hover_ink)
                .into_any_element()
        };
        let locator = locator(
            cx,
            if self.disabled {
                Target::Surface
            } else {
                Target::Press
            },
            Some(self.id.to_string().into()),
            self.label.clone(),
        );
        let base = div()
            .id(self.id)
            .group(HOVER_GROUP)
            .named(Role::Button, self.label.clone())
            .relative()
            .children(locator)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(self.size.side())
            .rounded(RADIUS_DESKTOP.sm)
            .child(icon)
            .tooltip(tooltip(self.label));
        if self.disabled {
            let base = if self.disabled_focusable {
                base.track_button(&focus).children(ring)
            } else {
                base
            };
            return base.cursor_default().opacity(OPACITY.disabled);
        }
        let base = base
            .track_button(&focus)
            .children(ring)
            .hover(move |style| style.bg(hover_fill));
        match self.on_click {
            Some(handler) => base.on_click(move |event, window, cx| handler(event, window, cx)),
            None => base,
        }
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.build(window, cx)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Context, CursorStyle, IntoElement, ParentElement, Render, TestAppContext, Window};
    use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

    use super::*;
    use crate::icon::HugeIcon;

    #[gpui::test]
    fn disabled_icon_button_uses_default_cursor_and_disabled_opacity_even_when_focusable(
        cx: &mut TestAppContext,
    ) {
        type Snapshot = (Option<CursorStyle>, Option<f32>);
        struct Probe {
            seen: Rc<RefCell<Vec<(&'static str, Snapshot)>>>,
        }
        impl Render for Probe {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let mut seen = self.seen.borrow_mut();
                seen.clear();
                let mut enabled = IconButton::new("back", HugeIcon::ChevronLeft, px(14.), "Back")
                    .disabled(false)
                    .disabled_focusable(true)
                    .build(window, cx);
                seen.push((
                    "enabled",
                    (enabled.style().mouse_cursor, enabled.style().opacity),
                ));

                let mut disabled =
                    IconButton::new("forward", HugeIcon::ChevronRight, px(14.), "Forward")
                        .disabled(true)
                        .disabled_focusable(false)
                        .build(window, cx);
                seen.push((
                    "disabled",
                    (disabled.style().mouse_cursor, disabled.style().opacity),
                ));

                let mut disabled_focusable = IconButton::new(
                    "forward-focusable",
                    HugeIcon::ChevronRight,
                    px(14.),
                    "Forward",
                )
                .disabled(true)
                .disabled_focusable(true)
                .build(window, cx);
                seen.push((
                    "disabled_focusable",
                    (
                        disabled_focusable.style().mouse_cursor,
                        disabled_focusable.style().opacity,
                    ),
                ));

                div()
                    .child(enabled)
                    .child(disabled)
                    .child(disabled_focusable)
            }
        }

        cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let (_, cx) = cx.add_window_view({
            let seen = seen.clone();
            move |_, _| Probe { seen }
        });
        cx.run_until_parked();
        let seen = seen.borrow();
        assert_eq!(
            seen.as_slice(),
            &[
                ("enabled", (Some(CursorStyle::PointingHand), None)),
                (
                    "disabled",
                    (Some(CursorStyle::Arrow), Some(OPACITY.disabled))
                ),
                (
                    "disabled_focusable",
                    (Some(CursorStyle::Arrow), Some(OPACITY.disabled))
                ),
            ],
            "disabled IconButton must keep CursorStyle::Arrow and disabled opacity even when disabled_focusable is set"
        );
    }
}

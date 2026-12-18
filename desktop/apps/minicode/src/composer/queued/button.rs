use gpui::{
    App, ClickEvent, ElementId, IntoElement, RenderOnce, SharedString, Window, div, prelude::*, px,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::TracksButton;
use minicode_ui::type_scale::{PX_12, PX_12_5, TypeScaled};

const FILLED_PAD_X: f32 = 10.;
use minicode_ui::{Icon, icon::HugeIcon};
use std::rc::Rc;

type Click = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub(super) struct QueueButton {
    id: ElementId,
    label: SharedString,
    icon: Option<HugeIcon>,
    primary: bool,
    danger: bool,
    filled: bool,
    disabled: bool,
    look: Theme,
    click: Option<Click>,
    tooltip: Option<SharedString>,
}

pub(super) fn queue_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<HugeIcon>,
    primary: bool,
    disabled: bool,
    cx: &App,
) -> QueueButton {
    QueueButton {
        id: id.into(),
        label: label.into(),
        icon,
        primary,
        danger: false,
        filled: false,
        disabled,
        look: *minicode_ui::theme(cx),
        click: None,
        tooltip: None,
    }
}

impl QueueButton {
    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn filled(mut self, filled: bool) -> Self {
        self.filled = filled;
        self
    }

    pub fn on_click(
        mut self,
        click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.click = Some(Rc::new(click));
        self
    }
}

impl RenderOnce for QueueButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            label,
            icon,
            primary,
            danger,
            filled,
            disabled,
            look,
            click,
            tooltip,
        } = self;
        let selector = id.to_string();
        let locator = minicode_ui::locator::locator(
            cx,
            minicode_ui::locator::Target::Press,
            Some(selector.clone().into()),
            label.clone(),
        );
        let focus = minicode_ui::focus::tab_stop(id.clone(), window, cx);
        let ring = (!disabled && focus.is_focus_visible(window))
            .then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.sm, px(0.), look.accent));
        let base = div()
            .id(id)
            .debug_selector(move || selector.clone())
            .named(gpui::Role::Button, label.clone())
            .relative()
            .children(locator)
            .children(ring)
            .h(px(26.))
            .px(px(if filled { FILLED_PAD_X } else { 8. }))
            .rounded(RADIUS_DESKTOP.sm)
            .text_step(if filled { PX_12_5 } else { PX_12 })
            .when(filled, |button| {
                button
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(look.text_secondary)
            })
            .flex()
            .items_center()
            .gap(px(6.))
            .bg(if danger {
                look.failed_soft
            } else if primary {
                look.accent
            } else if filled {
                look.fill_control
            } else {
                look.fill_control.opacity(0.)
            })
            .when(danger, |button| button.text_color(look.failed))
            .when(primary && !danger, |button| {
                button.text_color(look.on_accent)
            })
            .children(icon.map(|icon| {
                Icon::new(
                    icon,
                    px(14.),
                    if primary {
                        look.on_accent
                    } else {
                        look.text_tertiary
                    },
                )
            }))
            .child(label)
            .when_some(tooltip, |button, text| {
                button.tooltip(minicode_ui::tooltip::tooltip(text))
            });
        if disabled {
            return base.opacity(minicode_theme::OPACITY.disabled);
        }
        let base = base
            .track_button(&focus)
            .cursor_pointer()
            .hover(move |button| {
                if danger {
                    button.bg(look.failed_soft_hover)
                } else if primary {
                    button.bg(look.accent_hover)
                } else if filled {
                    button.bg(look.fill_selected).text_color(look.text)
                } else {
                    button.bg(look.fill_control).text_color(look.text)
                }
            });
        match click {
            Some(click) => base.on_click(move |event, window, cx| click(event, window, cx)),
            None => base,
        }
    }
}

pub mod actions;
pub mod approvals;
pub mod background;
pub mod policy;
pub mod reminders;
pub mod updates;

use gpui::{App, ElementId, FontWeight, Role, SharedString, Styled, div, prelude::*, px};
use minicode_theme::{OPACITY, RADIUS_DESKTOP};
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_11, TypeScaled};

pub fn now() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
    disabled: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    notice_button(
        id,
        label,
        if primary {
            ButtonTone::Primary
        } else {
            ButtonTone::Secondary
        },
        disabled,
        cx,
    )
}

pub fn quiet_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    disabled: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    notice_button(id, label, ButtonTone::Quiet, disabled, cx)
}

pub fn faint_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    disabled: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    notice_button(id, label, ButtonTone::Faint, disabled, cx)
}

pub fn footer_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    notice_button(id, label, ButtonTone::Footer, false, cx)
        .w_full()
        .px(px(12.))
        .py(px(8.))
        .rounded_none()
}

#[derive(Clone, Copy)]
enum ButtonTone {
    Primary,
    Secondary,
    Quiet,
    Faint,
    Footer,
}

fn notice_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    tone: ButtonTone,
    disabled: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let look = *minicode_ui::theme(cx);
    let id = id.into();
    let selector = id.to_string();
    let label = label.into();
    let locator = minicode_ui::locator::locator(
        cx,
        minicode_ui::locator::Target::Press,
        Some(selector.clone().into()),
        label.clone(),
    );
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .named(Role::Button, label.clone())
        .relative()
        .children(locator)
        .focusable()
        .tab_stop(!disabled)
        .px(px(8.))
        .py(px(4.))
        .rounded(RADIUS_DESKTOP.sm)
        .text_step(PX_11)
        .when(
            !matches!(tone, ButtonTone::Faint | ButtonTone::Footer),
            |button| button.font_weight(FontWeight::MEDIUM),
        )
        .bg(match tone {
            ButtonTone::Primary => look.accent,
            ButtonTone::Secondary => look.fill_control,
            ButtonTone::Quiet | ButtonTone::Faint | ButtonTone::Footer => gpui::transparent_black(),
        })
        .text_color(match tone {
            ButtonTone::Primary => look.on_accent,
            ButtonTone::Secondary => look.text,
            ButtonTone::Quiet => look.text_secondary,
            ButtonTone::Faint | ButtonTone::Footer => look.text_tertiary,
        })
        .when(disabled, |button| button.opacity(OPACITY.disabled))
        .when(!disabled, |button| {
            button.cursor_pointer().hover(move |button| {
                button
                    .bg(match tone {
                        ButtonTone::Primary => look.accent_hover,
                        ButtonTone::Secondary => look.fill_strong,
                        ButtonTone::Quiet | ButtonTone::Faint => look.fill_control,
                        ButtonTone::Footer => gpui::transparent_black(),
                    })
                    .text_color(match tone {
                        ButtonTone::Primary => look.on_accent,
                        ButtonTone::Faint => look.text_tertiary,
                        _ => look.text,
                    })
            })
        })
        .child(label)
}

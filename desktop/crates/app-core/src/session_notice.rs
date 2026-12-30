use std::rc::Rc;

use gpui::{
    AnyElement, App, IntoElement, ParentElement, Role, SharedString, Styled, Window, div,
    prelude::*, px,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};

pub const SESSION_GONE_NOTICE: &str = "This conversation was deleted on the host.";
pub const CLOSE: &str = "Close";
pub const DISMISS: &str = "Dismiss";
pub const TRY_AGAIN: &str = "Try again";
pub const RETRY: &str = "Retry";
pub const UNCERTAIN_NOTICE: &str = "Uncertain: waiting for the host to confirm your request.";

const TEXT: TextStep = PX_12;
const PAD_X: f32 = 16.;
const PAD_Y: f32 = 8.;
const GAP: f32 = 12.;
const BUTTON_PAD_X: f32 = 8.;
const BUTTON_PAD_Y: f32 = 4.;
const DETAIL_GAP: f32 = 4.;
const DISABLED_OPACITY: f32 = 0.4;

pub type Run = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct NoticeAction {
    pub label: &'static str,
    pub run: Run,
}

#[derive(Clone)]
pub struct Notice {
    pub text: String,
    pub detail: Option<String>,
    pub alert: bool,
    pub actions: Vec<NoticeAction>,
    pub disabled: bool,
}

pub fn session_notice(theme: &Theme, notice: Notice) -> AnyElement {
    let hover = theme.fill_hover;
    let strong = theme.text;
    div()
        .id("session-notice")
        .debug_selector(|| "session-notice".to_owned())
        .role(if notice.alert {
            Role::Alert
        } else {
            Role::Status
        })
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(GAP))
        .border_b_1()
        .border_color(theme.stroke_separator)
        .px(px(PAD_X))
        .py(px(PAD_Y))
        .text_step(TEXT)
        .text_color(theme.text_tertiary)
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(notice.text)),
                )
                .children(notice.detail.map(|detail| {
                    div()
                        .min_w_0()
                        .ml(px(DETAIL_GAP))
                        .truncate()
                        .text_color(theme.text_faint)
                        .child(SharedString::from(detail))
                })),
        )
        .children(notice.actions.into_iter().map(|action| {
            let id = format!(
                "session-notice-{}",
                action.label.to_lowercase().replace(' ', "-")
            );
            let selector = id.clone();
            let run = action.run;
            div()
                .id(SharedString::from(id))
                .debug_selector(move || selector.clone())
                .flex_shrink_0()
                .rounded(RADIUS_DESKTOP.sm)
                .px(px(BUTTON_PAD_X))
                .py(px(BUTTON_PAD_Y))
                .text_color(theme.text_secondary)
                .when(notice.disabled, |button| button.opacity(DISABLED_OPACITY))
                .when(!notice.disabled, |button| {
                    button
                        .cursor_pointer()
                        .hover(move |style| style.bg(hover).text_color(strong))
                        .on_click(move |_, window, cx| run(window, cx))
                })
                .child(action.label)
        }))
        .into_any_element()
}

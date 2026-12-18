use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{
    AnyElement, App, IntoElement, ParentElement, Role, SharedString, Styled, Window, div,
    prelude::*, px,
};
use minicode_app_client::rules::accounts::{
    account_action, format_reset_duration, usage_limit_reset_line,
};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::UsageLimit;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::icon::{HugeIcon, Icon};

use crate::listing::Clock;
use crate::transcript::owner_mark;
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};

pub const LIMIT_REACHED: &str = "Usage limit reached";
pub const ACCOUNT_BLOCKED: &str = "Account blocked";
pub const LIMIT_RESET: &str = "Limit has reset";
pub const RESUME: &str = "Resume";
pub const RESUME_AT_RESET: &str = "Resume at reset";
pub const RESUMING_AT_RESET: &str = "Resuming at reset";
pub const DISMISS: &str = "Dismiss usage limit notice";
pub const TICK: Duration = Duration::from_secs(30);

const OUTER_PAD: f32 = crate::composer::PILL_RADIUS;
const INNER_PAD: f32 = 8.;
const ROW_HEIGHT: f32 = 32.;
const GAP: f32 = 8.;
const OWNER_GAP: f32 = 6.;
const OWNER_MARK: f32 = 12.;
const TEXT: TextStep = PX_12;
const ICON: f32 = 14.;
const BUTTON_HEIGHT: f32 = 24.;
const BUTTON_PAD: f32 = 6.;
const BUTTON_GAP: f32 = 6.;
const ERROR_INDENT: f32 = 22.;
const ERROR_BOTTOM: f32 = 6.;

pub type Run = Rc<dyn Fn(&mut Window, &mut App)>;
pub type Toggle = Rc<dyn Fn(bool, &mut Window, &mut App)>;

pub struct LimitActions {
    pub resume: Run,
    pub resume_at_reset: Toggle,
    pub dismiss: Run,
}

pub fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

pub fn waiting(limit: &UsageLimit, now: i64) -> bool {
    limit.resets_at.is_some_and(|at| at > now)
}

pub struct LimitOwner {
    pub harness: HarnessId,
    pub name: String,
    pub title: String,
}

fn notice_line(limit: &UsageLimit, owner: &LimitOwner, now: i64, clock: &Clock) -> String {
    let mut parts = vec![owner.name.clone()];
    if limit.account_block.is_none()
        && let Some(at) = limit.resets_at
    {
        parts.push(usage_limit_reset_line(
            at,
            now,
            clock.format,
            &clock.tz,
            clock.text.as_ref(),
        ));
        if at > now {
            parts.push(format!("in {}", format_reset_duration(at - now)));
        }
    }
    parts.join(" \u{2022} ")
}

fn button(
    theme: &Theme,
    id: &'static str,
    icon: HugeIcon,
    label: Option<&'static str>,
    name: &'static str,
    ink: gpui::Hsla,
    run: Run,
) -> impl IntoElement {
    let hover = theme.fill_control;
    let strong = theme.text;
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .named(Role::Button, name)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(BUTTON_GAP))
        .h(px(BUTTON_HEIGHT))
        .when(label.is_some(), |button| button.px(px(BUTTON_PAD)))
        .when(label.is_none(), |button| button.w(px(BUTTON_HEIGHT)))
        .rounded(RADIUS_DESKTOP.sm)
        .text_color(ink)
        .cursor_pointer()
        .hover(move |style| style.bg(hover).text_color(strong))
        .on_click(move |_, window, cx| run(window, cx))
        .child(Icon::new(icon, px(ICON), ink))
        .children(label)
}

pub fn usage_limit_notice(
    theme: &Theme,
    limit: &UsageLimit,
    owner: &LimitOwner,
    now: i64,
    clock: &Clock,
    actions: LimitActions,
) -> AnyElement {
    let waits = waiting(limit, now);
    let action = if let Some(reason) = limit.account_block {
        account_action(owner.harness.as_str(), reason).map(|action| {
            button(
                theme,
                "usage-limit-account-action",
                HugeIcon::ExternalLink,
                Some(action.label),
                action.label,
                theme.text_tertiary,
                Rc::new(move |_, cx| cx.open_url(action.url)),
            )
            .into_any_element()
        })
    } else if !waits {
        Some(
            button(
                theme,
                "usage-limit-resume",
                HugeIcon::Play,
                Some(RESUME),
                RESUME,
                theme.text_tertiary,
                actions.resume,
            )
            .into_any_element(),
        )
    } else {
        let on = !limit.resume_at_reset;
        let toggle = actions.resume_at_reset;
        let (label, ink) = if limit.resume_at_reset {
            (RESUMING_AT_RESET, theme.needs)
        } else {
            (RESUME_AT_RESET, theme.text_tertiary)
        };
        Some(
            button(
                theme,
                "usage-limit-resume-at-reset",
                HugeIcon::Clock,
                Some(label),
                label,
                ink,
                Rc::new(move |window, cx| toggle(on, window, cx)),
            )
            .into_any_element(),
        )
    };
    div()
        .id("usage-limit")
        .debug_selector(|| "usage-limit".to_owned())
        .px(px(OUTER_PAD))
        .text_color(theme.text_tertiary)
        .child(
            div()
                .rounded_t(RADIUS_DESKTOP.md)
                .border_1()
                .border_b_0()
                .border_color(theme.needs_line)
                .bg(theme.needs_tint)
                .px(px(INNER_PAD))
                .text_step(TEXT)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(GAP))
                        .h(px(ROW_HEIGHT))
                        .child(Icon::new(HugeIcon::Gauge, px(ICON), theme.needs))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(theme.text_secondary)
                                .child(if limit.account_block.is_some() {
                                    ACCOUNT_BLOCKED.to_owned()
                                } else if limit.resets_at.is_some_and(|at| at <= now) {
                                    LIMIT_RESET.to_owned()
                                } else {
                                    owner.title.clone()
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(OWNER_GAP))
                                .child(div().flex_none().child(owner_mark(
                                    &owner.harness,
                                    px(OWNER_MARK),
                                    theme.text_secondary,
                                )))
                                .child(div().min_w_0().truncate().child(SharedString::from(
                                    notice_line(limit, owner, now, clock),
                                ))),
                        )
                        .children(action)
                        .child(button(
                            theme,
                            "usage-limit-dismiss",
                            HugeIcon::X,
                            None,
                            DISMISS,
                            theme.text_tertiary,
                            actions.dismiss,
                        )),
                )
                .children(limit.rotation_error.clone().map(|error| {
                    div()
                        .truncate()
                        .pb(px(ERROR_BOTTOM))
                        .pl(px(ERROR_INDENT))
                        .text_color(theme.needs)
                        .child(SharedString::from(error))
                })),
        )
        .into_any_element()
}

use super::*;
use gpui::{IntoElement, ParentElement, Role, SharedString, Styled, div, prelude::*, px};
use minicode_app_client::accounts::{UsageState, usage_state};
use minicode_app_client::rules::accounts as rules;
use minicode_app_client::rules::time::{AgoStyle, format_ago};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::focus::ButtonStop;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{PX_10, PX_11, PX_12, PX_13, TypeScaled};
use minicode_ui::{Button, theme};

const APPLYING: &str = "Applying…";
const SPEND_RESET: &str = "Spend this reset now?";
const BANKED_RESETS: &str = "Available banked resets";
const BANKED_RESETS_MAX_HEIGHT: f32 = 224.;

fn updated_label(read_at: Option<i64>, now: i64) -> String {
    let Some(read_at) = read_at else {
        return "Rate-limit details".into();
    };
    let ago = format_ago(
        read_at,
        now,
        AgoStyle::Compact,
        &jiff::tz::TimeZone::system(),
        &*minicode_app_core::clock::system_dates(),
    );
    format!("Updated {ago}")
}

fn reset_button(
    id: SharedString,
    label: &'static str,
    primary: bool,
    disabled: bool,
    look: &minicode_theme::Theme,
    cx: &gpui::App,
) -> gpui::Stateful<gpui::Div> {
    let (fill, ink) = if primary {
        (look.accent, look.on_accent)
    } else {
        (look.fill_hover, look.text_secondary)
    };
    let (hover, hover_ink) = if primary {
        (look.accent_hover, look.on_accent)
    } else if label == "Use reset" {
        (minicode_theme::PROJECT_COLORS[3], look.on_state)
    } else {
        (look.fill_control, look.text)
    };
    div()
        .id(id.clone())
        .named(Role::Button, label)
        .relative()
        .children(minicode_ui::locator::locator(
            cx,
            if disabled {
                minicode_ui::locator::Target::Surface
            } else {
                minicode_ui::locator::Target::Press
            },
            Some(id),
            label.into(),
        ))
        .flex_none()
        .flex()
        .items_center()
        .h(px(24.))
        .px(px(10.))
        .rounded(RADIUS_DESKTOP.sm)
        .text_step(PX_10)
        .font_weight(gpui::FontWeight::MEDIUM)
        .bg(fill)
        .text_color(ink)
        .when(disabled, |button| {
            button.opacity(minicode_theme::OPACITY.disabled)
        })
        .when(!disabled, |button| {
            button
                .button_stop()
                .cursor_pointer()
                .hover(move |button| button.bg(hover).text_color(hover_ink))
        })
        .child(label)
}

pub(super) fn compact_window_labels(
    windows: &[LimitWindow],
    provider: Option<AccountProvider>,
) -> Vec<String> {
    let short: Vec<String> = windows
        .iter()
        .map(|window| compact_window_label(window, provider))
        .collect();
    windows
        .iter()
        .zip(&short)
        .map(|(window, label)| {
            let repeated = short.iter().filter(|other| *other == label).count() > 1;
            match window.model.as_deref() {
                Some(group) if repeated && !label.starts_with(group) => format!("{group} {label}"),
                _ => label.clone(),
            }
        })
        .collect()
}

pub(super) fn compact_window_label(
    window: &LimitWindow,
    provider: Option<AccountProvider>,
) -> String {
    match (window.kind, provider, window.model.as_deref()) {
        (LimitWindowKind::Session, Some(AccountProvider::Codex), _) => "5h".into(),
        (LimitWindowKind::Session, _, _) => "S".into(),
        (LimitWindowKind::Weekly, _, _) => "W".into(),
        (LimitWindowKind::Monthly, _, _) => "M".into(),
        (LimitWindowKind::ModelWeekly, _, group) => match group {
            Some(model) if model.eq_ignore_ascii_case("fable") => "F".into(),
            Some(model) => format!("{model} W"),
            None => window.label.clone(),
        },
        (LimitWindowKind::Unknown, _, _) => window.label.clone(),
    }
}

pub(super) fn window_heading(label: &str) -> String {
    let trimmed = label.trim_end();
    if trimmed.to_ascii_lowercase().ends_with("limit") {
        trimmed.to_owned()
    } else {
        format!("{trimmed} limit")
    }
}

impl UsageFooter {
    pub(super) fn title(&self) -> &'static str {
        match self.source {
            Some(UsageSource::Place {
                provider: AccountProvider::Claude,
                ..
            }) => "Claude Code",
            Some(UsageSource::Place {
                provider: AccountProvider::Codex,
                ..
            }) => "Codex",
            Some(UsageSource::Place {
                provider: AccountProvider::Antigravity,
                ..
            }) => "Antigravity",
            Some(UsageSource::OpencodeGo) => "OpenCode",
            Some(UsageSource::Pi {
                provider: PiUsageProvider::Anthropic,
            }) => "Pi · Anthropic",
            Some(UsageSource::Pi {
                provider: PiUsageProvider::OpenaiCodex,
            }) => "Pi · OpenAI Codex",
            _ => "Usage unavailable",
        }
    }

    pub(super) fn glyph<'a>(&self, harness: &'a str) -> &'a str {
        match self.source {
            Some(UsageSource::Pi {
                provider: PiUsageProvider::Anthropic,
            }) => "claude",
            Some(UsageSource::Pi {
                provider: PiUsageProvider::OpenaiCodex,
            }) => "codex",
            _ => harness,
        }
    }

    pub(super) fn chip_label(&self) -> String {
        match &self.report {
            None if self.error.is_some() || !self.read_errors.is_empty() => {
                "Usage unavailable".into()
            }
            None => "···".into(),
            Some(report)
                if report
                    .failure
                    .as_ref()
                    .is_some_and(|failure| failure.reason == UsageFailureReason::NotSignedIn) =>
            {
                "not connected".into()
            }
            Some(_) => "—".into(),
        }
    }

    pub(super) fn details(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let look = *theme(cx);
        let now = jiff::Timestamp::now().as_millisecond();
        let remaining = crate::settings::accounts::show_remaining(cx);
        let login = self.active_login();
        if self.needs_auth() {
            let pending = self
                .signin
                .as_ref()
                .is_some_and(|page| page.read(cx).sign_in_pending());
            let complete = self
                .signin
                .as_ref()
                .is_some_and(|page| page.read(cx).sign_in_succeeded());
            let token = login.as_ref().is_some_and(|(_, login)| {
                matches!(
                    login.kind,
                    rules::LoginKind::Token | rules::LoginKind::ApiKey
                )
            });
            return div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .min_h(px(272.))
                .px_5()
                .py_6()
                .gap_3()
                .text_color(look.text)
                .child(crate::composer::mono_mark(
                    &self
                        .session
                        .as_ref()
                        .map_or_else(|| HarnessId::new("codex"), |session| session.harness),
                    px(36.),
                    look.text,
                ))
                .child(if complete {
                    format!("Signed in to {}", self.title())
                } else {
                    "Authentication required".into()
                })
                .child(
                    Button::primary(
                        "footer-sign-in",
                        if pending {
                            if token {
                                "Saving…".to_owned()
                            } else {
                                "Waiting for browser…".to_owned()
                            }
                        } else if complete {
                            "Signed in".into()
                        } else if token {
                            "Replace token".into()
                        } else {
                            format!("Sign in to {}", self.title())
                        },
                    )
                    .disabled(pending || complete)
                    .on_click(cx.listener(|footer, _, window, cx| footer.reconnect(window, cx))),
                )
                .children(
                    self.signin
                        .as_ref()
                        .and_then(|page| {
                            let page = page.read(cx);
                            page.error().map(|error| (error, look.failed)).or_else(|| {
                                page.sign_in_progress().and_then(|progress| {
                                    rules::sign_in_not_activated(progress)
                                        .map(|notice| (notice, look.needs))
                                        .or_else(|| {
                                            progress.error.clone().map(|error| (error, look.failed))
                                        })
                                })
                            })
                        })
                        .map(|(text, color)| div().text_color(color).child(text)),
                )
                .children(
                    self.error
                        .clone()
                        .map(|error| div().text_color(look.failed).child(error)),
                );
        }
        let harness = self
            .session
            .as_ref()
            .map_or("", |session| session.harness.as_str());
        let read_at = self.report.as_ref().and_then(|report| report.fetched_at);
        let title = if let Some((provider, login)) = login.as_ref() {
            let weak = cx.weak_entity();
            let dispatch = self.dispatch.clone();
            let machine = self.machine.clone();
            let name = login.display_name(provider.as_str());
            let manage = machine.is_some();
            let label = format!("{name}: open Accounts");
            let probe = manage
                .then(|| {
                    minicode_ui::locator::locator(
                        cx,
                        minicode_ui::locator::Target::Press,
                        Some("footer-account".into()),
                        label.clone().into(),
                    )
                })
                .flatten();
            div()
                .id("footer-account")
                .named(Role::Button, label)
                .relative()
                .children(probe)
                .ml(px(-4.))
                .flex()
                .items_center()
                .gap(px(4.))
                .max_w_full()
                .px(px(4.))
                .py(px(1.))
                .rounded(RADIUS_DESKTOP.xs)
                .text_step(PX_13)
                .line_height(px(16.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(look.text)
                .child(div().min_w_0().truncate().child(name))
                .when(manage, |row| {
                    row.button_stop()
                        .cursor_pointer()
                        .hover(move |row| row.bg(look.fill_control))
                        .child(Icon::new(
                            HugeIcon::ChevronRight,
                            px(11.),
                            look.text_tertiary,
                        ))
                        .on_click(move |_, window, cx| {
                            let _ = weak.update(cx, |footer, cx| {
                                footer.open = false;
                                cx.notify();
                            });
                            if let Some(machine) = &machine {
                                dispatch(Action::Accounts(machine.clone()), window, cx);
                            }
                        })
                })
                .into_any_element()
        } else {
            div()
                .text_step(PX_13)
                .line_height(px(16.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(format!("{} usage", self.brand()))
                .into_any_element()
        };
        let mut body = div()
            .flex()
            .flex_col()
            .text_step(PX_11)
            .text_color(look.text)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .pb(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(28.))
                            .rounded(RADIUS_DESKTOP.md)
                            .bg(look.fill_hover)
                            .border_1()
                            .border_color(look.stroke_control)
                            .child(self.brand_mark(harness, px(16.), look.text)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .min_w_0()
                            .flex_1()
                            .child(title)
                            .child(
                                div()
                                    .mt(px(1.))
                                    .text_step(PX_10)
                                    .line_height(px(16.))
                                    .text_color(look.text_faint)
                                    .child(updated_label(read_at, now)),
                            ),
                    )
                    .child(self.refresh_button(&look, cx)),
            );
        let usage = usage_state(
            &rules::login_usage(self.report.as_ref()),
            self.account_provider(),
            now,
            remaining,
        );
        if let UsageState::Windows { rows, failed } = &usage {
            if let Some(failed) = failed {
                body = body.child(
                    div()
                        .mb(px(8.))
                        .rounded(RADIUS_DESKTOP.md)
                        .bg(look.needs_tint)
                        .px(px(10.))
                        .py(px(8.))
                        .text_step(PX_10)
                        .line_height(px(16.))
                        .text_color(look.needs)
                        .child(rules::failed_read_text(
                            failed,
                            now,
                            &jiff::tz::TimeZone::system(),
                            &*minicode_app_core::clock::system_dates(),
                        )),
                );
            }
            let mut cards = div().flex().flex_col().gap(px(6.));
            for quota in rows {
                let (window, shown) = (&quota.window, quota.shown);
                cards =
                    cards.child(
                        div()
                            .rounded(RADIUS_DESKTOP.md)
                            .bg(look.fill_hover)
                            .border_1()
                            .border_color(look.stroke_control)
                            .px_3()
                            .py(px(10.))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .justify_between()
                                    .gap_3()
                                    .text_step(PX_12)
                                    .text_color(look.text)
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .truncate()
                                            .child(window_heading(&window.label)),
                                    )
                                    .child(
                                        div()
                                            .debug_selector({
                                                let label = window.label.clone();
                                                move || format!("footer-usage-value-{label}")
                                            })
                                            .flex_none()
                                            .when_some(
                                                super::tone_ink(&look, quota.tone),
                                                |value, ink| value.text_color(ink),
                                            )
                                            .child(format!(
                                                "{} {}",
                                                rules::format_usage_percent(shown),
                                                if remaining { "left" } else { "used" }
                                            )),
                                    ),
                            )
                            .child(div().mt(px(6.)).child(
                                minicode_ui::usage_meter::UsageMeter::bar(
                                    quota.fill,
                                    quota.tone.into(),
                                    minicode_ui::usage_meter::MeterLook::minicode(&look),
                                ),
                            ))
                            .child(
                                div()
                                    .mt(px(6.))
                                    .min_w_0()
                                    .truncate()
                                    .text_step(PX_10)
                                    .line_height(px(14.))
                                    .text_color(look.text_faint)
                                    .child(format!(
                                        "{} {} \u{b7} {}",
                                        rules::format_usage_percent(100. - shown),
                                        if remaining { "used" } else { "left" },
                                        rules::meter_footer(
                                            window.resets_at,
                                            now,
                                            crate::settings::accounts::usage_clock(cx),
                                            &jiff::tz::TimeZone::system(),
                                            &*minicode_app_core::clock::system_dates(),
                                        )
                                    )),
                            ),
                    );
            }
            body = body.child(cards);
        } else {
            body = body.child(crate::settings::accounts::usage_details(
                &usage,
                "footer-account-action".into(),
                remaining,
                now,
                crate::settings::accounts::usage_clock(cx),
                &look,
            ));
        }
        if let Some(report) = &self.report {
            let mut resets = div()
                .id("footer-banked-resets")
                .named(Role::Group, BANKED_RESETS)
                .max_h(px(BANKED_RESETS_MAX_HEIGHT))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .mt(px(10.))
                .pt(px(10.))
                .border_t_1()
                .border_color(look.stroke_separator)
                .gap(px(6.));
            for reset in &report.resets {
                let row_selector = format!("footer-banked-reset-{}", reset.id);
                let row = div()
                    .debug_selector(move || row_selector.clone())
                    .rounded(RADIUS_DESKTOP.md)
                    .bg(look.fill_subtle)
                    .border_1()
                    .border_color(look.stroke_separator)
                    .px(px(10.))
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .text_step(PX_10)
                    .line_height(px(16.));
                let expiry = reset.expires_at.map_or_else(
                    || "Expiry not provided".to_owned(),
                    |at| {
                        rules::reset_time(
                            at,
                            now,
                            crate::settings::accounts::usage_clock(cx),
                            &jiff::tz::TimeZone::system(),
                            &*minicode_app_core::clock::system_dates(),
                        )
                    },
                );
                let mut actions = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_color(look.text_secondary)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(reset.title.clone()),
                            )
                            .child(div().truncate().text_color(look.text_faint).child(expiry))
                            .children(reset.unavailable.clone().map(|why| {
                                let why_selector = format!("footer-reset-unavailable-{}", reset.id);
                                div()
                                    .debug_selector(move || why_selector.clone())
                                    .text_color(look.text_tertiary)
                                    .child(why)
                            })),
                    );
                let mut confirm = None;
                if matches!(
                    self.source,
                    Some(UsageSource::Place {
                        provider: AccountProvider::Codex
                            | AccountProvider::Claude
                            | AccountProvider::Antigravity,
                        ..
                    })
                ) && reset.unavailable.is_none()
                {
                    if self
                        .reset
                        .as_ref()
                        .is_some_and(|pending| *pending == reset.id)
                    {
                        if self.refreshing {
                            actions = actions.child(
                                div()
                                    .id("footer-reset-applying")
                                    .named(Role::Status, APPLYING)
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_color(look.text_tertiary)
                                    .child(Icon::new(
                                        HugeIcon::RefreshCw,
                                        px(12.),
                                        look.text_tertiary,
                                    ))
                                    .child(APPLYING),
                            );
                        } else {
                            confirm = Some(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .mt(px(8.))
                                    .pt(px(8.))
                                    .border_t_1()
                                    .border_color(look.stroke_separator)
                                    .child(div().text_color(look.text_tertiary).child(SPEND_RESET))
                                    .child(
                                        div()
                                            .flex()
                                            .gap(px(4.))
                                            .child(
                                                reset_button(
                                                    "cancel-footer-reset".into(),
                                                    "Cancel",
                                                    false,
                                                    false,
                                                    &look,
                                                    cx,
                                                )
                                                .on_click(cx.listener(|footer, _, _, cx| {
                                                    footer.dismiss(cx)
                                                })),
                                            )
                                            .child(
                                                reset_button(
                                                    "use-footer-reset".into(),
                                                    "Confirm",
                                                    true,
                                                    false,
                                                    &look,
                                                    cx,
                                                )
                                                .on_click(cx.listener(|footer, _, _, cx| {
                                                    footer.use_reset(cx)
                                                })),
                                            ),
                                    ),
                            );
                        }
                    } else {
                        let credit = reset.id.clone();
                        let use_selector = format!("footer-use-reset-{credit}");
                        actions = actions.child(
                            reset_button(
                                SharedString::from(format!("footer-reset-{credit}")),
                                "Use reset",
                                false,
                                self.refreshing,
                                &look,
                                cx,
                            )
                            .debug_selector(move || use_selector.clone())
                            .when(!self.refreshing, |button| {
                                button.on_click(cx.listener(move |footer, _, _, cx| {
                                    footer.confirm_reset(credit.clone(), cx)
                                }))
                            }),
                        );
                    }
                }
                resets = resets.child(row.child(actions).children(confirm));
            }
            body = body.when(!report.resets.is_empty(), |body| body.child(resets));
        }
        body.children(self.read_errors.iter().map(|(topic, error)| {
            div()
                .text_color(look.failed)
                .child(format!("{topic}: {error}"))
        }))
        .children(
            self.error
                .clone()
                .map(|error| div().text_color(look.failed).child(error)),
        )
    }
}

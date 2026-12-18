use gpui::{Context, Div, Stateful, div, prelude::*, px};
use jiff::tz::TimeZone;
use minicode_app_client::accounts::{UsageState, usage_state};
use minicode_app_client::rules::accounts::{self as rules, LoginView};
use minicode_app_client::rules::time::ClockFormat;
use minicode_connection::minicode_protocol::accounts::{
    AccountProvider, AccountStatus, AccountsSnapshot, ManagerState,
};
use minicode_theme::MiniTokens;
use minicode_ui::dates::system_dates;
use minicode_ui::usage_meter::{MeterLook, MeterTone, UsageMeter};

use super::{Accounts, provider_name};
use crate::pressable::Pressable;
use crate::settings::action;
use crate::settings::cells::{Size, Tone, button};
use crate::settings::ui;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, PX_14, PX_15, PX_19, TypeScaled};
use minicode_ui::{Icon, LucideIcon};

pub fn gated(button: Stateful<Div>, disabled: bool) -> Stateful<Div> {
    button.when(disabled, |button| {
        button
            .opacity(0.4)
            .cursor_default()
            .capture_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .capture_any_mouse_up(|_, _, cx| cx.stop_propagation())
            .capture_key_down(|_, _, cx| cx.stop_propagation())
            .capture_key_up(|_, _, cx| cx.stop_propagation())
    })
}

pub fn provider_header(
    provider: AccountProvider,
    accounts: &Accounts,
    look: &MiniTokens,
    cx: &mut Context<Accounts>,
) -> Stateful<Div> {
    let snapshot = accounts.snapshot(provider);
    let count = snapshot.map_or(0, |snapshot| snapshot.accounts.len());
    let empty = snapshot.is_some_and(|snapshot| snapshot.accounts.is_empty())
        && !accounts.f.read_errors.contains_key(&provider);
    let disabled = !accounts.f.online
        || snapshot.is_none_or(|snapshot| snapshot.manager.status != ManagerState::Managing);
    div()
        .id(format!("provider-{provider:?}"))
        .debug_selector(move || format!("provider-{provider:?}"))
        .flex()
        .items_center()
        .gap_3()
        .px(px(2.))
        .when(empty, |head| {
            head.p_4()
                .rounded(look.r_lg)
                .bg(look.surface)
                .border_1()
                .border_color(look.line)
        })
        .child(
            div()
                .size(px(36.))
                .p(px(5.))
                .rounded(look.r_xs)
                .bg(match provider {
                    AccountProvider::Claude => look.brand_claude,
                    AccountProvider::Codex => look.brand_codex,
                    _ => look.sunk,
                })
                .child(ui::mark(
                    super::login_provider(provider).map_or("", |provider| provider.as_str()),
                    look.ink,
                    26.,
                )),
        )
        .child(
            div()
                .text_step(PX_19)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .letter_spacing(PX_19.tracking(-0.015))
                .child(provider_name(provider)),
        )
        .when(count > 0, |head| {
            head.child(
                div()
                    .px_2()
                    .h(px(22.))
                    .line_height(px(22.))
                    .text_step(PX_12)
                    .rounded_full()
                    .bg(look.sunk)
                    .text_color(look.ink2)
                    .child(count.to_string()),
            )
        })
        .when(empty, |head| {
            head.child(
                div()
                    .text_step(PX_13)
                    .text_color(look.ink3)
                    .child("No login on this machine"),
            )
        })
        .child(div().flex_1())
        .when(empty, |head| {
            head.child(
                gated(
                    action(format!("add-{provider:?}"), "", look)
                        .named(gpui::Role::Button, "Sign in")
                        .h(px(36.))
                        .py_0()
                        .rounded_full()
                        .gap_2()
                        .text_step(PX_13)
                        .child(Icon::new(LucideIcon::Plus, px(15.), look.ink2))
                        .child("Sign in"),
                    disabled,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.open_add(provider, None, cx))),
            )
        })
        .when(count > 0, |head| {
            head.child(
                gated(
                    action(format!("add-{provider:?}"), "", look)
                        .named(
                            gpui::Role::Button,
                            format!("Add {} account", provider_name(provider)),
                        )
                        .size(px(36.))
                        .p_0()
                        .justify_center()
                        .rounded_full()
                        .child(Icon::new(LucideIcon::Plus, px(18.), look.ink3)),
                    disabled,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.open_add(provider, None, cx))),
            )
        })
}

pub fn avatar(login: &LoginView, provider: &str, look: &MiniTokens) -> Div {
    div()
        .size(px(32.))
        .flex_none()
        .rounded(look.r_xs)
        .bg(look.sunk2)
        .flex()
        .items_center()
        .justify_center()
        .text_step(PX_15)
        .font_weight(gpui::FontWeight(650.))
        .child(
            login
                .display_name(provider)
                .chars()
                .next()
                .unwrap_or_default()
                .to_uppercase()
                .to_string(),
        )
}

pub fn failure_copy(reason: &str, machine: &str) -> String {
    match reason {
        "environment_offline" => format!("{machine} is offline"),
        "forbidden" => format!(
            "This device can’t read accounts on {machine}. Pair it again to restore access."
        ),
        "" => format!("Couldn’t read accounts on {machine}"),
        reason => format!("Couldn’t read accounts on {machine} ({reason})"),
    }
}

pub fn rotation(
    snapshot: &AccountsSnapshot,
    view: &rules::ProviderLogins,
    now: i64,
    look: &MiniTokens,
) -> Div {
    let line = rules::rotation_line(snapshot.rotation.as_ref());
    let mut status = div()
        .flex()
        .items_center()
        .gap_2()
        .text_step(PX_12)
        .text_color(look.ink3);
    if let rules::RotationLine::Switching {
        from_account_id,
        to_account_id,
        ..
    } = &line
    {
        let name = |id: &Option<String>, fallback: &str| {
            id.as_ref()
                .and_then(|id| view.logins.iter().find(|login| login.id == *id))
                .map_or_else(
                    || fallback.to_owned(),
                    |login| login.display_name(view.provider.as_str()),
                )
        };
        status = status
            .child(
                div()
                    .text_color(look.ink)
                    .child(name(from_account_id, "One login")),
            )
            .child("→")
            .child(
                div()
                    .text_color(look.ink)
                    .child(name(to_account_id, "the next")),
            );
    }
    status.child(rules::rotation_line_text(
        &line,
        now,
        ClockFormat::TwentyFourHour,
        &TimeZone::system(),
        &*system_dates(),
    ))
}

pub fn identity(login: &LoginView, provider: &str, now: i64, look: &MiniTokens) -> Stateful<Div> {
    let details = rules::login_details(login, now, &TimeZone::system(), &*system_dates());
    let plan = rules::plan_label(
        login
            .identity
            .as_ref()
            .and_then(|identity| identity.plan.as_deref()),
    );
    div()
        .id(format!("account-identity-{}", login.id))
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .tooltip(ui::tooltip(details, look))
        .child(
            div()
                .flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .truncate()
                        .text_step(PX_15)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(login.display_name(provider)),
                )
                .children(plan.map(|plan| {
                    div()
                        .px_2()
                        .py(px(1.))
                        .rounded_full()
                        .bg(look.sunk2)
                        .text_step(PX_11)
                        .text_color(look.ink2)
                        .child(plan)
                })),
        )
        .child(
            div()
                .text_step(PX_12)
                .truncate()
                .text_color(look.ink3)
                .child(rules::login_identity_line(login, provider)),
        )
}

pub fn status(login: &LoginView, provider: &str, now: i64, look: &MiniTokens) -> Stateful<Div> {
    let clock = ClockFormat::TwentyFourHour;
    let tz = TimeZone::system();
    let text = system_dates();
    let mut status = div()
        .id(format!("account-status-{}", login.id))
        .flex()
        .flex_col()
        .gap_3()
        .w_full()
        .text_step(PX_13)
        .text_color(look.ink3);
    if login.place_ids.is_empty() && provider == "opencode" {
        return status.child("A parked key has no usage");
    }
    if let Some(problem) = rules::login_problem(login.status, login.expires_at, now).or(matches!(
        login.status,
        AccountStatus::Unknown | AccountStatus::Uncertain
    )
    .then_some("Account status unknown"))
    {
        status = status.child(div().text_color(look.attn).child(problem));
    }
    match usage_state(&login.usage, provider, now, false) {
        UsageState::Reading => status.child(div().text_color(look.ink3).child("Reading usage…")),
        UsageState::Unavailable(message) => {
            status.child(div().text_color(look.ink3).child(message))
        }
        UsageState::Blocked {
            message, action, ..
        } => status
            .child(
                div()
                    .debug_selector(|| "login-account-blocked".to_owned())
                    .text_color(look.attn)
                    .child(message),
            )
            .children(action.map(|action| {
                button(
                    format!("account-action-{}", login.id),
                    action.label,
                    None,
                    (Tone::Quiet, Size::Small),
                    true,
                    look,
                )
                .self_start()
                .on_click(move |_, _, cx| cx.open_url(action.url))
            })),
        UsageState::Stale(failed) => status.child(
            div()
                .debug_selector(|| "login-usage-stale".to_owned())
                .text_color(look.attn)
                .child(rules::stale_read_text(&failed, now, clock, &tz, &*text)),
        ),
        UsageState::Windows { rows, failed } => {
            let mut meters = div()
                .flex()
                .flex_col()
                .gap_2()
                .w_full()
                .when(login.place_ids.is_empty(), |meters| meters.opacity(0.78));
            for (index, quota) in rows.iter().enumerate() {
                let (window, used) = (&quota.window, quota.used);
                let tone = MeterTone::from(quota.tone);
                meters = meters.child(
                    div()
                        .id(format!("usage-{}-{index}", login.id))
                        .debug_selector({
                            let selector = format!("usage-{}-{index}", login.id);
                            move || selector
                        })
                        .tooltip(ui::tooltip(
                            rules::meter_title(window.resets_at, now, clock, &tz, &*text),
                            look,
                        ))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .justify_between()
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_step(PX_13)
                                        .font_weight(gpui::FontWeight(560.))
                                        .text_color(look.ink2)
                                        .child(window.label.clone()),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .items_baseline()
                                        .text_step(PX_15)
                                        .text_color(match tone {
                                            MeterTone::Warm => look.tone2,
                                            MeterTone::Hot => look.attn,
                                            _ => look.ink,
                                        })
                                        .font_weight(gpui::FontWeight(500.))
                                        .child(if used >= 100. {
                                            "Full".into()
                                        } else {
                                            format!("{}", used.round())
                                        })
                                        .when(used < 100., |value| {
                                            value.child(div().ml(px(2.)).opacity(0.42).child("%"))
                                        }),
                                ),
                        )
                        .child(UsageMeter::bar(
                            quota.fill,
                            tone,
                            MeterLook {
                                bar_height: px(4.),
                                track: look.sunk2,
                                normal: look.ink.opacity(0.5),
                                warm: look.tone2,
                                ..MeterLook::minibot(look)
                            },
                        ))
                        .child(div().text_color(look.ink3).text_step(PX_12).child(
                            rules::meter_footer(window.resets_at, now, clock, &tz, &*text),
                        )),
                );
            }
            status = status.child(meters);
            if let Some(failed) = failed {
                status = status.child(
                    div()
                        .text_color(look.attn)
                        .child(rules::failed_read_text(&failed, now, &tz, &*text)),
                );
            }
            status
        }
    }
}

pub fn places(
    login: &LoginView,
    view: &rules::ProviderLogins,
    snapshot: &AccountsSnapshot,
    look: &MiniTokens,
) -> Div {
    let mut badges = div().flex().flex_wrap().gap_2();
    for badge in rules::login_state_badges(&login.id, &login.place_ids, &view.places) {
        badges = badges.child(
            div()
                .id(format!("account-place-{}-{}", login.id, badge.key))
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .h(px(24.))
                .text_step(PX_12)
                .font_weight(gpui::FontWeight(560.))
                .text_color(if badge.harness.is_none() || badge.behind_token {
                    look.ink3
                } else {
                    look.ink
                })
                .rounded_full()
                .bg(if badge.harness.is_some() && !badge.behind_token {
                    look.accent.blend(look.sunk.opacity(0.89))
                } else {
                    look.sunk
                })
                .children(
                    badge
                        .harness
                        .map(|harness| ui::mark(harness.as_str(), look.ink, 18.)),
                )
                .when(badge.harness.is_none(), |badge| {
                    badge.child(Icon::new(LucideIcon::Archive, px(14.), look.ink3))
                })
                .child(badge.label),
        );
    }
    if let Some(swap) = rules::rotation_swap(snapshot.rotation.as_ref(), &login.id) {
        badges = badges.child(div().text_color(look.ink3).child(match swap {
            rules::RotationSwap::In => "Switching in",
            rules::RotationSwap::Out => "Switching out",
        }));
    }
    badges
}

const MENU_ITEM_HEIGHT: f32 = 40.;
const MENU_ICON: f32 = 15.;
const MENU_WEIGHT: f32 = 520.;
const MENU_INSET: f32 = 8.;
const MENU_DISABLED: f32 = 0.5;

pub fn menu_item(
    id: String,
    label: &str,
    icon: LucideIcon,
    detail: Option<String>,
    danger: bool,
    enabled: bool,
    look: &MiniTokens,
) -> Stateful<Div> {
    let selector = id.clone();
    let ink = if danger { look.attn } else { look.ink };
    let hover = look.sunk;
    div()
        .id(gpui::SharedString::from(id))
        .debug_selector(move || selector.clone())
        .named(gpui::Role::Button, label.to_owned())
        .pressable(look)
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_2()
        .gap_y(gpui::px(2.))
        .min_h(gpui::px(MENU_ITEM_HEIGHT))
        .px_3()
        .py_2()
        .rounded(look.r - gpui::px(MENU_INSET))
        .text_step(PX_14)
        .font_weight(gpui::FontWeight(MENU_WEIGHT))
        .text_color(ink)
        .whitespace_nowrap()
        .when(enabled, |item| {
            item.cursor_pointer().hover(move |style| style.bg(hover))
        })
        .when(!enabled, |item| {
            item.opacity(MENU_DISABLED)
                .cursor_default()
                .capture_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .capture_any_mouse_up(|_, _, cx| cx.stop_propagation())
                .capture_key_down(|_, _, cx| cx.stop_propagation())
                .capture_key_up(|_, _, cx| cx.stop_propagation())
        })
        .child(Icon::new(icon, gpui::px(MENU_ICON), ink))
        .child(label.to_owned())
        .children(detail.map(|detail| {
            div()
                .w_full()
                .text_step(PX_12)
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(look.ink3)
                .child(detail)
        }))
}

pub fn panel(look: &MiniTokens) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .bg(look.surface)
        .text_color(look.ink)
        .rounded(look.r_lg)
}

#[cfg(test)]
#[path = "details_tests.rs"]
mod tests;

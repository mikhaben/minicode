use gpui::{Div, FontWeight, SharedString, div, prelude::*, px};
use jiff::tz::TimeZone;
use minicode_app_client::accounts::UsageState;
use minicode_app_client::rules::accounts::{self as rules, LoginView};
use minicode_app_client::rules::time::ClockFormat;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::Button;
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_11, PX_11_5, PX_12, PX_13, PX_14, PX_15, TypeScaled};
use minicode_ui::usage_meter::{MeterLook, MeterTone, UsageMeter};

pub(super) const CARD_GAP: f32 = 12.;

#[path = "usage_layout.rs"]
mod usage_layout;

#[derive(Clone, Copy)]
pub(super) struct UsageDisplay {
    pub remaining: bool,
}

pub(crate) fn clock(cx: &gpui::App) -> ClockFormat {
    let preference = cx.try_global::<crate::settings::appearance::Preferences>();
    minicode_app_core::clock::clock_format(
        preference.map_or("system", |prefs| prefs.clock.as_str()),
    )
}

pub(crate) fn usage(
    usage: &UsageState,
    action: SharedString,
    remaining: bool,
    now: i64,
    clock: ClockFormat,
    theme: &Theme,
) -> Div {
    usage_rows(
        usage,
        action,
        UsageDisplay { remaining },
        now,
        clock,
        theme,
        usize::MAX,
    )
}

pub(super) fn card_usage(
    usage: &UsageState,
    action: SharedString,
    display: UsageDisplay,
    now: i64,
    clock: ClockFormat,
    theme: &Theme,
    below: impl Fn() -> Option<gpui::AnyElement>,
) -> impl IntoElement {
    let with_below = |meters: Div| {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(CARD_GAP))
            .child(meters.w_full())
            .children(below())
    };
    usage_layout::UsageLayout::new(
        with_below(usage_rows(
            usage,
            action.clone(),
            display,
            now,
            clock,
            theme,
            2,
        )),
        with_below(usage_rows(usage, action, display, now, clock, theme, 1)),
    )
}

fn usage_rows(
    usage: &UsageState,
    action: SharedString,
    display: UsageDisplay,
    now: i64,
    clock: ClockFormat,
    theme: &Theme,
    columns: usize,
) -> Div {
    let tz = TimeZone::system();
    let text = minicode_app_core::clock::system_dates();
    let mut body = div().flex().flex_col().gap_3();
    match usage {
        UsageState::Reading => body.child(
            div()
                .text_color(theme.text_tertiary)
                .child("Reading usage…"),
        ),
        UsageState::Unavailable(message) => {
            body.child(div().text_color(theme.text_tertiary).child(message.clone()))
        }
        UsageState::Blocked {
            message,
            action: link,
            ..
        } => body
            .items_start()
            .child(
                div()
                    .debug_selector(|| "login-account-blocked".to_owned())
                    .text_color(theme.needs)
                    .child(message.clone()),
            )
            .children(link.map(|link| {
                let selector = action.to_string();
                div().debug_selector(move || selector).child(
                    Button::secondary(action, link.label)
                        .on_click(move |_, _, cx| cx.open_url(link.url)),
                )
            })),
        UsageState::Stale(failed) => body.child(
            div()
                .debug_selector(|| "login-usage-stale".to_owned())
                .text_color(theme.needs)
                .child(rules::stale_read_text(failed, now, clock, &tz, &*text)),
        ),
        UsageState::Windows { rows, failed } => {
            let mut meters = div().flex().flex_col().gap_3();
            let mut row = div().flex().gap_4();
            for (index, quota) in rows.iter().enumerate() {
                let window = &quota.window;
                let tone = MeterTone::from(quota.tone);
                row = row.child(
                    div()
                        .id(format!("usage-{index}"))
                        .debug_selector({
                            let label = window.label.clone();
                            move || format!("account-meter-{label}")
                        })
                        .tooltip(tooltip(rules::meter_title(
                            window.resets_at,
                            now,
                            clock,
                            &tz,
                            &*text,
                        )))
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap_2()
                                .mb(px(7.))
                                .justify_between()
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_step(PX_11_5)
                                        .text_color(theme.text_tertiary)
                                        .child(window.label.clone()),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_step(PX_15)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .letter_spacing(PX_15.tracking(-0.01))
                                        .text_color(match tone {
                                            MeterTone::Hot | MeterTone::Warm => {
                                                MeterLook::minicode(theme).tone(tone)
                                            }
                                            _ => theme.text,
                                        })
                                        .child(if quota.used >= 100. {
                                            "Full".to_owned()
                                        } else if display.remaining {
                                            format!("{}% left", quota.shown.round())
                                        } else {
                                            format!("{}%", quota.shown.round())
                                        }),
                                ),
                        )
                        .child(UsageMeter::bar(
                            quota.fill,
                            tone,
                            MeterLook::minicode(theme),
                        ))
                        .child(
                            div()
                                .mt(px(6.))
                                .text_step(PX_11)
                                .text_color(theme.text_tertiary)
                                .child(rules::meter_footer(
                                    window.resets_at,
                                    now,
                                    clock,
                                    &tz,
                                    &*text,
                                )),
                        ),
                );
                if (index + 1) % columns == 0 || index + 1 == rows.len() {
                    meters = meters.child(row);
                    row = div().flex().gap_4();
                }
            }
            body = body.child(meters);
            if let Some(failed) = failed {
                body = body.child(
                    div()
                        .text_color(theme.needs)
                        .child(rules::failed_read_text(failed, now, &tz, &*text)),
                );
            }
            body
        }
    }
}

pub(super) fn identity(
    login: &LoginView,
    provider: &str,
    now: i64,
    theme: &Theme,
    editor: Option<gpui::AnyElement>,
) -> Div {
    let plan = rules::plan_label(
        login
            .identity
            .as_ref()
            .and_then(|identity| identity.plan.as_deref()),
    );
    let name = login.display_name(provider);
    let details = div()
        .id(SharedString::from(format!("login-details-{}", login.id)))
        .min_w_0()
        .flex_1()
        .when_some(
            Some(rules::login_details(
                login,
                now,
                &TimeZone::system(),
                &*minicode_app_core::clock::system_dates(),
            ))
            .filter(|details| editor.is_none() && !details.is_empty()),
            |column, details| column.tooltip(tooltip(details)),
        )
        .child(
            editor.unwrap_or_else(|| identity_name(name.clone(), plan, theme).into_any_element()),
        )
        .child(identity_caption(
            rules::login_identity_line(login, provider),
            theme,
        ));
    identity_row(&name, details, theme)
}

fn identity_name(name: String, plan: Option<String>, theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(7.))
        .text_step(PX_13.em(13.5 / 13.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(div().truncate().child(name))
        .children(plan.map(|plan| {
            div()
                .rounded(RADIUS_DESKTOP.xs)
                .px(px(5.))
                .py(px(1.))
                .bg(theme.fill_control)
                .text_step(PX_11)
                .text_color(theme.text_secondary)
                .child(plan)
        }))
}

fn identity_caption(text: String, theme: &Theme) -> Div {
    div()
        .mt(px(1.))
        .truncate()
        .text_step(PX_12)
        .text_color(theme.text_tertiary)
        .child(text)
}

fn identity_row(name: &str, details: impl IntoElement, theme: &Theme) -> Div {
    let initial = name
        .chars()
        .next()
        .map(|letter| letter.to_uppercase().to_string())
        .unwrap_or_default();
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(11.))
        .child(
            div()
                .size(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(RADIUS_DESKTOP.md)
                .bg(theme.fill_control)
                .text_color(theme.text_secondary)
                .text_step(PX_14)
                .font_weight(FontWeight::SEMIBOLD)
                .child(initial),
        )
        .child(details)
}

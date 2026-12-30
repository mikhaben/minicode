use super::*;
use gpui::{AnyElement, FontWeight, Role, SharedString, div, px};
use minicode_app_client::rules::accounts as rules;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::controls::{Toggle, ToggleLook};
use minicode_ui::focus::ButtonStop;
use minicode_ui::icon::HugeIcon;
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};
use minicode_ui::{Icon, theme};

impl AccountsOverview {
    pub(super) fn render_rotation(&mut self, cx: &Context<Self>) -> Option<AnyElement> {
        let look = *theme(cx);
        let mut rows = Vec::new();
        for page in &self.pages {
            let value = page.read(cx);
            let Some(row) = rules::rotation_row(value.f.snapshot.as_ref()) else {
                continue;
            };
            let title = value.kind().title();
            let key = value.kind().as_str().to_owned();
            let selector = key.clone();
            let expanded = *self.rotation_open.entry(key.clone()).or_insert(row.enabled);
            let issue = rules::rotation_control_issue(
                value.error().as_deref(),
                value.f.snapshot.as_ref(),
                rules::UNMANAGED_ROTATION_NOTE,
            );
            let disabled = value.busy() || issue.is_some();
            let owner = page.clone();
            let mut block = div()
                .border_b_1()
                .border_color(look.stroke_separator)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .py(px(4.))
                        .pr(px(16.))
                        .pl(px(6.))
                        .child(
                            div()
                                .id(SharedString::from(format!("rotation-expand-{key}")))
                                .debug_selector({
                                    let key = key.clone();
                                    move || format!("rotation-expand-{key}")
                                })
                                .named(Role::Button, title)
                                .button_stop()
                                .relative()
                                .children(minicode_ui::locator::locator(
                                    cx,
                                    minicode_ui::locator::Target::Press,
                                    Some(format!("rotation-expand-{key}").into()),
                                    title.into(),
                                ))
                                .flex_1()
                                .min_w_0()
                                .px(px(6.))
                                .py(px(8.))
                                .rounded(RADIUS_DESKTOP.md)
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(Icon::new(
                                    if expanded {
                                        HugeIcon::ChevronDown
                                    } else {
                                        HugeIcon::ChevronRight
                                    },
                                    px(14.),
                                    look.text_tertiary,
                                ))
                                .child(
                                    div()
                                        .size(px(28.))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(RADIUS_DESKTOP.md)
                                        .bg(look.fill_hover)
                                        .child(minicode_ui::harness::harness_mark(
                                            &minicode_connection::minicode_protocol::HarnessId::new(
                                                value.kind().as_str(),
                                            ),
                                            px(17.),
                                            look.text_secondary,
                                        )),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .text_step(PX_13)
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .text_step(PX_12)
                                                .text_color(look.text_tertiary)
                                                .child(
                                                    if value.busy()
                                                        || value
                                                            .running(&minicode_app_client::accounts::Op::Rotation)
                                                    {
                                                        "Saving…"
                                                    } else {
                                                        rules::rotation_status(
                                                            value.f.snapshot.as_ref().and_then(
                                                                |snapshot| {
                                                                    snapshot.rotation.as_ref()
                                                                },
                                                            ),
                                                        )
                                                    },
                                                ),
                                        ),
                                )
                                .on_click(cx.listener(move |overview, _, _, cx| {
                                    overview.rotation_open.insert(selector.clone(), !expanded);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Toggle::new(
                                format!("rotation-provider-{}", value.kind().as_str()),
                                format!("{title} auto-rotate"),
                                value.shown_value(&minicode_app_client::accounts::Op::Rotation, row.enabled),
                                ToggleLook::minicode(&look),
                            )
                            .disabled(disabled)
                            .pending(value.running(&minicode_app_client::accounts::Op::Rotation))
                            .on_change(
                                crate::settings::with_switch_sound(move |enabled, _, cx| {
                                    owner.update(cx, |page, cx| page.rotate(enabled, cx))
                                }),
                            ),
                        ),
                )
                .children(issue.map(|issue| {
                    div()
                        .px_4()
                        .pb_2()
                        .text_step(PX_12)
                        .text_color(look.needs)
                        .child(issue)
                }))
                .children(
                    value
                        .f
                        .snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.rotation.as_ref())
                        .and_then(|rotation| rotation.error.clone())
                        .map(|error| {
                            let key = key.clone();
                            div()
                                .debug_selector(move || format!("rotation-error-{key}"))
                                .px_4()
                                .pb_2()
                                .text_step(PX_12)
                                .text_color(look.failed)
                                .child(error)
                        }),
                );
            if expanded {
                let view = value.view();
                let rotation = value
                    .f
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.rotation.as_ref());
                let name_of = |id: Option<&String>| {
                    let id = id?;
                    view.logins
                        .iter()
                        .find(|login| &login.id == id)
                        .map(|login| login.display_name(value.kind().as_str()))
                };
                let switching = rotation
                    .filter(|rotation| {
                        matches!(
                            rotation.state,
                            AccountRotationState::Waiting | AccountRotationState::Switching
                        )
                    })
                    .and_then(|rotation| name_of(rotation.to_account_id.as_ref()));
                let now = jiff::Timestamp::now().as_millisecond();
                let details = div()
                    .mx_4()
                    .ml(px(58.))
                    .text_step(PX_12)
                    .text_color(look.text_tertiary)
                    .children(switching.map(|name| {
                        let key = key.clone();
                        div()
                            .debug_selector(move || format!("rotation-switching-{key}"))
                            .mb_2()
                            .child(format!("Switching to {name}"))
                    }))
                    .children(
                        rotation
                            .and_then(|rotation| rotation.next_resume_at)
                            .map(|at| {
                                div().mb_2().child(format!(
                                    "Next attempt at {}",
                                    minicode_app_client::rules::time::format_day_time(
                                        at,
                                        now,
                                        super::details::clock(cx),
                                        &jiff::tz::TimeZone::system(),
                                        &*minicode_app_core::clock::system_dates(),
                                    )
                                ))
                            }),
                    )
                    .when_some(
                        rotation.filter(|rotation| !rotation.blocked_sessions.is_empty()),
                        |details, rotation| {
                            let key = key.clone();
                            details.child(
                                div()
                                    .debug_selector(move || format!("rotation-blocked-{key}"))
                                    .mb_3()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .children(rotation.blocked_sessions.iter().map(|blocker| {
                                        format!("{}: {}", blocker.session_id, blocker.reason)
                                    })),
                            )
                        },
                    );
                block = block.child(details);
                let mut logins = div()
                    .mx_4()
                    .mt(px(2.))
                    .mb_4()
                    .ml(px(58.))
                    .border_1()
                    .border_color(look.stroke_separator)
                    .rounded(RADIUS_DESKTOP.md);
                for login in row.logins {
                    let Some(account) = view
                        .logins
                        .iter()
                        .find(|account| account.id == login.account_id)
                    else {
                        continue;
                    };
                    let name = account.display_name(value.kind().as_str());
                    let subline = rules::login_subline(
                        account.label.as_deref(),
                        account.identity.as_ref(),
                        account.kind,
                        value.kind().as_str(),
                    );
                    let op =
                        minicode_app_client::accounts::Op::RotationLogin(login.account_id.clone());
                    let saving = value.running(&op);
                    let included = value.shown_value(&op, login.included);
                    let owner = page.clone();
                    logins = logins.child(
                        div()
                            .id(SharedString::from(format!(
                                "rotation-login-{}",
                                login.account_id
                            )))
                            .debug_selector({
                                let id = login.account_id.clone();
                                move || format!("rotation-login-{id}")
                            })
                            .named(Role::CheckBox, format!("Include {name}"))
                            .aria_toggled(if included {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .relative()
                            .children(minicode_ui::locator::locator(
                                cx,
                                minicode_ui::locator::Target::Press,
                                Some(format!("rotation-login-{}", login.account_id).into()),
                                format!("Include {name}").into(),
                            ))
                            .when(disabled, |row| {
                                row.opacity(minicode_theme::OPACITY.disabled)
                            })
                            .when(!disabled && !saving, |row| {
                                row.button_stop().cursor_pointer()
                            })
                            .flex()
                            .items_center()
                            .gap_3()
                            .px_3()
                            .py(px(9.))
                            .hover(|row| row.bg(look.fill_subtle))
                            .child(
                                div()
                                    .size(px(16.))
                                    .relative()
                                    .flex_none()
                                    .rounded(RADIUS_DESKTOP.xs)
                                    .border_1()
                                    .border_color(look.stroke_control)
                                    .when(saving, |check| {
                                        check.child(
                                            div()
                                                .absolute()
                                                .inset_0()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(minicode_ui::spinner::loader(
                                                    SharedString::from(format!(
                                                        "rotation-login-saving-{}",
                                                        login.account_id
                                                    )),
                                                    px(12.),
                                                    look.text_tertiary,
                                                )),
                                        )
                                    })
                                    .when(included && !saving, |check| {
                                        check.bg(look.accent).child(
                                            div()
                                                .absolute()
                                                .inset_0()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(Icon::new(
                                                    HugeIcon::Check,
                                                    px(14.),
                                                    look.on_accent,
                                                )),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .size(px(26.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(RADIUS_DESKTOP.sm)
                                    .bg(look.fill_control)
                                    .text_step(PX_12)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(
                                        name.chars()
                                            .next()
                                            .unwrap_or_default()
                                            .to_uppercase()
                                            .to_string(),
                                    ),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_step(PX_13)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(name),
                                    )
                                    .children(subline.map(|line| {
                                        div()
                                            .text_step(PX_12.em(11.5 / 12.))
                                            .text_color(look.text_tertiary)
                                            .child(line)
                                    })),
                            )
                            .on_click(move |_, _, cx| {
                                if disabled || saving {
                                    return;
                                }
                                owner.update(cx, |page, cx| {
                                    page.include_in_rotation(
                                        login.account_id.clone(),
                                        !included,
                                        cx,
                                    )
                                })
                            }),
                    );
                }
                block = block.child(logins);
            }
            rows.push(block);
        }
        if rows.is_empty() {
            return None;
        }
        Some(
            div()
                .pb(px(18.))
                .child(
                    div()
                        .mb(px(10.))
                        .text_step(PX_13)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Auto-rotate"),
                )
                .child(
                    div()
                        .rounded(RADIUS_DESKTOP.lg)
                        .border_1()
                        .border_color(look.stroke_control)
                        .bg(look.fill_subtle)
                        .children(rows),
                )
                .into_any_element(),
        )
    }
}

use super::components;
use super::*;
use gpui::{AnyElement, FontWeight, InteractiveElement, IntoElement, SharedString, div, px};
use minicode_app_client::accounts::usage_state;
use minicode_app_client::rules::accounts as rules;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::controls::{Toggle, ToggleLook};
use minicode_ui::type_scale::{PX_11, PX_12, TypeScaled};
use minicode_ui::{Button, theme};

#[cfg(test)]
#[path = "layout_tests.rs"]
mod layout_tests;

impl AccountsPage {
    pub(super) fn render_accounts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = *theme(cx);
        let connected = self.f.online;
        if !connected && self.f.snapshot.is_none() {
            return div()
                .id("accounts-offline")
                .debug_selector(|| "accounts-offline".into())
                .flex()
                .flex_col()
                .gap_3()
                .text_color(look.text_tertiary)
                .child(self.kind().title())
                .child("This machine isn’t connected. Accounts will appear when it reconnects.")
                .children(
                    self.error()
                        .map(|error| div().text_color(look.failed).child(error)),
                )
                .child(
                    Button::secondary("retry-account-connection", "Retry connection")
                        .on_click(cx.listener(|page, _, _, cx| page.machine.reconnect(cx))),
                )
                .into_any_element();
        }
        let view = self.view();
        let managed = connected
            && self
                .f
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| rules::credentials_state(&snapshot.manager).managed);
        let harness = self.kind().as_str();
        let mut page = components::provider_section(
            harness,
            crate::composer::brand_name(&minicode_connection::minicode_protocol::HarnessId::new(
                harness,
            ))
            .unwrap_or(self.kind().title()),
            view.logins.is_empty(),
            div()
                .relative()
                .flex()
                .gap_2()
                .when(self.add_menu, |trigger| {
                    trigger.child(self.add_anchor.probe())
                })
                .child(gpui::RenderOnce::render(
                    components::add_login("signin", self.provider != AccountProvider::Opencode)
                        .disabled(
                            self.busy() || (!managed && self.provider == AccountProvider::Opencode),
                        )
                        .on_click(cx.listener(|page, _, _, cx| {
                            if page.provider == AccountProvider::Opencode {
                                let provider = page.provider;
                                page.open_dialog(
                                    Dialog::Secret {
                                        provider,
                                        account: None,
                                    },
                                    cx,
                                );
                            } else {
                                page.menu = None;
                                page.add_menu = !page.add_menu;
                                cx.notify();
                            }
                        })),
                    window,
                    cx,
                )),
            &look,
        );
        if !connected {
            page = page.child("This machine is offline. Showing the last accounts read from it.");
        }
        page = page.children(self.render_failed_signin(managed, cx));
        if self.f.snapshot.is_some() {
            let mut tiles = components::login_grid(window);
            for login in rules::order_logins(&view.logins) {
                let id = login.id.clone();
                let working = self.place_change(&login.id).is_some()
                    || self.running(&Op::Forget(login.id.clone()))
                    || self.running(&Op::Reset(login.id.clone()));
                let mut card = components::login_tile(&id, &look)
                .child(components::login_tile_header(
                    super::details::identity(
                        &login,
                        view.provider.as_str(),
                        jiff::Timestamp::now().as_millisecond(),
                        &look,
                        matches!(self.dialog(), Some(Dialog::Name { account, .. }) if *account == login.id)
                            .then(|| {
                                let return_focus = minicode_ui::focus::tab_stop(
                                    SharedString::from(format!("account-actions-{}", login.id)),
                                    window,
                                    cx,
                                );
                                div()
                                    .id("inline-account-name")
                                    .w_full()
                                    .on_key_down(cx.listener(
                                        move |page, event: &gpui::KeyDownEvent, window, cx| {
                                            if event.keystroke.key == "escape" {
                                                if matches!(page.dialog(), Some(Dialog::Name { .. })) {
                                                    page.name_blur = None;
                                                    page.close_dialog(cx);
                                                    return_focus.focus(window, cx);
                                                }
                                                cx.stop_propagation();
                                                cx.notify();
                                            }
                                        },
                                    ))
                                    .child(minicode_ui::TextInput::new(
                                        "inline-account-name-input",
                                        self.secret.clone(),
                                        minicode_ui::InputLook {
                                            border: Some(look.accent.opacity(0.6)),
                                            focus_border: Some(look.accent.opacity(0.6)),
                                            ..minicode_ui::InputLook::minicode(&look)
                                                .height(px(24.))
                                                .padding_x(px(6.))
                                                .fill(look.scrim)
                                        },
                                    ))
                                    .into_any_element()
                            }),
                    ),
                    components::login_actions(
                        &login.id,
                        login.display_name(view.provider.as_str()),
                        self.busy() || !connected,
                        working,
                        (self.menu.as_ref() == Some(&id)).then_some(&self.menu_anchor),
                        cx.listener(move |page, _, _, cx| {
                            page.add_menu = false;
                            page.notice = None;
                            page.menu = Some(id.clone());
                            cx.notify();
                        }),
                    ),
                ));
                let notices = self.notice_badges(&login, window, cx);
                card = card.child(
                    div().flex().gap_2().children(
                        rules::login_state_badges(&login.id, &login.place_ids, &view.places)
                            .into_iter()
                            .map(|badge| {
                                super::notices::chip(
                                    if badge.harness.is_none() {
                                        minicode_ui::BadgeTone::Park
                                    } else {
                                        minicode_ui::BadgeTone::Neutral
                                    },
                                    &look,
                                )
                                .children(badge.harness.map(|harness| {
                                    minicode_ui::harness::harness_mark(
                                        &harness,
                                        px(12.),
                                        look.text_secondary,
                                    )
                                }))
                                .child(badge.label)
                                .into_any_element()
                            })
                            .chain(notices),
                    ),
                );
                if let Some(snapshot) = &self.f.snapshot {
                    card = card.children(
                        rules::rotation_swap(snapshot.rotation.as_ref(), &login.id).map(|swap| {
                            div().text_color(look.needs).child(match swap {
                                rules::RotationSwap::Out => "Switching from this account",
                                rules::RotationSwap::In => "Switching to this account",
                            })
                        }),
                    );
                }
                let resets = || {
                    (!login.resets.is_empty()).then(|| {
                        let now = jiff::Timestamp::now().as_millisecond();
                        let tz = jiff::tz::TimeZone::system();
                        let text = minicode_app_core::clock::system_dates();
                        div()
                            .id(SharedString::from(format!("resets-{}", login.id)))
                            .debug_selector({
                                let id = login.id.clone();
                                move || format!("login-resets-{id}")
                            })
                            .named(gpui::Role::List, "Limit resets")
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .border_t_1()
                            .border_color(look.stroke_separator)
                            .pt(px(10.))
                            .text_step(PX_11)
                            .children(login.resets.iter().map(|reset| {
                                let row = div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .truncate()
                                            .text_color(look.text_tertiary)
                                            .child(reset.title.clone()),
                                    )
                                    .children(reset.expires_at.map(|at| {
                                        div()
                                            .flex_none()
                                            .whitespace_nowrap()
                                            .text_color(look.text_secondary)
                                            .font_features(minicode_ui::tabular_nums())
                                            .child(format!(
                                                "until {}",
                                                minicode_app_client::rules::time::format_day_time(
                                                    at,
                                                    now,
                                                    super::details::clock(cx),
                                                    &tz,
                                                    &*text,
                                                )
                                            ))
                                    }));
                                let why = reset.unavailable.clone().map(|why| {
                                    let selector = format!("login-reset-unavailable-{}", reset.id);
                                    div()
                                        .debug_selector(move || selector.clone())
                                        .text_color(look.text_faint)
                                        .child(why)
                                });
                                div().flex().flex_col().child(row).children(why)
                            }))
                            .into_any_element()
                    })
                };
                let (now, remaining) = (
                    jiff::Timestamp::now().as_millisecond(),
                    super::overview::remaining(cx),
                );
                card = card.child(super::details::card_usage(
                    &usage_state(&login.usage, view.provider.as_str(), now, remaining),
                    SharedString::from(format!("account-action-{}", login.id)),
                    super::details::UsageDisplay { remaining },
                    now,
                    super::details::clock(cx),
                    &look,
                    resets,
                ));
                tiles = tiles.child(card);
            }
            let signing_in = self
                .f
                .sign_in
                .as_ref()
                .is_some_and(|progress| !rules::sign_in_ended(progress.state));
            tiles = tiles.children(self.render_pending_signin(cx));
            if !view.logins.is_empty() || signing_in {
                page = page.child(tiles.rounded_b(RADIUS_DESKTOP.lg));
            }
        } else {
            page = page.child("Loading accounts…");
        }
        page.children(self.render_menu(&view, cx))
            .children(self.render_notice(&view, managed, window, cx))
            .children(self.render_add_menu(managed, window, cx))
            .children(self.render_dialog(window, cx))
            .children(
                self.error()
                    .filter(|_| self.dialog().is_none())
                    .map(|error| div().text_color(look.failed).child(error)),
            )
            .children(
                self.f
                    .flow
                    .not_activated
                    .clone()
                    .filter(|_| self.dialog().is_none())
                    .map(|(_, notice)| {
                        div()
                            .id("signin-not-activated")
                            .debug_selector(|| "signin-not-activated".into())
                            .text_color(look.needs)
                            .child(notice)
                    }),
            )
            .when(self.error().is_some(), |page| {
                page.child(
                    Button::secondary("retry-account-read", "Refresh accounts")
                        .on_click(cx.listener(|page, _, _, cx| page.refresh(cx))),
                )
            })
            .into_any_element()
    }

    fn render_failed_signin(&self, managed: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let progress = self.f.sign_in.as_ref().filter(|progress| {
            matches!(progress.state, SignInState::Failed | SignInState::Expired)
        })?;
        let look = *theme(cx);
        let id = progress.signin_id.clone();
        let title = format!(
            "{} sign-in {}",
            self.kind().title(),
            if progress.state == SignInState::Expired {
                "expired"
            } else {
                "failed"
            }
        );
        let flow = progress.flow;
        let account = progress.account_id.clone();
        Some(
            div()
                .id("signin-failed")
                .named(gpui::Role::Alert, title.clone())
                .flex()
                .items_center()
                .gap_3()
                .border_b_1()
                .border_color(look.stroke_separator)
                .bg(look.failed_soft)
                .px_4()
                .py(px(10.))
                .child(
                    div()
                        .size(px(28.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(RADIUS_DESKTOP.md)
                        .bg(look.failed_soft)
                        .child(minicode_ui::Icon::new(
                            minicode_ui::HugeIcon::CircleAlert,
                            px(14.),
                            look.failed,
                        )),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .text_step(PX_12.em(12.5 / 12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(look.failed)
                                .child(title),
                        )
                        .children(progress.error.clone().map(|error| {
                            div()
                                .mt(px(2.))
                                .text_step(PX_11.em(11.5 / 11.))
                                .text_color(look.text_tertiary)
                                .child(error)
                        })),
                )
                .child(
                    Button::secondary("retry-signin", "Try again")
                        .disabled(!managed || self.busy())
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.signin(flow, account.clone(), cx);
                        })),
                )
                .when(
                    matches!(
                        self.provider,
                        AccountProvider::Claude | AccountProvider::Antigravity
                    ) && flow == SignInFlow::Loopback,
                    |notice| {
                        let account = progress.account_id.clone();
                        notice.child(
                            Button::secondary("retry-signin-code", "Sign in with code")
                                .disabled(!managed || self.busy())
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.signin(SignInFlow::Code, account.clone(), cx);
                                })),
                        )
                    },
                )
                .child(
                    minicode_ui::IconButton::new(
                        "dismiss-failed-signin",
                        minicode_ui::HugeIcon::X,
                        px(15.),
                        "Dismiss",
                    )
                    .size(minicode_ui::button::IconButtonSize::Large)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        let id = id.clone();
                        page.session
                            .update(cx, |session, cx| session.dismiss_sign_in(id, cx));
                    })),
                )
                .into_any_element(),
        )
    }

    fn render_pending_signin(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let progress = self
            .f
            .sign_in
            .as_ref()
            .filter(|progress| !rules::sign_in_ended(progress.state))?;
        let look = *theme(cx);
        let finishing = rules::sign_in_finishing(progress.state);
        let id = progress.signin_id.clone();
        Some(
            div()
                .id("signin-pending")
                .debug_selector(|| "signin-pending".into())
                .min_h(px(120.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .when(self.provider == AccountProvider::Antigravity, |tile| {
                    tile.flex_wrap().p_3()
                })
                .rounded(RADIUS_DESKTOP.md)
                .border_1()
                .border_dashed()
                .border_color(look.working.opacity(0.35))
                .bg(look.working.opacity(0.05))
                .child(minicode_ui::spinner::loader(
                    "signin-pending-loader",
                    px(12.),
                    look.working,
                ))
                .child(
                    div()
                        .text_step(PX_12.em(12.5 / 12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(look.working)
                        .child(if finishing {
                            "Finishing sign-in"
                        } else {
                            "Waiting for browser login"
                        }),
                )
                .when(
                    self.provider == AccountProvider::Antigravity
                        && progress.state == SignInState::Waiting
                        && self.dialog().is_none(),
                    |tile| {
                        tile.child(
                            Button::secondary("continue-google-signin", "Continue sign-in")
                                .on_click(cx.listener(|page, _, _, cx| {
                                    if let Some(progress) =
                                        page.f.sign_in.clone().filter(|progress| {
                                            progress.state == SignInState::Waiting
                                        })
                                    {
                                        page.open_sign_in_dialog(progress, cx);
                                    }
                                })),
                        )
                    },
                )
                .when(!finishing, |tile| {
                    tile.child(
                        Button::secondary("cancel-signin", "Cancel").on_click(cx.listener(
                            move |page, _, _, cx| {
                                let id = id.clone();
                                page.session
                                    .update(cx, |session, cx| session.cancel_sign_in(id, cx));
                            },
                        )),
                    )
                })
                .into_any_element(),
        )
    }

    pub(super) fn manage_card(
        &self,
        owner: gpui::WeakEntity<Self>,
        cx: &gpui::App,
    ) -> Option<AnyElement> {
        let state = rules::credentials_state(&self.f.snapshot.as_ref()?.manager);
        if state.managed {
            return None;
        }
        let look = *theme(cx);
        let connected = self.f.online;
        Some(
            div()
                .mt_2()
                .flex()
                .items_center()
                .gap_6()
                .rounded(RADIUS_DESKTOP.lg)
                .border_1()
                .border_color(look.stroke_control)
                .bg(look.fill_subtle)
                .px_4()
                .py(px(14.))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .text_step(minicode_ui::type_scale::PX_13)
                                .font_weight(FontWeight::MEDIUM)
                                .child("Manage credentials"),
                        )
                        .children(state.note.map(|note| {
                            div()
                                .mt(px(3.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_step(PX_12)
                                .text_color(if state.tone == rules::CredentialsTone::Warn {
                                    look.needs
                                } else {
                                    look.text_tertiary
                                })
                                .when(state.tone == rules::CredentialsTone::Busy, |line| {
                                    line.child(minicode_ui::spinner::loader(
                                        "manage-credentials-busy",
                                        px(12.),
                                        look.text_tertiary,
                                    ))
                                })
                                .child(note)
                        })),
                )
                .child(
                    Toggle::new(
                        "manage-credentials",
                        "Manage credentials",
                        self.shown_value(&Op::ManageCredentials, self.f.manage_credentials),
                        ToggleLook::minicode(&look),
                    )
                    .disabled(self.busy() || !connected)
                    .pending(self.running(&Op::ManageCredentials))
                    .on_change(crate::settings::with_switch_sound(move |enabled, _, cx| {
                        let _ = owner.update(cx, |page, cx| {
                            page.session
                                .update(cx, |session, cx| session.manage_credentials(enabled, cx))
                        });
                    })),
                )
                .into_any_element(),
        )
    }
}

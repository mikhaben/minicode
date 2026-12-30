use super::AccountsPage;
use gpui::{
    AnyElement, App, Context, IntoElement, Role, SharedString, Window, div, prelude::*, px,
};
use minicode_app_client::accounts::{Dialog, Op, PlaceDraft};
use minicode_app_client::rules::accounts::{self as rules, LoginView, PlaceAction, ProviderLogins};
use minicode_connection::minicode_protocol::accounts::*;
use minicode_ui::a11y::Named;
use minicode_ui::controls::{Segmented, SegmentedLook, Select, SelectLook};
use minicode_ui::focus::TracksButton;
use minicode_ui::input::{InputLook, RevealLook, TextInput};
use minicode_ui::menu::{ActionMenu, MenuItem};
use minicode_ui::popover::Anchor;
use minicode_ui::type_scale::{PX_12, TypeScaled};
use minicode_ui::{Button, theme};
mod menu;

impl AccountsPage {
    pub(super) fn place_dialog(
        &mut self,
        login: LoginView,
        action: PlaceAction,
        cx: &mut Context<Self>,
    ) {
        let draft = PlaceDraft::new(&self.f.view, &login, action, self.f.snapshot.as_ref());
        self.open_dialog(Dialog::Place(draft), cx);
    }

    fn edit_draft(&mut self, edit: impl FnOnce(&mut PlaceDraft), cx: &mut Context<Self>) {
        self.session.update(cx, |session, cx| {
            session.edit_dialog(
                |dialog| {
                    if let Dialog::Place(draft) = dialog {
                        edit(draft);
                    }
                },
                cx,
            )
        });
    }

    pub(super) fn render_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.dialog()?.clone();
        let look = *theme(cx);
        let kind = self.kind();
        let view = self.view();
        let noun = kind.secret_rule().0;
        let title = match &state {
            Dialog::SignIn(_) => format!("Sign in to {}", kind.title()),
            Dialog::Name { .. } => return None,
            Dialog::Reset {
                name,
                title,
                expires_at,
                ..
            } => self.reset_texts(name, title, *expires_at, cx).0,
            Dialog::Race { .. } => "A chat started since this page was read".into(),
            Dialog::Secret {
                account: Some(_), ..
            } => format!("Replace {noun}"),
            Dialog::Secret { account: None, .. } => format!("Add {} {noun}", kind.title()),
            Dialog::Reveal { .. } => "Token".into(),
            Dialog::Place(draft) => format!(
                "{} {}",
                match draft.action {
                    PlaceAction::Activate => "Activate",
                    PlaceAction::Move => "Move",
                    PlaceAction::Park => "Park",
                },
                draft
                    .login(&view)
                    .map(|login| login.display_name(kind.as_str()))
                    .unwrap_or_default()
            ),
            Dialog::Add(_) | Dialog::OwnUse { .. } | Dialog::Forget { .. } | Dialog::Blocked(_) => {
                return None;
            }
        };
        let working = match &state {
            Dialog::Place(draft) => self.running(&Op::Place(draft.account.clone())),
            Dialog::Secret { account, .. } => self.running(&Op::Token(account.clone())),
            Dialog::Reset { intent, .. } => self.running(&Op::Reset(intent.account.clone())),
            Dialog::Reveal { account, .. } => self.running(&Op::Reveal(account.clone())),
            _ => false,
        };
        let reopened_mid_check = matches!(state, Dialog::Secret { .. })
            && working
            && self.secret.read(cx).text().is_empty();
        let weak = cx.weak_entity();
        let mut dialog = super::components::account_dialog(
            "account-dialog",
            &title,
            self.f.flow.generation,
            &self.dialog_focus,
            matches!(state, Dialog::Place(_)),
            &look,
            move |_, cx| {
                let _ = weak.update(cx, |page, cx| {
                    if page.busy() {
                        return;
                    }
                    if let Some(Dialog::SignIn(progress)) = page.dialog()
                        && rules::sign_in_finishing(progress.state)
                    {
                        return;
                    }
                    page.close_dialog(cx);
                });
            },
        );
        match &state {
            Dialog::SignIn(progress) => {
                dialog = self.signin_body(dialog, progress, cx);
            }
            Dialog::Reset {
                name,
                title,
                expires_at,
                ..
            } => {
                dialog = dialog.child(self.reset_texts(name, title, *expires_at, cx).1);
            }
            Dialog::Race { .. } => {
                dialog = dialog.child("Continue and stop the affected running chats?");
            }
            Dialog::Secret { .. } if reopened_mid_check => {}
            Dialog::Secret { .. } | Dialog::Reveal { .. } => {
                let label = |text: &str| {
                    div()
                        .text_step(PX_12)
                        .text_color(look.text_secondary)
                        .child(text.to_owned())
                };
                if matches!(state, Dialog::Secret { account: None, .. }) {
                    dialog = dialog.child(label("Name")).child(
                        TextInput::new(
                            "account-token-name",
                            self.token_name.clone(),
                            InputLook::dialog(&look),
                        )
                        .disabled(self.busy() || working),
                    );
                    dialog = dialog.child(label(&(noun[..1].to_uppercase() + &noun[1..])));
                }
                dialog = dialog.child(
                    TextInput::new(
                        "account-secret",
                        self.secret.clone(),
                        InputLook::dialog(&look).font(minicode_ui::font::mono_family(cx)),
                    )
                    .secure(title.clone(), RevealLook::minicode(&look))
                    .disabled(self.busy() || working),
                )
            }
            Dialog::Place(draft) => {
                dialog = self.place_body(dialog, draft, &view, window, cx);
            }
            _ => {}
        }
        if matches!(state, Dialog::Secret { .. }) && !reopened_mid_check {
            let token = rules::normalize_token(self.secret.read(cx).text());
            if !token.is_empty() {
                dialog = dialog.children(
                    rules::secret_problem(kind, &token)
                        .map(|problem| div().text_color(look.failed).child(problem)),
                );
            }
            if self.provider == AccountProvider::Claude {
                dialog = dialog
                    .child("Run claude setup-token, then paste its complete setup token here.");
            }
        }
        if matches!(state, Dialog::Reveal { .. }) {
            dialog = dialog.next(
                Button::secondary(
                    "copy-account-token",
                    if self.copied { "Copied" } else { "Copy" },
                )
                .disabled(working || self.secret.read(cx).text().is_empty())
                .on_click(cx.listener(|page, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                        page.secret.read(cx).text().to_owned(),
                    ));
                    page.copied = true;
                    cx.notify();
                })),
            );
        }
        if !matches!(state, Dialog::Reveal { .. } | Dialog::SignIn(_)) {
            let confirm_label = match &state {
                Dialog::Place(draft) => {
                    let verb = match draft.action {
                        PlaceAction::Activate => "Activate",
                        PlaceAction::Park => "Park",
                        PlaceAction::Move => "Move",
                    };
                    match draft.preview(&view) {
                        Some(preview) if preview.sessions > 0 && !draft.keep => {
                            format!("{verb} and stop {}", preview.sessions)
                        }
                        _ => verb.into(),
                    }
                }
                Dialog::Race { .. } => "Continue and stop".into(),
                Dialog::Reset { .. } => "Use reset".into(),
                Dialog::Secret { account: None, .. } => {
                    if working { "Checking…" } else { "Add" }.into()
                }
                Dialog::Secret {
                    account: Some(_), ..
                } => if working { "Checking…" } else { "Replace" }.into(),
                _ => "Confirm".into(),
            };
            let invalid = match &state {
                Dialog::Secret { .. } => {
                    !reopened_mid_check && !rules::secret_ready(kind, self.secret.read(cx).text())
                }
                Dialog::Place(draft) => !draft
                    .rows(&view, self.f.snapshot.as_ref())
                    .iter()
                    .any(|row| row.place.id == draft.to),
                _ => false,
            };
            dialog = dialog.next(
                Button::primary("account-confirm", confirm_label)
                    .disabled(self.busy() || invalid)
                    .loading(working)
                    .on_click(cx.listener(|page, _, _, cx| page.confirm(cx))),
            );
        }
        if !matches!(state, Dialog::SignIn(_)) {
            dialog = dialog.back(
                Button::ghost(
                    "account-cancel",
                    if matches!(state, Dialog::Reveal { .. }) {
                        "Done"
                    } else {
                        "Cancel"
                    },
                )
                .disabled(self.busy())
                .on_click(cx.listener(|page, _, _, cx| page.close_dialog(cx))),
            );
        }
        Some(
            dialog
                .children(
                    self.error()
                        .map(|error| div().text_step(PX_12).text_color(look.failed).child(error)),
                )
                .into_any_element(),
        )
    }

    fn reset_texts(
        &self,
        name: &str,
        title: &str,
        expires_at: Option<i64>,
        cx: &App,
    ) -> (String, String) {
        let expires = expires_at.map(|at| {
            minicode_app_client::rules::time::format_day_time(
                at,
                jiff::Timestamp::now().as_millisecond(),
                super::details::clock(cx),
                &jiff::tz::TimeZone::system(),
                &*minicode_app_core::clock::system_dates(),
            )
        });
        rules::use_reset_confirmation(self.provider, name, title, expires.as_deref())
    }

    fn place_body(
        &self,
        mut dialog: minicode_ui::step_dialog::StepDialog,
        draft: &PlaceDraft,
        view: &ProviderLogins,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> minicode_ui::step_dialog::StepDialog {
        let look = *theme(cx);
        let rows = draft.rows(view, self.f.snapshot.as_ref());
        let values = rows
            .iter()
            .map(|row| row.place.id.clone())
            .collect::<Vec<_>>();
        let stops = values
            .iter()
            .map(|id| {
                minicode_ui::focus::tab_stop(
                    SharedString::from(format!("account-destination-{id}")),
                    window,
                    cx,
                )
            })
            .collect::<Vec<_>>();
        dialog = dialog.child(
            div()
                .id("account-destination-group")
                .named(Role::RadioGroup, "Destination")
                .overflow_hidden()
                .rounded(minicode_theme::RADIUS_DESKTOP.lg)
                .border_1()
                .border_color(look.stroke_control)
                .children(rows.iter().enumerate().map(|(index, row)| {
                    let value = row.place.id.clone();
                    let selected = value == draft.to;
                    let focus = stops[index].clone();
                    let click_focus = focus.clone();
                    let keys = stops.clone();
                    let ids = values.clone();
                    let weak = cx.weak_entity();
                    div()
                        .id(SharedString::from(format!("account-destination-{value}")))
                        .debug_selector({
                            let value = value.clone();
                            move || format!("account-destination-{value}")
                        })
                        .named(
                            Role::RadioButton,
                            rules::harness_title_text(row.place.harness.as_str()),
                        )
                        .aria_toggled(if selected {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                        .track_div_stop(&focus)
                        .relative()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_3()
                        .border_b_1()
                        .border_color(look.stroke_separator)
                        .cursor_pointer()
                        .hover(|style| style.bg(look.fill_subtle))
                        .focus_visible(|style| style.outline(px(2.), px(-2.), look.accent))
                        .children(minicode_ui::locator::locator(
                            cx,
                            minicode_ui::locator::Target::Press,
                            Some(format!("account-destination-{value}").into()),
                            rules::harness_title_text(row.place.harness.as_str()).into(),
                        ))
                        .child(
                            div()
                                .size(px(28.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(minicode_theme::RADIUS_DESKTOP.md)
                                .bg(look.fill_subtle)
                                .child(minicode_ui::harness::harness_mark(
                                    &row.place.harness,
                                    px(17.),
                                    look.text_secondary,
                                )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_step(minicode_ui::type_scale::PX_13)
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .child(rules::harness_title_text(
                                            row.place.harness.as_str(),
                                        )),
                                )
                                .child(
                                    div()
                                        .mt(px(2.))
                                        .text_step(PX_12)
                                        .text_color(look.text_tertiary)
                                        .child(row.detail.clone()),
                                ),
                        )
                        .children(selected.then(|| {
                            minicode_ui::Icon::new(minicode_ui::HugeIcon::Check, px(16.), look.text)
                        }))
                        .on_click(cx.listener(move |page, _, window, cx| {
                            let value = value.clone();
                            page.edit_draft(|draft| draft.choose(&value), cx);
                            click_focus.focus(window, cx);
                        }))
                        .on_key_down(move |event, window, cx| {
                            let next = match event.keystroke.key.as_str() {
                                "left" | "up" => (index + ids.len() - 1) % ids.len(),
                                "right" | "down" => (index + 1) % ids.len(),
                                "enter" | "space" => index,
                                _ => return,
                            };
                            let chosen = ids[next].clone();
                            let _ = weak.update(cx, |page, cx| {
                                page.edit_draft(|draft| draft.choose(&chosen), cx)
                            });
                            keys[next].focus(window, cx);
                            cx.stop_propagation();
                        })
                })),
        );
        if let Some(login) = draft.login(view)
            && draft.action == PlaceAction::Move
            && login.place_ids.len() > 1
        {
            let weak = cx.weak_entity();
            dialog = dialog.child(
                Select::new(
                    "account-source",
                    "From",
                    login
                        .place_ids
                        .iter()
                        .map(|id| (id.clone(), id.clone().into()))
                        .collect(),
                    draft.from.clone(),
                    SelectLook::minicode(&look),
                )
                .on_change(move |value, _, cx| {
                    let value = value.clone();
                    let _ = weak.update(cx, |page, cx| {
                        page.edit_draft(|draft| draft.from = value, cx)
                    });
                }),
            );
        }
        let Some(preview) = draft.preview(view) else {
            return dialog;
        };
        for line in preview.lines {
            dialog = dialog.child(line);
        }
        if preview.sessions > 0 && preview.can_keep_running {
            let weak = cx.weak_entity();
            dialog = dialog.child(
                Segmented::new(
                    "account-keep",
                    "Running chats",
                    vec![(false, "Stop them".into()), (true, "Keep running".into())],
                    draft.keep,
                    SegmentedLook::minicode(&look),
                )
                .on_change(move |value, _, cx| {
                    let keep = *value;
                    let _ = weak.update(cx, |page, cx| {
                        page.edit_draft(|draft| draft.keep = keep, cx)
                    });
                }),
            );
        }
        dialog
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;
    use gpui::{AppContext, TestAppContext, VisualTestContext};
    use minicode_connection::machines::{MachineId, Machines};
    use minicode_ui::modal::{LIFT, RISE};

    fn add_token() -> Dialog {
        Dialog::Secret {
            provider: AccountProvider::Claude,
            account: None,
        }
    }

    fn top(cx: &mut VisualTestContext) -> f32 {
        cx.debug_bounds("account-dialog")
            .expect("the account dialog card")
            .top()
            .as_f32()
    }

    #[gpui::test]
    fn the_account_dialog_lift_settles_across_repaints_and_restarts_when_reopened(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            cx.set_reduce_motion(false);
            let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
            cx.set_global(minicode_ui::FieldColors::minicode(&theme));
            cx.set_global(theme);
        });
        let runtime = minicode_connection::runtime().expect("synthetic account runtime");
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let (page, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            let mut page = AccountsPage::new(
                crate::machine::Machine {
                    machines,
                    id: MachineId::local(),
                },
                AccountProvider::Claude,
                cx,
            );
            page.dialog_only = true;
            page.open_dialog(add_token(), cx);
            page
        });
        cx.run_until_parked();
        for _ in 0..2 {
            let start = top(cx);
            assert_eq!(
                crate::objective_editor::tests::panel_alpha(cx, "account-dialog"),
                0.
            );
            cx.executor().advance_clock(LIFT);
            cx.update(|window, cx| {
                window.refresh();
                window.simulate_next_frame(cx);
            });
            cx.run_until_parked();
            let rest = top(cx);
            assert!(
                (crate::objective_editor::tests::panel_alpha(cx, "account-dialog") - 0.85).abs()
                    < 0.01
            );
            assert!(
                (start - rest - RISE).abs() < 0.5,
                "the account dialog rises once, start {start}, rest {rest}"
            );
            cx.update(|window, cx| {
                window.refresh();
                window.simulate_next_frame(cx);
            });
            cx.run_until_parked();
            assert!((top(cx) - rest).abs() < 0.5);
            page.update(cx, |page, cx| page.open_dialog(add_token(), cx));
            cx.run_until_parked();
        }
    }
}

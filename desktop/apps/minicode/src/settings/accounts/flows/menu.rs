use super::*;
use minicode_app_client::accounts::{RESET_PROGRESS, ResetProblem, ResetRequest, reset_intent};
use minicode_ui::HugeIcon;

impl AccountsPage {
    pub(in crate::settings::accounts) fn render_add_menu(
        &self,
        managed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.add_menu {
            return None;
        }
        let trigger_focus = minicode_ui::focus::tab_stop("signin", window, cx);
        let weak = cx.weak_entity();
        let mut menu = ActionMenu::new(
            "account-add-menu",
            Anchor::Slot(self.add_anchor.clone()),
            format!("Add a {} login", self.kind().title()),
            move |reason, window, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.add_menu = false;
                    if reason == minicode_ui::popover::Dismiss::Escape {
                        trigger_focus.focus(window, cx);
                    }
                    cx.notify();
                });
            },
        )
        .width(px(240.));
        if !managed {
            menu = menu.entry(minicode_ui::MenuEntry::LockNote(
                "Turn on Manage credentials to add logins".into(),
            ));
        }
        let weak = cx.weak_entity();
        menu = menu.entry(
            MenuItem::new("Browser login", move |_, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.add_menu = false;
                    let flow = page.browser_flow();
                    page.signin(flow, None, cx);
                });
            })
            .icon(HugeIcon::Globe)
            .disabled(!managed || !self.can_start_signin(cx)),
        );
        if matches!(
            self.provider,
            AccountProvider::Claude | AccountProvider::Antigravity
        ) && self.machine.id == minicode_connection::machines::MachineId::local()
        {
            let weak = cx.weak_entity();
            menu = menu.entry(
                MenuItem::new("Sign in with code", move |_, cx| {
                    let _ = weak.update(cx, |page, cx| {
                        page.add_menu = false;
                        page.signin(SignInFlow::Code, None, cx);
                    });
                })
                .icon(HugeIcon::Keyboard)
                .disabled(!managed || self.busy()),
            );
        }
        let weak = cx.weak_entity();
        menu = menu.entry(
            MenuItem::new(
                if self.provider == AccountProvider::Antigravity {
                    "API key"
                } else {
                    "Setup token"
                },
                move |_, cx| {
                    let _ = weak.update(cx, |page, cx| {
                        let provider = page.provider;
                        page.open_dialog(
                            Dialog::Secret {
                                provider,
                                account: None,
                            },
                            cx,
                        )
                    });
                },
            )
            .icon(HugeIcon::Key)
            .disabled(!managed || self.busy()),
        );
        Some(menu.into_any_element())
    }

    fn reveal(&mut self, id: String, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.secret.update(cx, |field, cx| {
            field.take(cx);
            field.set_label("");
            field.set_masked(true, cx);
        });
        let provider = self.provider;
        self.session
            .update(cx, |session, cx| session.reveal(provider, id, cx));
        self.seen_generation = self.session.read(cx).flow().generation;
    }

    fn open_reset(&mut self, login: &LoginView, credit: &str, cx: &mut Context<Self>) {
        let view = self.view();
        let slot = rules::usage_slot(&login.id, &login.place_ids, &view.places);
        let source = rules::login_usage_source(view.provider, &login.id, &slot);
        let identity = self
            .session
            .read(cx)
            .store()
            .usage
            .get(&rules::usage_source_key(&source))
            .and_then(|report| report.identity_key.clone());
        let place_id = match &slot {
            rules::UsageSlot::Place { place_id } => Some(place_id.as_str()),
            _ => None,
        };
        let Some(reset) = login.resets.iter().find(|reset| reset.id == credit) else {
            return;
        };
        let intent = reset_intent(ResetRequest {
            provider: self.provider,
            account: &login.id,
            place_id,
            credit,
            identity: identity.as_deref(),
            key: uuid::Uuid::new_v4().to_string(),
        });
        match intent {
            Ok(intent) => self.open_dialog(
                Dialog::Reset {
                    intent,
                    name: login.display_name(self.kind().as_str()),
                    title: reset.title.clone(),
                    expires_at: reset.expires_at,
                },
                cx,
            ),
            Err(problem) => self.set_error(
                Some(
                    match problem {
                        ResetProblem::NoIdentity => "Refresh usage before using this reset; its account identity is unavailable.",
                        ResetProblem::NoPlace => "This account isn't active in a folder. Refresh accounts before using a reset.",
                    }
                    .into(),
                ),
                cx,
            ),
        }
    }

    pub(in crate::settings::accounts) fn render_menu(
        &self,
        view: &ProviderLogins,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let id = self.menu.as_ref()?;
        let login = view.logins.iter().find(|login| &login.id == id)?.clone();
        let weak = cx.weak_entity();
        let mut menu = super::super::components::account_menu(
            "account-menu",
            &self.menu_anchor,
            move |_, _, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.menu = None;
                    cx.notify();
                });
            },
        );
        let managed = self.f.online
            && self
                .f
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| rules::credentials_state(&snapshot.manager).managed);
        let weak = cx.weak_entity();
        let account = login.clone();
        menu = menu.entry(
            MenuItem::new("Rename", move |window, cx| {
                let _ = weak.update(cx, |page, cx| {
                    let provider = page.provider;
                    page.open_dialog(
                        Dialog::Name {
                            provider,
                            account: account.id.clone(),
                        },
                        cx,
                    );
                    page.secret.update(cx, |field, cx| {
                        field.set_masked(false, cx);
                        field.set_text(account.label.clone().unwrap_or_default(), cx);
                        field.set_label("Login name");
                        field.select_range(0..field.text().len(), cx);
                    });
                    use gpui::Focusable;
                    let focus = page.secret.focus_handle(cx);
                    page.name_blur = Some(cx.on_blur(&focus, window, |page, _, cx| {
                        if matches!(page.dialog(), Some(Dialog::Name { .. })) {
                            page.confirm(cx);
                        }
                    }));
                    window.focus(&focus, cx);
                });
            })
            .icon(HugeIcon::Pencil)
            .disabled(self.busy() || self.running(&Op::Label(login.id.clone()))),
        );
        if rules::refresh_unresolved(login.status)
            && login.kind == rules::LoginKind::Oauth
            && self.kind() != rules::LoginProvider::Opencode
        {
            let weak = cx.weak_entity();
            let account = login.id.clone();
            menu = menu.entry(
                MenuItem::new("Sign in again", move |_, cx| {
                    let _ = weak.update(cx, |page, cx| {
                        page.menu = None;
                        let flow = page.browser_flow();
                        page.signin(flow, Some(account.clone()), cx);
                    });
                })
                .icon(HugeIcon::Globe)
                .disabled(!managed || self.busy()),
            );
        }
        let progress = |label: String| {
            MenuItem::new(label, |_, _| {})
                .leading(|cx| {
                    minicode_ui::spinner::loader(
                        "account-menu-progress",
                        px(16.),
                        theme(cx).text_tertiary,
                    )
                })
                .progress()
        };
        if self.running(&Op::Reset(login.id.clone())) {
            menu = menu.entry(progress(RESET_PROGRESS.to_owned()));
        } else if rules::can_use_reset(&login.place_ids, &login.resets, &view.places)
            && let Some(reset) = rules::next_reset(&login.resets)
        {
            let weak = cx.weak_entity();
            let account = login.clone();
            let credit = reset.id.clone();
            menu = menu.entry(
                MenuItem::new("Use reset", move |_, cx| {
                    let _ = weak.update(cx, |page, cx| page.open_reset(&account, &credit, cx));
                })
                .icon(HugeIcon::RotateCw)
                .disabled(self.busy()),
            );
        }
        let change = self.place_change(&login.id);
        let changing = self.changing_places();
        if let Some(change) = change
            .as_ref()
            .filter(|change| change.action != PlaceAction::Park)
        {
            menu = menu.entry(progress(change.progress.clone()));
        } else if let Some(action) =
            rules::account_place_action(view, &login, self.f.snapshot.as_ref())
        {
            let weak = cx.weak_entity();
            let login = login.clone();
            menu = menu.entry(
                MenuItem::new(
                    if action == PlaceAction::Move {
                        "Move"
                    } else {
                        "Activate"
                    },
                    move |_, cx| {
                        let _ = weak
                            .update(cx, |page, cx| page.place_dialog(login.clone(), action, cx));
                    },
                )
                .icon(minicode_ui::icon::LucideIcon::ArrowLeftRight)
                .disabled(!managed || self.busy() || changing),
            );
        }
        for row in
            rules::account_picker_rows(view, &login, PlaceAction::Park, self.f.snapshot.as_ref())
        {
            if let Some(change) = change.as_ref().filter(|change| {
                change.action == PlaceAction::Park && change.place_id == row.place.id
            }) {
                menu = menu.entry(progress(change.progress.clone()));
                continue;
            }
            let weak = cx.weak_entity();
            let login = login.clone();
            let label = if login.kind == rules::LoginKind::Token || login.place_ids.len() > 1 {
                format!(
                    "Park from {}",
                    rules::harness_title_text(row.place.harness.as_str())
                )
            } else {
                "Park".to_owned()
            };
            let place_id = row.place.id;
            menu = menu.entry(
                MenuItem::new(label, move |_, cx| {
                    let _ = weak.update(cx, |page, cx| {
                        let preview = rules::account_change_preview(
                            &page.view(),
                            &login,
                            &place_id,
                            PlaceAction::Park,
                            false,
                        );
                        page.menu = None;
                        let draft = PlaceDraft::park(page.provider, &login, &place_id);
                        if preview.sessions == 0 {
                            page.session
                                .update(cx, |session, cx| session.change_place(&draft, cx));
                        } else {
                            page.open_dialog(Dialog::Place(draft), cx);
                        }
                    });
                })
                .icon(HugeIcon::Archive)
                .disabled(!managed || self.busy() || changing),
            );
        }
        if matches!(
            login.kind,
            rules::LoginKind::Token | rules::LoginKind::ApiKey
        ) {
            let weak = cx.weak_entity();
            let id = id.clone();
            menu = menu.entry(
                MenuItem::new("View token", move |_, cx| {
                    let _ = weak.update(cx, |page, cx| page.reveal(id.clone(), cx));
                })
                .icon(HugeIcon::Eye)
                .disabled(self.busy()),
            );
            let weak = cx.weak_entity();
            let id = login.id.clone();
            menu = menu.entry(
                MenuItem::new("Replace token", move |_, cx| {
                    let _ = weak.update(cx, |page, cx| {
                        let provider = page.provider;
                        page.open_dialog(
                            Dialog::Secret {
                                provider,
                                account: Some(id.clone()),
                            },
                            cx,
                        )
                    });
                })
                .icon(HugeIcon::Key)
                .disabled(self.busy() || !managed),
            );
        }
        {
            let weak = cx.weak_entity();
            let id = login.id.clone();
            let mut forget = MenuItem::new("Forget", move |_, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.menu = None;
                    let provider = page.provider;
                    page.session
                        .update(cx, |session, cx| session.forget(provider, id.clone(), cx))
                });
            })
            .icon(HugeIcon::Trash2)
            .danger(true)
            .disabled(
                self.busy()
                    || !managed
                    || !login.place_ids.is_empty()
                    || self.running(&Op::Forget(login.id.clone())),
            );
            if !login.place_ids.is_empty() {
                forget = forget.hint("Park it first");
            }
            menu = menu.entry(forget);
        }
        Some(menu.into_any_element())
    }
}

use super::*;
use crate::settings::dialog::{self, Act, Card};
use minicode_theme::MiniTokens;
use minicode_ui::{HugeIcon, LucideIcon};

type Click = gpui::Stateful<gpui::Div>;

impl Accounts {
    pub(super) fn dialog_view(
        &mut self,
        look: &MiniTokens,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let card = match self.dialog().cloned()? {
            Dialog::Race { message, .. } => {
                dialog::card(CARD, "A chat started since this page was read", look)
                    .child(dialog::body(message, look))
                    .children(self.error_line(look))
                    .child(
                        dialog::stacked()
                            .child(
                                dialog::act(
                                    "confirm-account-race",
                                    "Continue and stop running chats",
                                    Act::Danger,
                                    look,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                            )
                            .child(self.cancel(look, cx)),
                    )
            }
            Dialog::OwnUse {
                provider,
                account,
                place,
            } => self.own_use_card(provider, account, place, look, cx),
            Dialog::Reset {
                intent,
                name,
                title,
                expires_at,
            } => dialog::card(
                CARD,
                match intent.provider {
                    AccountProvider::Antigravity => {
                        rules::use_reset_confirmation(intent.provider, &name, &title, None).0
                    }
                    AccountProvider::Codex => "Use a full reset?".to_owned(),
                    _ => "Use a reset?".to_owned(),
                },
                look,
            )
            .child(dialog::body(
                rules::use_reset_confirmation(intent.provider, &name, &title, None).1,
                look,
            ))
            .children(expires_at.map(|expires| {
                dialog::line(
                    format!(
                        "Expires {}",
                        rules::day_time_text(
                            expires,
                            jiff::Timestamp::now().as_millisecond(),
                            minicode_app_client::rules::time::ClockFormat::TwentyFourHour,
                            &jiff::tz::TimeZone::system(),
                            &*minicode_ui::dates::system_dates()
                        )
                    ),
                    look,
                )
            }))
            .children(self.error_line(look))
            .child(
                dialog::acts().child(self.cancel(look, cx)).child(
                    dialog::act("confirm-account-reset", "Use reset", Act::Danger, look)
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                ),
            ),
            Dialog::Blocked(issue) => self.message(issue, look, cx),
            Dialog::Forget { name, .. } => dialog::confirm(
                dialog::Ids {
                    card: CARD,
                    cancel: CANCEL,
                    yes: "confirm-forget",
                },
                &dialog::Confirm {
                    title: format!("Forget {name}?"),
                    body: "This machine deletes this login. Sign in again to bring it back.".into(),
                    yes: "Forget".into(),
                    danger: true,
                    error: self.error().cloned(),
                },
                look,
                cx.listener(|this, _, _, cx| {
                    this.dismiss_dialog(cx);
                }),
                cx.listener(|this, _, _, cx| this.submit(cx)),
            ),
            Dialog::Name { .. } => dialog::card(CARD, "Rename login", look)
                .child(dialog::field("login-name-field", self.draft.clone(), look))
                .children(self.error_line(look))
                .child(
                    dialog::acts().child(self.cancel(look, cx)).child(
                        dialog::disabled(
                            dialog::act("save-login-name", "Save", Act::Yes, look),
                            self.busy(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
                ),
            Dialog::Secret { provider, account } => {
                let noun = secret_noun(provider);
                let ready = !self.busy()
                    && login_provider(provider).is_some_and(|provider| {
                        rules::secret_ready(provider, self.secret.read(cx).text())
                    });
                dialog::card(CARD, noun.clone(), look)
                    .child(dialog::secret(
                        "account-secret",
                        self.secret.clone(),
                        noun,
                        look,
                    ))
                    .children(self.error_line(look))
                    .child(
                        dialog::acts().child(self.cancel(look, cx)).child(
                            dialog::disabled(
                                dialog::act(
                                    "submit-account-secret",
                                    if account.is_some() {
                                        "Replace"
                                    } else {
                                        "Add account"
                                    },
                                    Act::Yes,
                                    look,
                                ),
                                !ready,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                        ),
                    )
            }
            Dialog::Reveal { value, .. } => self.token_card(value, look, cx),
            Dialog::SignIn(progress) => self.sign_in_card(progress, look, cx),
            Dialog::Add(provider) => self.add_card(provider, look, cx),
            Dialog::Place(draft) => self.place_card(draft, look, cx),
        };
        let page = cx.entity();
        Some(dialog::layer(card, look, window, cx, move |_, cx| {
            page.update(cx, |page, cx| {
                page.dismiss_dialog(cx);
            })
        }))
    }

    fn error_line(&self, look: &MiniTokens) -> Option<gpui::Div> {
        self.error()
            .cloned()
            .map(|error| dialog::error(error, look))
    }

    fn cancel(&self, look: &MiniTokens, cx: &mut Context<Self>) -> Click {
        dialog::act(CANCEL, "Cancel", Act::Cancel, look).on_click(cx.listener(|this, _, _, cx| {
            this.dismiss_dialog(cx);
        }))
    }

    fn message(&self, text: String, look: &MiniTokens, cx: &mut Context<Self>) -> Card {
        dialog::card(CARD, text, look)
            .children(self.error_line(look))
            .child(
                dialog::acts().child(dialog::act(CANCEL, "OK", Act::Yes, look).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.dismiss_dialog(cx);
                    }),
                )),
            )
    }

    fn own_use_card(
        &self,
        provider: AccountProvider,
        account: String,
        place: String,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Card {
        let prompt = self.view(provider).and_then(|view| {
            let login = view.logins.iter().find(|login| login.id == account)?;
            mini_rules::account_use_confirmation(&view, login, &place)
        });
        let Some(prompt) = prompt else {
            return self.message(
                "The login destination is no longer available".into(),
                look,
                cx,
            );
        };
        let choice =
            |keep_running: bool, label: &'static str, kind: Act, cx: &mut Context<Self>| {
                let draft = PlaceDraft {
                    provider,
                    account: account.clone(),
                    action: rules::PlaceAction::Activate,
                    from: String::new(),
                    to: place.clone(),
                    keep: keep_running,
                    force: !keep_running,
                };
                dialog::act(format!("use-own-{keep_running}"), label, kind, look).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.with_session(
                            |session, cx| {
                                session.dismiss(cx);
                                session.change_place(&draft, cx);
                            },
                            cx,
                        );
                    }),
                )
            };
        dialog::card(CARD, prompt.title, look)
            .child(dialog::body(prompt.body, look))
            .children(self.error_line(look))
            .child(
                dialog::stacked()
                    .child(choice(true, "Keep running", Act::Yes, cx))
                    .child(choice(false, "Stop sessions", Act::Danger, cx))
                    .child(self.cancel(look, cx)),
            )
    }

    fn token_card(&self, value: Option<String>, look: &MiniTokens, cx: &mut Context<Self>) -> Card {
        let (shown, acknowledged) = (self.shown, self.copied);
        let toggle = dialog::field_icon(
            "toggle-token",
            if shown {
                HugeIcon::EyeOff
            } else {
                HugeIcon::Eye
            },
            if shown { "Hide" } else { "Show" },
            look,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.shown = !this.shown;
            cx.notify();
        }));
        let copy = value.clone().map(|token| {
            dialog::field_icon(
                "copy-account-token",
                if acknowledged {
                    LucideIcon::Check
                } else {
                    LucideIcon::Copy
                },
                if acknowledged { "Copied" } else { "Copy" },
                look,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(token.clone()));
                this.copied = true;
                cx.notify();
            }))
        });
        dialog::card(CARD, "Token", look)
            .child(dialog::value(
                "account-token",
                if shown {
                    value.unwrap_or_else(|| "Reading…".into())
                } else {
                    "••••••••••••".into()
                },
                std::iter::once(toggle).chain(copy),
                look,
            ))
            .children(self.error_line(look))
            .child(
                dialog::acts().child(dialog::act(CANCEL, "Done", Act::Yes, look).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.dismiss_dialog(cx);
                    }),
                )),
            )
    }

    fn sign_in_card(
        &self,
        progress: SignInProgress,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Card {
        let code = matches!(progress.flow, SignInFlow::Code | SignInFlow::Loopback);
        let ended = rules::sign_in_ended(progress.state);
        let finishing = rules::sign_in_finishing(progress.state);
        let mut main = Vec::new();
        if code {
            let ready = !self.busy()
                && !ended
                && !finishing
                && !self.draft.read(cx).text().trim().is_empty();
            main.push(
                dialog::disabled(
                    dialog::act("submit-signin-code", "Continue", Act::Yes, look),
                    !ready,
                )
                .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
            );
        }
        if let Some(url) = progress.url.clone() {
            let restart = ended;
            let provider = progress.provider;
            let flow = progress.flow;
            main.push(
                dialog::act(
                    "open-signin-page",
                    if restart { "Try again" } else { "Open page" },
                    if code { Act::Plain } else { Act::Yes },
                    look,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if restart {
                        let account = this.f.flow.signing_account.clone();
                        this.open_add(provider, account.clone(), cx);
                        this.with_session(|session, _| session.set_open_page(true), cx);
                        this.sign_in(provider, Some(flow), account, cx);
                    } else {
                        cx.emit(AccountEvent::OpenUrl(url.clone()));
                    }
                })),
            );
            if progress.flow == SignInFlow::Loopback && !ended && !finishing {
                let url = progress.url.clone().unwrap_or_default();
                main.push(
                    dialog::act("copy-signin-link", "Copy sign-in link", Act::Plain, look)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()))
                        }),
                );
            }
        }
        let provider = progress.provider;
        let signin_id = progress.signin_id.clone();
        main.push(
            dialog::disabled(
                dialog::act("back-signin-method", "Back", Act::Plain, look),
                finishing || self.busy(),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !ended {
                    let signin_id = signin_id.clone();
                    this.with_session(|session, cx| session.cancel_sign_in(signin_id, cx), cx);
                }
                let account = this.f.flow.signing_account.clone();
                this.open_add(provider, account, cx);
            })),
        );
        let heading = if provider == AccountProvider::Antigravity {
            "Sign in to Antigravity"
        } else {
            "Add account"
        };
        dialog::card(CARD, heading, look)
            .child(dialog::body(sign_in_words(&progress), look))
            .when(progress.flow == SignInFlow::Loopback, |card| {
                card.child(dialog::line(
                    "If the browser cannot return, paste its callback URL.",
                    look,
                ))
            })
            .children(
                progress
                    .user_code
                    .clone()
                    .map(|code| dialog::line(code, look).text_color(look.ink)),
            )
            .when(code, |card| {
                card.child(dialog::field("signin-code-field", self.draft.clone(), look))
            })
            .children(
                progress
                    .error
                    .clone()
                    .map(|error| dialog::error(error, look)),
            )
            .children(self.error_line(look))
            .child(dialog::stacked().children(main).child(dialog::disabled(
                self.cancel(look, cx),
                finishing || self.busy(),
            )))
    }

    fn add_card(
        &self,
        provider: AccountProvider,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Card {
        let fresh = self.add_account.is_none();
        let mut main = Vec::new();
        if provider != AccountProvider::Opencode {
            main.push(
                dialog::disabled(
                    dialog::act("start-signin", "Sign in", Act::Yes, look),
                    self.busy(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.busy() {
                        let account = this.add_account.clone();
                        this.sign_in(provider, None, account, cx);
                    }
                })),
            );
        }
        if matches!(
            provider,
            AccountProvider::Claude | AccountProvider::Codex | AccountProvider::Antigravity
        ) && self.local
        {
            let (id, label, flow) = if provider == AccountProvider::Codex {
                (
                    "signin-device-code",
                    "Use a device code",
                    SignInFlow::Device,
                )
            } else {
                (
                    "signin-manual-code",
                    "Sign in with a code",
                    SignInFlow::Code,
                )
            };
            main.push(
                dialog::disabled(dialog::act(id, label, Act::Plain, look), self.busy()).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if !this.busy() {
                            let account = this.add_account.clone();
                            this.sign_in(provider, Some(flow), account, cx);
                        }
                    }),
                ),
            );
        }
        if fresh && provider != AccountProvider::Codex {
            main.push(
                dialog::act(
                    "add-account-token",
                    if matches!(
                        provider,
                        AccountProvider::Opencode | AccountProvider::Antigravity
                    ) {
                        "Paste API key"
                    } else {
                        "Paste setup token"
                    },
                    if main.is_empty() {
                        Act::Yes
                    } else {
                        Act::Plain
                    },
                    look,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open(
                        Dialog::Secret {
                            provider,
                            account: None,
                        },
                        cx,
                    );
                })),
            );
        }
        let heading = if fresh {
            "Add account"
        } else {
            "Sign in again"
        };
        let page = cx.entity();
        let providers = POOL_PROVIDERS;
        dialog::card(CARD, heading, look)
            .when(fresh, |card| {
                card.child(dialog::options(
                    "add-provider",
                    heading,
                    providers
                        .iter()
                        .map(|choice| dialog::Pick {
                            id: format!("add-provider-{choice:?}").into(),
                            label: provider_name(*choice).into(),
                            note: None,
                            selected: *choice == provider,
                        })
                        .collect(),
                    look,
                    std::rc::Rc::new(move |index, _, cx| {
                        page.update(cx, |this, cx| this.open_add(providers[index], None, cx))
                    }),
                ))
            })
            .children(self.error_line(look))
            .child(dialog::answers(self.cancel(look, cx), main))
    }

    fn place_card(&self, draft: PlaceDraft, look: &MiniTokens, cx: &mut Context<Self>) -> Card {
        let heading = if draft.action == rules::PlaceAction::Park {
            "Park"
        } else {
            "Activate"
        };
        let mut card = dialog::card(CARD, heading, look);
        if let Some(view) = self.view(draft.provider) {
            let rows = draft.rows(&view, self.snapshot(draft.provider));
            let picks = rows
                .iter()
                .map(|row| dialog::Pick {
                    id: format!("account-place-{}", row.place.id).into(),
                    label: rules::harness_title_text(row.place.harness.as_str()).into(),
                    note: None,
                    selected: draft.to == row.place.id,
                })
                .collect();
            let destinations: Vec<String> = rows.iter().map(|row| row.place.id.clone()).collect();
            let page = cx.entity();
            card = card.child(dialog::options(
                "account-place",
                heading,
                picks,
                look,
                std::rc::Rc::new(move |index, _, cx| {
                    let to = destinations[index].clone();
                    page.update(cx, |this, cx| {
                        this.edit_draft(|draft| draft.choose(&to), cx)
                    })
                }),
            ));
            if let Some(preview) = draft.preview(&view).filter(|_| !draft.to.is_empty()) {
                let choosable = preview.sessions > 0 && preview.can_keep_running;
                card = card
                    .children(
                        preview
                            .lines
                            .into_iter()
                            .map(|line| dialog::line(line, look).text_color(look.ink3)),
                    )
                    .when(choosable, |card| {
                        card.child(self.running_chats(draft.keep, look, cx))
                    });
            }
        }
        card.children(self.error_line(look)).child(
            dialog::acts().child(self.cancel(look, cx)).child(
                dialog::disabled(
                    dialog::act("confirm-place", "Continue", Act::Yes, look),
                    draft.to.is_empty(),
                )
                .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
            ),
        )
    }

    fn edit_draft(&mut self, edit: impl FnOnce(&mut PlaceDraft), cx: &mut Context<Self>) {
        self.with_session(
            |session, cx| {
                session.edit_dialog(
                    |dialog| {
                        if let Dialog::Place(draft) = dialog {
                            edit(draft);
                        }
                    },
                    cx,
                )
            },
            cx,
        );
    }

    fn running_chats(
        &self,
        keep_running: bool,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let page = cx.entity();
        dialog::options(
            "running-chats",
            "Running chats",
            [
                ("stop-running", "Stop running chats", false),
                ("keep-running", "Keep running", true),
            ]
            .into_iter()
            .map(|(id, label, keep)| dialog::Pick {
                id: id.into(),
                label: label.into(),
                note: None,
                selected: keep == keep_running,
            })
            .collect(),
            look,
            std::rc::Rc::new(move |index, _, cx| {
                page.update(cx, |this, cx| {
                    this.edit_draft(|draft| draft.keep = index == 1, cx)
                })
            }),
        )
    }
}

fn secret_noun(provider: AccountProvider) -> String {
    let noun = login_provider(provider).map_or("token", |kind| kind.secret_rule().0);
    let mut letters = noun.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

const CARD: &str = "account-dialog";
const CANCEL: &str = "cancel-account-dialog";

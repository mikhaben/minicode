use super::*;
use minicode_ui::a11y::Named;
use minicode_ui::controls::{Select, SelectLook};
use minicode_ui::type_scale::{PX_12, PX_13, PX_14, TypeScaled};
use minicode_ui::{Icon, LucideIcon};

const MENU_GAP: f32 = 8.;
const MENU_MIN_WIDTH: f32 = 200.;

impl Render for Accounts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = minicode_ui::minibot_tokens(cx).clone();
        let mut top = div()
            .flex()
            .items_center()
            .gap_2()
            .mr(gpui::px(50.))
            .mt(gpui::px(-2.))
            .mb(gpui::px(-12.))
            .child(crate::settings::ui::page_heading("Accounts", &look))
            .child(div().flex_1())
            .child(
                (0..self.machines.len())
                    .fold(
                        Select::new(
                            "account-machine",
                            "Machine",
                            self.machines
                                .iter()
                                .map(|(id, name)| (id.0.clone(), name.clone().into()))
                                .collect(),
                            self.machine.0.clone(),
                            SelectLook::minibot(&look),
                        ),
                        |select, index| {
                            select.icon(
                                index,
                                Icon::new(LucideIcon::Laptop, gpui::px(15.), look.ink2),
                            )
                        },
                    )
                    .disabled(self.machines.len() < 2)
                    .on_change(cx.listener(|_, id: &String, _, cx| {
                        cx.emit(AccountEvent::Machine(MachineId(id.clone())))
                    })),
            );
        let managed = self.f.providers.first().is_none_or(|(_, snapshot)| {
            snapshot.manager.status
                == minicode_connection::minicode_protocol::accounts::ManagerState::Managing
        });
        top = top
            .child(
                details::gated(
                    action("add-account", "", &look)
                        .named(gpui::Role::Button, "Add account")
                        .h(gpui::px(36.))
                        .rounded_full()
                        .text_step(PX_13)
                        .bg(look.ink)
                        .text_color(look.bg)
                        .child(Icon::new(LucideIcon::Plus, gpui::px(15.), look.bg))
                        .child("Add account"),
                    !self.f.online || !managed,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.f.online {
                        this.open_add(AccountProvider::Claude, None, cx);
                    }
                })),
            )
            .child(
                details::gated(
                    action("refresh-accounts", "", &look)
                        .named(gpui::Role::Button, "Refresh logins and usage")
                        .size(gpui::px(36.))
                        .p_0()
                        .rounded_full()
                        .justify_center()
                        .child(Icon::new(LucideIcon::RefreshCw, gpui::px(18.), look.ink3)),
                    !self.f.online || self.f.flow.refreshing,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.with_session(|session, cx| session.refresh(cx), cx)
                })),
            );
        let mut page = div().flex().flex_col().gap_8().child(top);
        if let Some(note) = self
            .f
            .providers
            .iter()
            .find_map(|(_, snapshot)| rules::credentials_state(&snapshot.manager).note)
        {
            page = page.child(div().text_color(look.ink3).child(note));
        }
        let reading = self.f.providers.is_empty() && self.f.read_errors.is_empty();
        let shared_error = self
            .f
            .read_errors
            .values()
            .next()
            .filter(|first| {
                self.f.read_errors.len() == POOL_PROVIDERS.len()
                    && self.f.read_errors.values().all(|error| error == *first)
            })
            .cloned();
        if reading {
            page = page.child(crate::settings::ui::reading(
                "accounts-reading",
                format!("Reading accounts on {}", self.machine_name),
                &look,
            ));
        }
        if let Some(error) = &shared_error {
            page = page.child(
                div()
                    .text_color(look.attn)
                    .child(details::failure_copy(error, &self.machine_name)),
            );
        }
        for provider in POOL_PROVIDERS {
            if reading || shared_error.is_some() {
                break;
            }
            let mut group = div()
                .flex()
                .flex_col()
                .gap_3()
                .child(details::provider_header(provider, self, &look, cx));
            if let Some(error) = self.f.read_errors.get(&provider) {
                group = group.child(
                    div()
                        .text_color(look.attn)
                        .child(details::failure_copy(error, &self.machine_name)),
                );
            } else if let Some(snapshot) = self.snapshot(provider) {
                let view = self
                    .view(provider)
                    .expect("a supported provider has a view");
                if let Some(progress) = self
                    .f
                    .sign_ins
                    .get(&provider)
                    .filter(|progress| !rules::sign_in_ended(progress.state))
                {
                    let progress = progress.clone();
                    group = group.child(
                        div()
                            .flex()
                            .gap_2()
                            .child("Finish in the browser window that opened")
                            .children(progress.user_code.clone())
                            .children(progress.url.clone().map(|url| {
                                action(format!("signin-open-{provider:?}"), "Open page", &look)
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(AccountEvent::OpenUrl(url.clone()))
                                    }))
                            }))
                            .when(pending_cancel_offered(&progress), |tile| {
                                tile.child(
                                    action(format!("signin-cancel-{provider:?}"), "Cancel", &look)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let signin_id = progress.signin_id.clone();
                                            this.with_session(
                                                |session, cx| session.cancel_sign_in(signin_id, cx),
                                                cx,
                                            )
                                        })),
                                )
                            }),
                    );
                }
                if let Some(rotation_row) = rules::rotation_row(Some(snapshot)) {
                    let rotation = snapshot.rotation.as_ref();
                    let entity = cx.entity();
                    let top = details::panel(&look)
                        .p_0()
                        .gap_3()
                        .min_h(gpui::px(0.))
                        .child(
                            div()
                                .size(gpui::px(30.))
                                .flex_none()
                                .rounded(look.r_xs)
                                .bg(look.sunk)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Icon::new(LucideIcon::RefreshCw, gpui::px(15.), look.ink2)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .flex_col()
                                .child(
                                    div()
                                        .text_step(PX_14)
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child("Auto-rotate"),
                                )
                                .child(details::rotation(snapshot, &view, self.f.now, &look))
                                .children(
                                    rules::rotation_control_issue(
                                        None,
                                        Some(snapshot),
                                        rules::UNMANAGED_ROTATION_NOTE,
                                    )
                                    .map(|issue| div().text_color(look.ink3).child(issue)),
                                )
                                .children(
                                    rotation
                                        .and_then(|rotation| rotation.error.clone())
                                        .filter(|_| {
                                            !matches!(
                                                rules::rotation_line(rotation),
                                                rules::RotationLine::Blocked { .. }
                                                    | rules::RotationLine::Waiting { .. }
                                            )
                                        })
                                        .map(|error| div().text_color(look.attn).child(error)),
                                ),
                        )
                        .child(
                            Toggle::new(
                                format!("rotation-{provider:?}"),
                                format!("Auto-rotate {}", provider_name(provider)),
                                rotation_row.enabled,
                                ToggleLook::minibot(&look),
                            )
                            .disabled(
                                !self.f.online
                                    || rules::rotation_control_issue(
                                        None,
                                        Some(snapshot),
                                        rules::UNMANAGED_ROTATION_NOTE,
                                    )
                                    .is_some(),
                            )
                            .on_change(move |enabled, _, cx| {
                                entity.update(cx, |this, cx| {
                                    this.with_session(
                                        |session, cx| {
                                            session.set_rotation(
                                                AccountRotationSetParams::Provider {
                                                    provider,
                                                    enabled,
                                                },
                                                cx,
                                            )
                                        },
                                        cx,
                                    )
                                });
                            }),
                        );
                    let mut controls = div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .px_4()
                        .py_3()
                        .rounded(look.r_lg)
                        .bg(look.surface)
                        .shadow(vec![crate::states::ring(look.line, 1., false)])
                        .child(top);
                    if rotation_row.enabled {
                        let mut chips = div().flex().flex_wrap().gap_2();
                        for item in &rotation_row.logins {
                            let account = snapshot
                                .accounts
                                .iter()
                                .find(|account| account.id == item.account_id)
                                .expect("rotation rows name existing accounts");
                            let account_id = account.id.clone();
                            let included = item.included;
                            chips = chips.child(
                                details::gated(action(
                                    format!("rotation-include-{}", account.id),
                                    format!(
                                        "{}{}",
                                        if included { "✓ " } else { "" },
                                        self.name(account)
                                    ),
                                    &look,
                                ).h(gpui::px(30.)).py_0().text_step(PX_12).rounded_full().bg(look.sunk), !self.f.online || snapshot.manager.status != minicode_connection::minicode_protocol::accounts::ManagerState::Managing)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let params = AccountRotationSetParams::Account {
                                            provider,
                                            account_id: account_id.clone(),
                                            included: !included,
                                        };
                                        this.with_session(
                                            |session, cx| session.set_rotation(params, cx),
                                            cx,
                                        )
                                    },
                                )),
                            );
                        }
                        controls = controls.child(chips);
                    }
                    group = group.child(controls);
                }
                let mut cards = div()
                    .grid()
                    .grid_cols(if window.viewport_size().width >= gpui::px(1100.) {
                        2
                    } else {
                        1
                    })
                    .gap_3()
                    .items_start();
                for login in &rules::order_logins(&view.logins) {
                    let account = snapshot
                        .accounts
                        .iter()
                        .find(|account| account.id == login.id)
                        .expect("the provider snapshot contains each login");
                    let disabled = !self.f.online || snapshot.manager.status != minicode_connection::minicode_protocol::accounts::ManagerState::Managing || self.pending(provider, &account.id);
                    let more = mini_rules::account_menu_actions(
                        &view,
                        login,
                        self.failure(provider, &account.id).is_some(),
                        Some(snapshot),
                    );
                    let rename = account.clone();
                    let forget = account.clone();
                    let park = rules::account_picker_rows(
                        &view,
                        login,
                        rules::PlaceAction::Park,
                        Some(snapshot),
                    )
                    .first()
                    .map(|row| row.place.id.clone());
                    let anchor = window
                        .use_keyed_state(
                            format!("account-menu-anchor-{}", account.id),
                            cx,
                            |_, _| AnchorSlot::default(),
                        )
                        .read(cx)
                        .clone();
                    let menu_id = account.id.clone();
                    let mut card = details::panel(&look)
                        .relative()
                        .min_h(gpui::px(0.))
                        .p_3()
                        .gap_2()
                        .shadow(vec![crate::states::ring(look.line, 1., false)])
                        .when(self.pending(provider, &account.id), |card| {
                            card.opacity(0.5)
                        })
                        .flex_col()
                        .items_start()
                        .child(
                            div()
                                .flex()
                                .w_full()
                                .items_center()
                                .gap_2()
                                .child(details::avatar(login, view.provider.as_str(), &look))
                                .child(details::identity(
                                    login,
                                    view.provider.as_str(),
                                    self.f.now,
                                    &look,
                                ))
                                .child(
                                    action(format!("more-{}", account.id), "", &look)
                                        .named(
                                            gpui::Role::Button,
                                            format!("More for {}", self.name(account)),
                                        )
                                        .size(gpui::px(36.))
                                        .p_0()
                                        .rounded_full()
                                        .justify_center()
                                        .child(Icon::new(
                                            LucideIcon::Ellipsis,
                                            gpui::px(18.),
                                            look.ink3,
                                        ))
                                        .child(anchor.probe())
                                        .children(minicode_ui::locator::locator(
                                            cx,
                                            minicode_ui::locator::Target::Press,
                                            Some(format!("more-{}", account.id).into()),
                                            format!("More for {}", self.name(account)).into(),
                                        ))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.menu = if this.menu.as_ref() == Some(&menu_id) {
                                                None
                                            } else {
                                                Some(menu_id.clone())
                                            };
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(details::places(login, &view, snapshot, &look))
                        .child(details::status(
                            login,
                            view.provider.as_str(),
                            self.f.now,
                            &look,
                        ));
                    let mut actions = div().flex().flex_col();
                    if let Some(primary) = more.primary.clone() {
                        let account_id = account.id.clone();
                        let icon = match primary {
                            AccountPrimaryAction::Retry => LucideIcon::RefreshCw,
                            AccountPrimaryAction::SignIn => LucideIcon::LogIn,
                            _ => LucideIcon::ArrowLeftRight,
                        };
                        actions = actions.child(
                            details::menu_item(
                                format!("use-{}", account.id),
                                primary.label(),
                                icon,
                                None,
                                false,
                                !disabled,
                                &look,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.primary(provider, &account_id, primary.clone(), cx)
                                },
                            )),
                        );
                    }
                    let mut leading = div()
                        .flex()
                        .flex_col()
                        .child(actions.id(format!("account-menu-primary-{}", account.id)));
                    let mut actions = div().flex().flex_col();
                    if let Some(failure) = self.failure(provider, &account.id) {
                        card =
                            card.child(div().text_color(look.attn).child(failure.message.clone()));
                        let id = account.id.clone();
                        leading = leading.child(
                            details::menu_item(
                                format!("dismiss-{}", account.id),
                                "Dismiss",
                                LucideIcon::X,
                                None,
                                false,
                                true,
                                &look,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let id = id.clone();
                                    this.with_session(
                                        |session, cx| session.dismiss_failure(provider, &id, cx),
                                        cx,
                                    )
                                },
                            )),
                        );
                    }
                    if let Some(placement) = more.place {
                        let account_id = account.id.clone();
                        actions = actions.child(
                            details::menu_item(
                                format!("place-{}", account.id),
                                if placement == rules::PlaceAction::Activate {
                                    "Activate in…"
                                } else {
                                    "Move to…"
                                },
                                LucideIcon::ArrowLeftRight,
                                None,
                                false,
                                !disabled,
                                &look,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.open_place(provider, &account_id, cx),
                            )),
                        );
                    }
                    if let Some(place) = park.filter(|_| more.park) {
                        let park_draft = PlaceDraft::park(provider, login, &place);
                        let park_account = account.id.clone();
                        let park_text = mini_rules::account_places(&view, login)
                            .iter()
                            .filter(|item| !item.behind_token)
                            .map(|item| rules::account_park_text(&view, login, &item.place.id))
                            .collect::<Vec<_>>()
                            .join(" ");
                        actions = actions.child(
                            details::menu_item(
                                format!("park-{park_account}"),
                                "Park",
                                LucideIcon::Archive,
                                Some(park_text.clone()).filter(|text| !text.is_empty()),
                                false,
                                !disabled,
                                &look,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.open(Dialog::Place(park_draft.clone()), cx)
                                },
                            )),
                        );
                    }
                    let reset_label = match provider {
                        AccountProvider::Codex => "Use a full reset",
                        _ => "Use a reset",
                    };
                    if more.reset {
                        let credit = rules::next_reset(&login.resets)
                            .expect("a reset is available")
                            .clone();
                        let place = rules::reset_place(&login.place_ids, &view.places)
                            .expect("a usable reset has a folder")
                            .to_owned();
                        let identity = account.identity_key.clone();
                        let name = self.name(account);
                        let reset_account = account.id.clone();
                        actions = actions.child(
                            details::menu_item(
                                format!("reset-{}", account.id),
                                reset_label,
                                LucideIcon::RotateCw,
                                Some(format!("{} left", login.resets.len())),
                                false,
                                !disabled,
                                &look,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let intent = reset_intent(ResetRequest {
                                        provider,
                                        account: &reset_account,
                                        place_id: Some(&place),
                                        credit: &credit.id,
                                        identity: Some(&identity),
                                        key: uuid::Uuid::new_v4().to_string(),
                                    });
                                    match intent {
                                        Ok(intent) => this.open(
                                            Dialog::Reset {
                                                intent,
                                                name: name.clone(),
                                                title: credit.title.clone(),
                                                expires_at: credit.expires_at,
                                            },
                                            cx,
                                        ),
                                        Err(_) => this.set_error(
                                            Some(
                                                "Refresh accounts before using this reset.".into(),
                                            ),
                                            cx,
                                        ),
                                    }
                                },
                            )),
                        );
                    } else if let Some(why) =
                        rules::held_reset_reason(&login.place_ids, &login.resets, &view.places)
                    {
                        actions = actions.child(details::menu_item(
                            format!("reset-{}", account.id),
                            reset_label,
                            LucideIcon::RotateCw,
                            Some(why.to_owned()),
                            false,
                            false,
                            &look,
                        ));
                    }
                    actions = actions.child(
                        details::menu_item(
                            format!("rename-{}", account.id),
                            "Rename",
                            LucideIcon::Pencil,
                            None,
                            false,
                            !disabled,
                            &look,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.open_name(&rename, cx))),
                    );
                    if more.sign_in {
                        let account_id = account.id.clone();
                        actions = actions.child(
                            details::menu_item(
                                format!("signin-{}", account.id),
                                "Sign in again",
                                LucideIcon::LogIn,
                                None,
                                false,
                                !disabled,
                                &look,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.sign_in_again(provider, Some(account_id.clone()), cx)
                                },
                            )),
                        );
                    }
                    if more.token {
                        let reveal = account.id.clone();
                        let replace = account.id.clone();
                        actions = actions
                            .child(
                                details::menu_item(
                                    format!("reveal-{}", account.id),
                                    if login.kind == rules::LoginKind::Token {
                                        "Show setup token"
                                    } else {
                                        "Show API key"
                                    },
                                    LucideIcon::Eye,
                                    None,
                                    false,
                                    !disabled,
                                    &look,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let account = reveal.clone();
                                        this.with_session(
                                            |session, cx| session.reveal(provider, account, cx),
                                            cx,
                                        )
                                    },
                                )),
                            )
                            .child(
                                details::menu_item(
                                    format!("replace-{}", account.id),
                                    if login.kind == rules::LoginKind::Token {
                                        "Replace setup token"
                                    } else {
                                        "Replace API key"
                                    },
                                    LucideIcon::Key,
                                    None,
                                    false,
                                    !disabled,
                                    &look,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open(
                                            Dialog::Secret {
                                                provider,
                                                account: Some(replace.clone()),
                                            },
                                            cx,
                                        )
                                    },
                                )),
                            );
                    }
                    actions = actions.child(
                        details::menu_item(
                            format!("forget-{}", account.id),
                            "Forget",
                            LucideIcon::Trash2,
                            more.forget_issue.map(str::to_owned),
                            true,
                            !disabled && more.forget_issue.is_none(),
                            &look,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if forget.place_ids.is_empty() {
                                this.open_forget(&forget, cx);
                            }
                        })),
                    );
                    if self.menu.as_deref() == Some(account.id.as_str()) {
                        let entity = cx.entity();
                        let menu = Popover::new(
                            format!("account-menu-{}", account.id),
                            Anchor::Slot(anchor),
                        )
                        .options(PopoverOptions {
                            side: Side::Bottom,
                            align: Align::End,
                            gap: gpui::px(MENU_GAP),
                            ..Default::default()
                        })
                        .surface(Some(PopoverSurface {
                            fill: look.overlay,
                            radius: look.r,
                            shadow: look.shadow_pop.clone(),
                        }))
                        .autofocus()
                        .on_dismiss(move |_, _, cx| {
                            entity.update(cx, |this, cx| {
                                this.menu = None;
                                cx.notify();
                            })
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w(gpui::px(MENU_MIN_WIDTH))
                                .p_2()
                                .children(minicode_ui::locator::surface(
                                    cx,
                                    format!("menu:More for {}", self.name(account)),
                                    format!("More for {}", self.name(account)),
                                ))
                                .child(leading)
                                .child(actions.id(format!("account-menu-mutations-{}", account.id)))
                                .id(format!("account-menu-actions-{}", account.id))
                                .cursor_default()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.menu = None;
                                    cx.notify();
                                })),
                        );
                        card = card.child(menu);
                    }
                    cards = cards.child(card);
                }
                group = group.child(cards);
            } else {
                group = group.child(crate::settings::ui::reading(
                    format!("accounts-reading-{provider:?}"),
                    format!("Reading accounts on {}", self.machine_name),
                    &look,
                ));
            }
            page = page.child(group);
        }
        if !self.f.online
            || self
                .f
                .read_errors
                .values()
                .any(|error| error != "forbidden")
        {
            page = page.child(
                action("accounts-retry-connection", "Retry connection", &look)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AccountEvent::RetryConnection))),
            );
        }
        let overlay = self.dialog_view(&look, window, cx);
        div()
            .relative()
            .w_full()
            .h_full()
            .child(
                page.children(
                    self.f
                        .flow
                        .not_activated
                        .as_ref()
                        .map(|(_, notice)| div().text_color(look.attn).child(notice.clone())),
                )
                .children(self.error().map(|error| {
                    div().text_color(look.attn).child(error.clone()).child(
                        action("accounts-dismiss-notice", "Dismiss", &look)
                            .on_click(cx.listener(|this, _, _, cx| this.set_error(None, cx))),
                    )
                })),
            )
            .children(overlay)
    }
}

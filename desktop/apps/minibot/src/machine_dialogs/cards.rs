use super::*;

pub(super) fn cancel(
    id: &'static str,
    look: &MiniTokens,
    cx: &mut Context<MachinesPage>,
) -> gpui::Stateful<Div> {
    dialog::act(id, "Cancel", dialog::Act::Cancel, look)
        .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))
}

pub(super) fn confirm_card(
    confirm: &ConfirmDialog,
    look: &MiniTokens,
    cx: &mut Context<MachinesPage>,
) -> dialog::Card {
    let then = confirm.then.clone();
    dialog::confirm(
        dialog::Ids {
            card: "machine-confirm",
            cancel: "cancel-confirm",
            yes: "confirm-machine",
        },
        &dialog::Confirm {
            title: confirm.title.clone(),
            body: confirm.body.clone(),
            yes: confirm.label.to_owned(),
            danger: confirm.danger,
            error: None,
        },
        look,
        cx.listener(|this, _, _, cx| this.close_dialog(cx)),
        cx.listener(move |this, _, _, cx| this.confirmed(then.clone(), cx)),
    )
}

pub(super) fn identity_card(
    dialog: &IdentityDialog,
    look: &MiniTokens,
    cx: &mut Context<MachinesPage>,
) -> dialog::Card {
    let ready =
        !dialog.busy && (!dialog.name_required || !dialog.name.read(cx).text().trim().is_empty());
    let mut grid = div()
        .id("identity-icons")
        .named(Role::RadioGroup, "Icon")
        .flex()
        .flex_wrap()
        .gap_2()
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if let Some(step) = icon_step(&event.keystroke.key) {
                cx.stop_propagation();
                this.step_icon(step, window, cx);
            }
        }));
    for (index, (id, glyph_name, label)) in MACHINE_ICON_GLYPHS.into_iter().enumerate() {
        let chosen = dialog.icon == id;
        grid = grid.child(
            icon_action(
                format!("identity-icon-{id}"),
                label,
                glyph_name,
                false,
                look,
            )
            .role(Role::RadioButton)
            .aria_toggled(if chosen {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .track_button(&dialog.icon_focus[index])
            .size(px(40.))
            .justify_center()
            .rounded(look.r_sm)
            .bg(if chosen { look.accent } else { look.sunk })
            .when(!dialog.busy, |button| {
                button.on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(MachineDialog::Identity(dialog)) = &mut this.dialog {
                        dialog.icon = id.to_owned();
                    }
                    cx.notify();
                }))
            }),
        );
    }
    dialog::card("machine-identity-dialog", dialog.title, look)
        .child(dialog::field(
            "identity-name-field",
            dialog.name.clone(),
            look,
        ))
        .child(dialog::line("Icon", look).text_color(look.ink3))
        .child(grid)
        .children(dialog.error.clone().map(|error| dialog::error(error, look)))
        .child(
            dialog::acts()
                .child(cancel("cancel-identity", look, cx))
                .child(
                    dialog::disabled(
                        dialog::act("save-identity", "Save", dialog::Act::Yes, look),
                        !ready,
                    )
                    .when(ready, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.save_identity(cx)))
                    }),
                ),
        )
}

pub(super) fn pair_machine_card(
    dialog: &PairMachineDialog,
    look: &MiniTokens,
    cx: &mut Context<MachinesPage>,
) -> dialog::Card {
    let link = dialog.link.clone();
    let text = dialog.link.read(cx).text().trim().to_owned();
    let ready = !dialog.busy && !text.is_empty();
    let target = parse_pairing_link(&text).ok().map(|parsed| parsed.base_url);
    let note = match (&dialog.error, target) {
        (Some(error), _) => Some(dialog::error(error.clone(), look).into_any_element()),
        (None, Some(target)) => Some(
            dialog::line(format!("Pairs with {target}"), look)
                .id("pair-target")
                .debug_selector(|| "pair-target".into())
                .text_color(look.ink3)
                .into_any_element(),
        ),
        (None, None) => None,
    };
    dialog::card("pair-machine-dialog", dialog.title.clone(), look)
        .child(dialog::body(
            "Run minicode-host pair on the machine, then paste its link.",
            look,
        ))
        .child(dialog::field("pair-link-field", link.clone(), look))
        .children(note)
        .child(
            dialog::acts()
                .child(cancel("cancel-pair-machine", look, cx))
                .child(
                    dialog::disabled(
                        dialog::act("pair-machine", "Pair", dialog::Act::Yes, look),
                        !ready,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let text = link.read(cx).text().trim().to_owned();
                        if !text.is_empty() {
                            this.pair_machine(text, cx);
                        }
                    })),
                ),
        )
}

fn copy_link(
    link: String,
    copied: bool,
    look: &MiniTokens,
    cx: &mut Context<MachinesPage>,
) -> gpui::Stateful<Div> {
    dialog::field_icon(
        "copy-pair-link",
        if copied {
            LucideIcon::Check
        } else {
            LucideIcon::Copy
        },
        if copied {
            "Copied"
        } else {
            "Copy pairing link"
        },
        look,
    )
    .when(!copied, |button| {
        button.on_click(cx.listener(move |this, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
            if let Some(MachineDialog::PairDevice(dialog)) = &mut this.dialog {
                dialog.copied = true;
            }
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(COPIED).await;
                let _gone = this.update(cx, |this, cx| {
                    if let Some(MachineDialog::PairDevice(dialog)) = &mut this.dialog {
                        dialog.copied = false;
                    }
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
        }))
    })
}

pub(super) fn pair_device_card(
    dialog: &PairDeviceDialog,
    devices: &[DeviceView],
    look: &MiniTokens,
    cx: &mut Context<MachinesPage>,
) -> dialog::Card {
    let paired = dialog.pairing.as_ref().and_then(|pairing| {
        devices
            .iter()
            .find(|device| device.created_at > minted_at(pairing.expires_at))
    });
    let card = dialog::card(
        "pair-device-dialog",
        if paired.is_some() {
            "Device paired"
        } else {
            "Pair a device"
        },
        look,
    );
    if let Some(device) = paired {
        return card
            .child(
                div()
                    .flex()
                    .justify_center()
                    .child(glyph("check", 28., look.ok)),
            )
            .child(dialog::line(
                format!(
                    "{} is paired with {}. It shows up under its devices.",
                    device.name, dialog.machine_name
                ),
                look,
            ))
            .child(
                dialog::acts().child(
                    dialog::act("pair-done", "Done", dialog::Act::Yes, look)
                        .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                ),
            );
    }
    if let Some(pairing) = &dialog.pairing {
        let left = dialog
            .left_ms(cx.background_executor().now())
            .expect("a displayed code has an arrival time");
        let expired = left <= 0;
        let shield = |text: String| {
            div()
                .flex()
                .items_start()
                .gap_2()
                .text_step(PX_12)
                .text_color(look.ink3)
                .child(
                    div()
                        .flex_none()
                        .child(glyph("shield-check", 14., look.ink3)),
                )
                .child(div().flex_1().min_w_0().child(text))
        };
        return card
            .children(pairing.qr.as_ref().map(|qr| {
                div()
                    .flex()
                    .justify_center()
                    .child(QrCode::new(qr, QrLook::minibot(look)).expired(expired))
            }))
            .child(dialog::line(
                if expired {
                    "This code expired."
                } else {
                    "Scan it with Mini on your phone, or paste the link into Add a machine on another computer."
                },
                look,
            ))
            .child(dialog::value(
                "pair-link",
                pairing.link.clone(),
                [copy_link(pairing.link.clone(), dialog.copied, look, cx)],
                look,
            ))
            .child(if expired {
                div()
                    .text_step(PX_12)
                    .text_color(look.ink3)
                    .child("Codes last 5 minutes and work once.")
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .id("pair-expires")
                            .debug_selector(|| "pair-expires".into())
                            .text_step(PX_12)
                            .text_color(look.ink3)
                            .child(format!("Expires in {} · works once", countdown_text(left))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_step(PX_12)
                            .text_color(look.ink3)
                            .child(glyph("loader-circle", 14., look.ink3))
                            .child("Waiting for a device…"),
                    )
            })
            .child(
                shield(format!(
                    "A paired device gets full access to {}: its chats, files and terminals. Revoke it any time under its devices.",
                    dialog.machine_name
                )),
            )
            .child(
                dialog::acts()
                    .when(dialog.local, |row| {
                        row.child(
                            dialog::act("pair-back", "Back", dialog::Act::Cancel, look).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Some(MachineDialog::PairDevice(dialog)) =
                                        &mut this.dialog
                                    {
                                        dialog.pairing = None;
                                        dialog.ticker = None;
                                    }
                                    cx.notify();
                                }),
                            ),
                        )
                    })
                    .child(if expired {
                        dialog::disabled(
                            dialog::act("new-code", "New code", dialog::Act::Yes, look),
                            dialog.busy,
                        )
                        .when(!dialog.busy, |button| {
                            button.on_click(cx.listener(|this, _, _, cx| this.create_code(cx)))
                        })
                    } else {
                        dialog::act("pair-done", "Done", dialog::Act::Yes, look)
                            .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx)))
                    }),
            );
    }
    let error = dialog.error.clone().map(|error| dialog::error(error, look));
    if !dialog.local {
        return card
            .child(match error {
                Some(error) => error,
                None => dialog::body(format!("Creating a code on {}…", dialog.machine_name), look),
            })
            .child(
                dialog::acts()
                    .child(cancel("cancel-pair-device", look, cx))
                    .child(
                        dialog::disabled(
                            dialog::act("retry-code", "Try again", dialog::Act::Yes, look),
                            dialog.busy,
                        )
                        .when(!dialog.busy, |button| {
                            button.on_click(cx.listener(|this, _, _, cx| this.create_code(cx)))
                        }),
                    ),
            );
    }
    let ready = dialog.tailscale || !dialog.base.read(cx).text().trim().is_empty();
    let name = dialog.machine_name.clone();
    let page = cx.entity();
    card.child(dialog::body(
        format!(
            "Creates a one-time code for a phone, a browser or another computer. It needs an HTTPS address that reaches {name}."
        ),
        look,
    ))
    .child(dialog::options(
        "pair-via",
        "Address",
        vec![
            dialog::Pick {
                id: "pair-via-tailscale".into(),
                label: "Tailscale · Recommended".into(),
                note: Some(format!("Serves {name} privately on your tailnet.").into()),
                selected: dialog.tailscale,
            },
            dialog::Pick {
                id: "pair-via-custom".into(),
                label: "My own HTTPS address".into(),
                note: Some(
                    format!("A reverse proxy or tunnel you run in front of {name}.").into(),
                ),
                selected: !dialog.tailscale,
            },
        ],
        look,
        std::rc::Rc::new(move |index, window, cx| {
            page.update(cx, |this, cx| {
                if let Some(MachineDialog::PairDevice(dialog)) = &mut this.dialog {
                    dialog.tailscale = index == 0;
                    if index == 1 {
                        window.focus(&dialog.base.focus_handle(cx), cx);
                    }
                }
                cx.notify();
            })
        }),
    ))
    .when(!dialog.tailscale, |card| {
        card.child(dialog::field("pair-base-field", dialog.base.clone(), look))
    })
    .children(error)
    .child(
        dialog::acts().child(cancel("cancel-pair-device", look, cx)).child(
            dialog::disabled(
                dialog::act(
                    "show-code",
                    if dialog.busy { "Creating code…" } else { "Show code" },
                    dialog::Act::Yes,
                    look,
                ),
                dialog.busy || !ready,
            )
            .when(!dialog.busy && ready, |button| {
                button.on_click(cx.listener(|this, _, _, cx| this.create_code(cx)))
            }),
        ),
    )
}

use super::*;

impl SessionView {
    pub fn reply_actions(&self, cx: &mut Context<Self>) -> ReplyActions {
        gpui::frame_stats::count("reply actions built");
        minicode_ui::photos::begin_embedded_images(cx.entity_id(), cx);
        let view = cx.entity().downgrade();
        let open_photo: minicode_ui::photos::OpenPhoto = Rc::new({
            let view = view.clone();
            move |gallery, window, cx| {
                let _ = view.update(cx, |view, cx| view.open_viewer(gallery, window, cx));
            }
        });
        let session_link =
            |event: fn(String) -> SessionEvent| -> crate::transcript::OpenSessionAction {
                let view = view.clone();
                Rc::new(move |row_id, _, cx| {
                    let _ = view.update(cx, |_, cx| cx.emit(event(row_id.to_owned())));
                })
            };
        ReplyActions {
            open_diff: Some(Rc::new({
                let view = view.clone();
                move |path, _, cx| {
                    let _ = view.update(cx, |view, cx| {
                        if let Some(host) = view.live.value() {
                            cx.emit(SessionEvent::OpenSessionChanges {
                                cwd: crate::session_review::work_cwd(host).to_owned(),
                                path: Some(path.path.clone()),
                            });
                        }
                    });
                }
            })),
            image: Some(self.transcript.image_renderer(open_photo.clone())),
            path_menu: Some(Rc::new({
                let view = view.clone();
                move |path, position, window, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.file_menu = Some((path.clone(), position, window.focused(cx)));
                        cx.notify();
                    });
                }
            })),
            selection: Some(self.selection.handle()),
            open_inline_path: Some(Rc::new({
                let view = view.clone();
                move |path, _, cx| {
                    let _ = view.update(cx, |view, cx| view.open_inline_file(path, cx));
                }
            })),
            open_subagent: Some(crate::subagent_tab::open_subagent_action(view.clone())),
            open_automation: Some(Rc::new({
                let view = view.clone();
                move |automation_id, _, cx| {
                    let _ = view.update(cx, |_, cx| {
                        cx.emit(SessionEvent::OpenAutomation(automation_id.to_owned()))
                    });
                }
            })),
            open_accounts: Some(Rc::new({
                let view = view.clone();
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| {
                        cx.emit(SessionEvent::OpenAccounts(view.machine.id.clone()))
                    });
                }
            })),
            copy: Rc::new(|text, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()))
            }),
            open_path: Rc::new({
                let view = view.clone();
                move |path, _, cx| {
                    let mut path = path.clone();
                    let _ = view.update(cx, |view, cx| {
                        let (cwd, home) = view.transcript.link_root();
                        let Some(resolved) =
                            minicode_app_client::rules::paths::resolve_workspace_path(
                                &path.path, cwd, home,
                            )
                        else {
                            view.problem(format!("Can't open {}", path.path), cx);
                            return;
                        };
                        path.path = resolved;
                        cx.emit(SessionEvent::OpenFile(path));
                    });
                }
            }),
            copy_turn: Rc::new({
                let view = view.clone();
                move |turn_id, text, files, _, cx| {
                    crate::notifications::host::play_ui_sound(
                        minicode_notifications::sounds::Sound::Scan,
                        cx,
                    );
                    let (turn_id, text, files) =
                        (turn_id.to_owned(), text.to_owned(), files.to_vec());
                    let _ = view.update(cx, |view, cx| {
                        let machine = view.machine.clone();
                        cx.spawn(async move |view, cx| {
                            let copied = crate::composer_files::clipboard::copy_message(
                                text, files, machine, cx,
                            )
                            .await;
                            let _ = view.update(cx, |view, cx| match copied {
                                Ok(item) => {
                                    cx.write_to_clipboard(item);
                                    view.show_copied(turn_id, cx);
                                }
                                Err(error) => view.problem(error, cx),
                            });
                        })
                        .detach();
                    });
                }
            }),
            hover_metrics: Rc::new({
                let view = view.clone();
                move |turn_id, hovered, _, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.transcript.hover_metrics(turn_id, hovered);
                        cx.notify();
                    });
                }
            }),
            continue_turn: self.can_continue(cx).then(|| -> ContinueAction {
                let view = view.clone();
                Rc::new(move |unsent, _, cx| {
                    let _ = view.update(cx, |view, cx| view.continue_turn(unsent, cx));
                })
            }),
            toggle_subagent: Rc::new({
                let view = view.clone();
                move |run_id, open, _, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.transcript.toggle_subagent(run_id, open);
                        cx.notify();
                    });
                }
            }),
            toggle_row: Rc::new({
                let view = view.clone();
                move |block_id, open, _, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.transcript.toggle_row(block_id, open);
                        cx.notify();
                    });
                }
            }),
            send_draft: (!self.worktree_removed() && self.models_ready(cx)).then(
                || -> DraftAction {
                    let view = view.clone();
                    Rc::new(move |draft, _, cx| {
                        let _ = view.update(cx, |view, cx| view.send_draft(draft, cx));
                    })
                },
            ),
            open_photo,
            play_file: Some(Rc::new({
                let view = view.clone();
                let machine = self.machine.clone();
                move |file, _, cx| {
                    SessionView::play_file_for(view.clone(), &machine, file, cx);
                }
            })),
            open_session: session_link(SessionEvent::OpenSession),
            open_sender: session_link(SessionEvent::OpenSender),
            toggle_note: notes_enabled(cx).then(|| -> crate::transcript::NoteAction {
                let view = view.clone();
                Rc::new(move |block_id, text, _, cx| {
                    let _ = view.update(cx, |view, cx| view.toggle_note(block_id, text, cx));
                })
            }),
            remove_draft: Rc::new({
                let view = view.clone();
                move |draft, _, cx| {
                    let _ = view.update(cx, |view, cx| view.remove_draft(draft, cx));
                }
            }),
            edit_last_turn: Rc::new({
                let view = view.clone();
                move |window, cx| {
                    let _ = view.update(cx, |view, cx| view.edit_last_turn(window, cx));
                }
            }),
            toggle_phase: Rc::new({
                let view = view.clone();
                move |phase_id, open, _, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.transcript.toggle_phase(phase_id, open);
                        cx.notify();
                    });
                }
            }),
        }
    }

    fn show_copied(&mut self, turn_id: String, cx: &mut Context<Self>) {
        self.transcript.set_copied(Some(turn_id.clone()));
        cx.notify();
        cx.spawn(async move |view, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = view.update(cx, |view, cx| {
                if view.transcript.copied() == Some(turn_id.as_str()) {
                    view.transcript.set_copied(None);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

pub(super) fn notes_enabled(cx: &App) -> bool {
    cx.try_global::<crate::settings::remaining::local::Local>()
        .is_none_or(|local| local.notes)
}

use super::*;

impl SessionView {
    pub(super) fn problem(&mut self, problem: String, cx: &mut Context<Self>) {
        self.error = Some(problem);
        cx.notify();
    }

    pub(super) fn worktree_removed(&self) -> bool {
        self.live
            .value()
            .is_some_and(|host| host.session.worktree_removed)
    }

    pub(super) fn can_continue(&self, cx: &App) -> bool {
        !self.composer.read(cx).is_busy() && !self.worktree_removed()
    }

    pub(super) fn continue_turn(&mut self, unsent: Option<&UserBlock>, cx: &mut Context<Self>) {
        self.sync_user_preferences(cx);
        let (text, attachments) = match unsent {
            Some(user) => (user.text.clone(), user.attachments.clone()),
            None => {
                self.delivery.next_app_written = true;
                (CONTINUE_PROMPT.to_owned(), Vec::new())
            }
        };
        let follow_up = self.follow_up;
        self.dispatch(text, attachments, follow_up, FollowUpMethod::Send, None, cx);
    }

    pub(super) fn send_draft(&mut self, draft: &UserBlock, cx: &mut Context<Self>) {
        self.sync_user_preferences(cx);
        let follow_up = self.follow_up;
        self.dispatch(
            draft.text.clone(),
            draft.attachments.clone(),
            follow_up,
            FollowUpMethod::Send,
            Some(draft.id.clone()),
            cx,
        );
    }

    pub(super) fn remove_draft(&mut self, draft: &UserBlock, cx: &mut Context<Self>) {
        let request = self.machine.request::<SessionsRemoveDraft>(
            SessionRemoveDraftParams {
                session_id: self.key.session_id.clone(),
                draft_block_id: draft.id.clone(),
                app: None,
            },
            cx,
        );
        cx.spawn(async move |view, cx| {
            if let Err(error) = request.await {
                let _ = view.update(cx, |view, cx| {
                    view.problem(format!("Removing the draft failed: {error}"), cx)
                });
            }
        })
        .detach();
    }

    pub(super) fn edit_last_turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recall_last_turn(cx) {
            window.focus(&self.composer.focus_handle(cx), cx);
        }
    }

    pub(super) fn recall_last_turn(&mut self, cx: &mut Context<Self>) -> bool {
        if self.composer.read(cx).is_editing() {
            self.leave_edit(true, cx);
            return false;
        }
        let Some(recalled) = self.live.value().and_then(|host| {
            let editable = self.transcript.editable()?;
            last_user_turn_block(&host.session.blocks).filter(|block| block.id == editable)
        }) else {
            return false;
        };
        let (text, attachments) = (recalled.text.clone(), recalled.attachments.clone());
        self.enter_edit(&text, attachments, cx);
        true
    }

    fn enter_edit(&mut self, text: &str, attachments: Vec<Attachment>, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, cx| {
            composer.recall(text, attachments, cx);
        });
        cx.notify();
    }

    pub(super) fn leave_edit(&mut self, clear: bool, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, cx| {
            if clear {
                composer.clear(cx);
            }
            composer.set_editing(false, cx);
        });
        cx.notify();
    }

    pub(super) fn send(
        &mut self,
        text: String,
        opposite: bool,
        attachments: Vec<Attachment>,
        cx: &mut Context<Self>,
    ) {
        if self.preparing_workspace.is_some() {
            return;
        }
        self.sync_user_preferences(cx);
        let busy = self.composer.read(cx).is_busy();
        let editing = self.composer.read(cx).is_editing();
        let follow_up = if opposite && busy && !editing {
            opposite_of(self.follow_up)
        } else {
            self.follow_up
        };
        let harness = self.live.value().map(|host| {
            minicode_app_client::rules::requests::running_turn_harness(host)
                .unwrap_or(&host.session.harness)
        });
        let method = follow_up_method(busy, Some(follow_up), harness, editing);
        if self.is_empty() {
            self.composer_motion.capture(
                self.composer.read(cx).layout_bounds(),
                cx.background_executor().now(),
            );
        }
        self.capture_delivery_draft(cx);
        self.leave_edit(true, cx);
        self.dispatch(text, attachments, follow_up, method, None, cx);
    }

    fn dispatch(
        &mut self,
        text: String,
        attachments: Vec<Attachment>,
        follow_up: FollowUpBehavior,
        method: FollowUpMethod,
        draft_block_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.dispatch_with_workspace(text, attachments, follow_up, method, draft_block_id, cx);
    }

    pub(super) fn delivered(
        &mut self,
        local: u64,
        answer: Result<CommandReceipt, CommandError>,
        cx: &mut Context<Self>,
    ) {
        self.delivery_answer(local, &answer, cx);
        let Some(index) = self.outgoing.iter().position(|item| item.local == local) else {
            return;
        };
        match answer {
            Ok(receipt) => {
                self.composer
                    .update(cx, |composer, cx| composer.sent(receipt.command_id, cx));
                self.outgoing.remove(index);
            }
            Err(CommandError::Uncertain { command_id }) => {
                self.outgoing[index].delivery = Delivery::Uncertain { command_id };
            }
            Err(error) => {
                let failed = self.outgoing.remove(index);
                match &failed.delivery {
                    Delivery::Retrying { command_id } => {
                        self.outgoing.insert(
                            index,
                            Outgoing {
                                delivery: Delivery::Uncertain {
                                    command_id: command_id.clone(),
                                },
                                ..failed.clone()
                            },
                        );
                    }
                    Delivery::Sending | Delivery::Uncertain { .. } => {
                        if self.restore_after_refusal(&error, cx) {
                            self.restore_refused_delivery(local, &failed, cx);
                        }
                    }
                }
                if matches!(failed.delivery, Delivery::Sending)
                    && crate::composer_files::SendNotice::is_definite(&error)
                {
                    let name = self.live.value().map_or_else(
                        || "Conversation".into(),
                        |host| {
                            minicode_app_client::rules::labels::session_display_title(
                                &host.session.title,
                                &host.session.harness,
                            )
                            .to_owned()
                        },
                    );
                    cx.emit(SessionEvent::SendNotice(
                        crate::composer_files::SendNotice::command(
                            format!("send-refused-{}", self.row_id()),
                            "Message not sent",
                            name,
                            &error,
                        ),
                    ));
                } else {
                    self.problem(format!("Sending failed: {error}"), cx);
                }
            }
        }
        self.sync_delivery(cx);
        cx.notify();
    }

    pub(super) fn uncertain_notice(&self, cx: &mut Context<Self>) -> Option<Notice> {
        let item = self.outgoing.iter().find(|item| {
            matches!(
                item.delivery,
                Delivery::Uncertain { .. } | Delivery::Retrying { .. }
            )
        })?;
        let (local, retrying) = (
            item.local,
            matches!(item.delivery, Delivery::Retrying { .. }),
        );
        let view = cx.entity().downgrade();
        Some(Notice {
            text: UNCERTAIN_NOTICE.to_owned(),
            detail: self.error.clone(),
            alert: self.error.is_some(),
            actions: vec![NoticeAction {
                label: RETRY,
                run: Rc::new(move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.retry(local, cx));
                }),
            }],
            disabled: retrying,
        })
    }

    pub fn retry(&mut self, local: u64, cx: &mut Context<Self>) {
        if self
            .outgoing
            .iter()
            .any(|item| item.local == local && matches!(item.delivery, Delivery::Uncertain { .. }))
        {
            self.error = None;
        }
        let Some(item) = self.outgoing.iter_mut().find(|item| item.local == local) else {
            return;
        };
        let Delivery::Uncertain { command_id } = &item.delivery else {
            return;
        };
        let (command_id, method) = (command_id.clone(), item.method);
        item.delivery = Delivery::Retrying {
            command_id: command_id.clone(),
        };
        self.arm_working_send(local, &command_id, cx);
        let request = match method {
            FollowUpMethod::Steer => self.machine.retry::<SessionsSteer>(&command_id, cx),
            FollowUpMethod::Queue => self.machine.retry::<SessionsQueue>(&command_id, cx),
            FollowUpMethod::Send => self.machine.retry::<SessionsSend>(&command_id, cx),
            FollowUpMethod::EditLastTurn => {
                self.machine.retry::<SessionsEditLastTurn>(&command_id, cx)
            }
        };
        cx.spawn(async move |view, cx| {
            let answer = request.await;
            let _ = view.update(cx, |view, cx| view.delivered(local, answer, cx));
        })
        .detach();
        self.sync_delivery(cx);
        cx.notify();
    }

    pub fn discard(&mut self, local: u64, cx: &mut Context<Self>) {
        let Some(index) = self.outgoing.iter().position(|item| item.local == local) else {
            return;
        };
        let Delivery::Uncertain { command_id } = &self.outgoing[index].delivery else {
            return;
        };
        self.machine.discard(command_id, cx);
        let item = self.outgoing.remove(index);
        if self.composer.read(cx).is_empty(cx) {
            self.composer
                .update(cx, |composer, cx| composer.set_text(&item.text, cx));
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(item.text));
        }
        cx.notify();
    }

    pub(super) fn stop(&mut self, cx: &mut Context<Self>) {
        self.stop_or_defer(cx);
    }
}

use super::*;
use crate::composer::ComposerEvent;
use crate::drafts::Draft;
use gpui::{AnyWindowHandle, Focusable, Task};
use minicode_app_client::rules::follow_up::{
    EditHold, FollowUpMethod, changed_queued_message, edit_hold_now, follow_up_method,
    queued_edit_changed,
};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::sessions::*;
use minicode_ui::field::Selection;
#[cfg(test)]
#[path = "tests.rs"]
mod tests;

pub(super) struct Edit {
    pub message: QueuedMessage,
    pub input: Entity<Composer>,
    pub in_composer: bool,
    pub gone: bool,
    pub hold: EditHold<u64>,
    pub saving: bool,
    pub error: Option<String>,
    pub conflict: Option<QueuedMessage>,
    pub attempt: Option<(Save, String)>,
    pub intent: Option<Intent>,
    pub new_send: Option<super::send::Sent>,
    pub uploads: HashMap<String, Attachment>,
    written: bool,
    _sent: Subscription,
    _changed: Subscription,
}

pub(in crate::composer) enum BeforeRecall {
    Now,
    AfterSave,
    Stays(gpui::FocusHandle),
}

#[derive(Clone, Copy)]
pub(super) enum Intent {
    Existing,
    New,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Save {
    Update {
        text: String,
        files: Option<Vec<Attachment>>,
        expected: QueuedMessageBaseline,
    },
    Remove(QueuedMessageBaseline),
    Release,
    Send {
        params: SessionSendParams,
        method: FollowUpMethod,
    },
}

enum SaveResult {
    HoldFailed(CommandError),
    Dispatched(Result<CommandReceipt, CommandError>),
}

fn sources(files: &[Attachment]) -> Vec<String> {
    files
        .iter()
        .map(|file| match (&file.blob_id, &file.path) {
            (Some(id), _) => format!("blob:{id}"),
            (_, Some(path)) => format!("path:{path}"),
            _ => String::new(),
        })
        .collect()
}

impl Save {
    fn run(
        &self,
        queue: &Queue,
        id: &str,
        retry: Option<&str>,
        cx: &App,
    ) -> Task<Result<CommandReceipt, CommandError>> {
        match (self, retry) {
            (Self::Update { .. }, Some(command)) => {
                queue.machine.retry::<SessionsQueueUpdate>(command, cx)
            }
            (
                Self::Update {
                    text,
                    files,
                    expected,
                },
                None,
            ) => queue.machine.request::<SessionsQueueUpdate>(
                SessionQueueUpdateParams {
                    session_id: queue.session_id.clone(),
                    queue_id: id.into(),
                    text: text.clone(),
                    attachments: files.clone(),
                    expected: Some(expected.clone()),
                    app: None,
                },
                cx,
            ),
            (Self::Remove(_), Some(command)) => {
                queue.machine.retry::<SessionsQueueRemove>(command, cx)
            }
            (Self::Remove(expected), None) => queue.machine.request::<SessionsQueueRemove>(
                SessionQueueRemoveParams {
                    session_id: queue.session_id.clone(),
                    queue_id: id.into(),
                    expected: Some(expected.clone()),
                    app: None,
                },
                cx,
            ),
            (Self::Release, Some(command)) => {
                queue.machine.retry::<SessionsQueueRelease>(command, cx)
            }
            (Self::Release, None) => queue.machine.request::<SessionsQueueRelease>(
                SessionQueueEntryParams {
                    session_id: queue.session_id.clone(),
                    queue_id: id.into(),
                    app: None,
                },
                cx,
            ),
            (Self::Send { params, method }, retry) => match method {
                FollowUpMethod::Send => match retry {
                    Some(id) => queue.machine.retry::<SessionsSend>(id, cx),
                    None => queue.machine.request::<SessionsSend>(params.clone(), cx),
                },
                FollowUpMethod::Steer => match retry {
                    Some(id) => queue.machine.retry::<SessionsSteer>(id, cx),
                    None => queue.machine.request::<SessionsSteer>(
                        SessionSteerParams {
                            session_id: params.session_id.clone(),
                            text: params.text.clone(),
                            attachments: params.attachments.clone(),
                            presentation: None,
                            undo_ms: params.undo_ms,
                            app: None,
                        },
                        cx,
                    ),
                },
                FollowUpMethod::Queue => match retry {
                    Some(id) => queue.machine.retry::<SessionsQueue>(id, cx),
                    None => queue.machine.request::<SessionsQueue>(
                        SessionQueueParams {
                            session_id: params.session_id.clone(),
                            text: params.text.clone(),
                            attachments: params.attachments.clone(),
                            presentation: None,
                            follow_up: params.follow_up,
                            undo_ms: params.undo_ms,
                            app: None,
                        },
                        cx,
                    ),
                },
                FollowUpMethod::EditLastTurn => {
                    unreachable!("a queued edit sent as new cannot replace the last turn")
                }
            },
        }
    }
}

impl Queue {
    pub(super) fn begin_edit(
        &mut self,
        message: QueuedMessage,
        window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        if !message.agent_messages.is_empty()
            || self.uncertain_message(&message.id)
            || !self.online(cx)
        {
            return;
        }
        if let Some(edit) = &self.edit {
            if edit.message.id == message.id {
                let focus = edit.input.focus_handle(cx);
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, cx| window.focus(&focus, cx));
                });
            } else if !edit.saving && !edit.gone {
                self.next_edit = Some((message, window));
                let input = edit.input.clone();
                cx.defer(move |cx| input.update(cx, |input, cx| input.send(false, cx)));
            }
            return;
        }
        let parent = self.composer.upgrade();
        let in_composer = parent
            .as_ref()
            .is_some_and(|input| input.read(cx).is_empty(cx));
        let native = parent
            .as_ref()
            .is_some_and(|input| input.read(cx).native_commands);
        let recents = parent
            .as_ref()
            .map(|input| input.read(cx).model_recents.clone())
            .unwrap_or_default();
        let (text, automations) =
            minicode_app_client::rules::automation_mentions::composer_text(&message.text);
        let draft = Draft {
            selection: Selection::caret(text.encode_utf16().count()),
            text,
            files: files::draft_files(&message.attachments, &self.images),
            mcp_tags: Vec::new(),
            automations,
            editing: false,
            folder_placed: false,
            workspace_preparation: Default::default(),
        };
        let input = cx.new(|cx| Composer::new(Some(draft), native, self.machine.clone(), cx));
        let queue = cx.weak_entity();
        input.update(cx, |input, cx| {
            input.queued_editor = Some(queue);
            input.sync_unfocused_placeholder(cx);
            input.field.update(cx, |field, cx| {
                field.set_label("Queued message");
                field.set_placeholder("Queued message", cx);
            });
            input.follow_session(&self.source, cx);
            input.set_model_recents(recents, cx);
            input.feed_menus(cx);
        });
        let sent = cx.subscribe(&input, |queue: &mut Queue, _, event, cx| match event {
            ComposerEvent::Send {
                text, attachments, ..
            } => queue.save(text.trim().into(), attachments.clone(), cx),
            ComposerEvent::ModelPicked(_) | ComposerEvent::SendNotice(_) => {
                if let Some(parent) = queue.composer.upgrade() {
                    parent.update(cx, |_, cx| cx.emit(event.clone()));
                }
            }
            _ => {}
        });
        let changed = cx.observe(&input, |_, _, cx| cx.notify());
        let id = message.id.clone();
        self.note = None;
        self.edit = Some(Edit {
            message,
            input: input.clone(),
            in_composer,
            gone: false,
            hold: EditHold::Asking {
                connection: self.epoch,
            },
            saving: false,
            error: None,
            conflict: None,
            attempt: None,
            intent: None,
            new_send: None,
            uploads: HashMap::new(),
            written: false,
            _sent: sent,
            _changed: changed,
        });
        let focus = input.focus_handle(cx);
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| window.focus(&focus, cx));
        });
        self.keep(cx);
        self.ask_hold(id, cx);
        cx.notify();
    }

    fn ask_hold(&mut self, id: String, cx: &mut Context<Self>) {
        let epoch = self.epoch;
        self.reasked = Some((epoch, self.source.session.editing_queued_message_id.clone()));
        if let Some(edit) = &mut self.edit {
            edit.hold = EditHold::Asking { connection: epoch };
        }
        let request = self.machine.request::<SessionsQueueHold>(
            SessionQueueEntryParams {
                session_id: self.session_id.clone(),
                queue_id: id.clone(),
                app: None,
            },
            cx,
        );
        cx.spawn(async move |queue, cx| {
            let answer = request.await;
            let _ = queue.update(cx, |queue, cx| {
                if epoch != queue.epoch { return; }
                if let Some(edit) = &mut queue.edit && edit.message.id == id {
                    edit.hold = match answer {
                        Ok(_) => EditHold::Held {connection:epoch, seen:false},
                        Err(error) => EditHold::Unheld { elsewhere:matches!(error, CommandError::Server(ref wire) if wire.reason.as_deref()==Some("queue_held")) },
                    };
                }
                queue.sync_edit(cx);
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn sync_edit(&mut self, cx: &mut Context<Self>) {
        let compacting = is_compacting_session(&self.source);
        let Some(edit) = &mut self.edit else { return };
        edit.hold = edit_hold_now(
            &edit.hold,
            &edit.message.id,
            &self.epoch,
            self.source.session.editing_queued_message_id.as_deref(),
        );
        edit.gone = !self
            .source
            .session
            .queued_messages
            .iter()
            .any(|message| message.id == edit.message.id)
            || (!compacting && self.steering.contains(&edit.message.id));
        let locked = edit.saving || matches!(edit.attempt, Some((Save::Send { .. }, _)));
        edit.input
            .update(cx, |input, cx| input.set_loading(locked, cx));
        if edit.gone && !edit.saving && !self.edit_changed(cx) {
            self.close_edit(cx);
            return;
        }
        let Some(edit) = &self.edit else { return };
        let held = self.source.session.editing_queued_message_id.clone();
        let key = (self.epoch, held.clone());
        if held.as_deref().is_some_and(|id| id != edit.message.id) {
            self.reasked = Some(key);
        } else if self.visible
            && !edit.saving
            && !edit.gone
            && self.online(cx)
            && matches!(edit.hold, EditHold::Unheld { .. })
            && self.reasked.as_ref() != Some(&key)
        {
            self.ask_hold(edit.message.id.clone(), cx);
        }
    }

    pub(super) fn edit_changed(&self, cx: &App) -> bool {
        let Some(edit) = &self.edit else { return false };
        let input = edit.input.read(cx);
        let files = input
            .files
            .iter()
            .map(|file| file.backend_attachment().cloned())
            .collect::<Option<Vec<_>>>();
        if input.uploading || files.is_none() {
            return true;
        }
        let typed = input.menus.read(cx).outgoing(input.field.read(cx).text());
        queued_edit_changed(
            &minicode_app_client::rules::follow_up::QueuedEdit {
                text: &edit.message.text,
                files: &sources(&edit.message.attachments),
            },
            &minicode_app_client::rules::follow_up::QueuedEdit {
                text: &typed,
                files: &sources(&files.unwrap_or_default()),
            },
        )
    }

    pub(super) fn save(&mut self, text: String, files: Vec<Attachment>, cx: &mut Context<Self>) {
        if !self.online(cx) {
            return;
        }
        let Some(edit) = &mut self.edit else { return };
        if edit.saving || edit.conflict.is_some() {
            return;
        }
        let input = edit.input.read(cx);
        let device_files = input
            .files
            .iter()
            .any(|file| file.backend_attachment().is_none());
        for (draft, file) in input.files.iter().zip(&files) {
            if draft.backend_attachment().is_none() {
                edit.uploads.insert(draft.id.clone(), file.clone());
            }
        }
        let files_changed = device_files || sources(&files) != sources(&edit.message.attachments);
        let expected = QueuedMessageBaseline {
            text: edit.message.text.clone(),
            attachments: edit.message.attachments.clone(),
        };
        if edit.gone && !matches!(edit.intent, Some(Intent::New)) {
            edit.error = Some(
                "This message was sent before you saved, as it was. Your edit is still here."
                    .into(),
            );
            cx.notify();
            return;
        }
        let action = if let Some((action @ Save::Send { .. }, _)) = &edit.attempt {
            action.clone()
        } else if matches!(edit.intent, Some(Intent::New)) {
            if text.is_empty() && files.is_empty() {
                return;
            }
            let prefs = cx.try_global::<crate::settings::remaining::local::Local>();
            let follow_up = if prefs.is_some_and(|prefs| prefs.follow_up == "queue") {
                minicode_connection::minicode_protocol::settings::FollowUpBehavior::Queue
            } else {
                minicode_connection::minicode_protocol::settings::FollowUpBehavior::Steer
            };
            Save::Send {
                method: follow_up_method(
                    self.source.session.busy,
                    Some(follow_up),
                    Some(
                        minicode_app_client::rules::requests::running_turn_harness(&self.source)
                            .unwrap_or(&self.source.session.harness),
                    ),
                    false,
                ),
                params: SessionSendParams {
                    session_id: self.session_id.clone(),
                    text,
                    attachments: files,
                    draft_block_id: None,
                    presentation: None,
                    refresh_title: false,
                    follow_up: Some(follow_up),
                    undo_ms: prefs
                        .is_none_or(|prefs| prefs.undo_send)
                        .then_some(minicode_app_client::rules::pending_send::UNDO_SEND_DELAY_MS),
                    app: None,
                },
            }
        } else if text.is_empty() && files.is_empty() {
            Save::Remove(expected)
        } else if text == edit.message.text.trim() && !files_changed {
            if matches!(edit.hold, EditHold::Unheld { .. }) {
                self.close_edit(cx);
                return;
            }
            Save::Release
        } else {
            Save::Update {
                text,
                files: files_changed.then_some(files),
                expected,
            }
        };
        self.commit(action, cx);
    }

    fn commit(&mut self, action: Save, cx: &mut Context<Self>) {
        let Some(edit) = &self.edit else { return };
        let id = edit.message.id.clone();
        let retry = edit
            .attempt
            .as_ref()
            .filter(|(sent, _)| sent == &action)
            .map(|(_, command)| command.as_str());
        let hold = (retry.is_none() && matches!(action, Save::Update { .. } | Save::Remove(_)))
            .then(|| {
                self.machine.request::<SessionsQueueHold>(
                    SessionQueueEntryParams {
                        session_id: self.session_id.clone(),
                        queue_id: id.clone(),
                        app: None,
                    },
                    cx,
                )
            });
        let request = hold.is_none().then(|| action.run(self, &id, retry, cx));
        let edit = self.edit.as_mut().expect("captured edit");
        if matches!(action, Save::Send { .. }) {
            edit.new_send = None;
        }
        edit.saving = true;
        edit.error = None;
        self.keep(cx);
        self.sync_edit(cx);
        let queue = cx.entity();
        cx.spawn(async move |_, cx| {
            let answer = if let Some(hold) = hold {
                match hold.await {
                    Ok(_) => SaveResult::Dispatched(
                        queue
                            .update(cx, |queue, cx| action.run(queue, &id, None, cx))
                            .await,
                    ),
                    Err(error) => SaveResult::HoldFailed(error),
                }
            } else {
                SaveResult::Dispatched(request.expect("request without a hold").await)
            };
            queue.update(cx, |queue, cx| {
                queue.completed_save(&id, action, answer, cx)
            });
        })
        .detach();
        cx.notify();
    }

    fn completed_save(
        &mut self,
        id: &str,
        action: Save,
        answer: SaveResult,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = &mut self.edit else { return };
        if edit.message.id != id {
            return;
        }
        edit.saving = false;
        let answer = match answer {
            SaveResult::HoldFailed(error) => {
                self.next_recall = None;
                edit.attempt = None;
                edit.hold = EditHold::Unheld {
                    elsewhere: matches!(&error, CommandError::Server(wire) if wire.reason.as_deref() == Some("queue_held")),
                };
                edit.error = Some(match error {
                    CommandError::Uncertain { .. } => "The machine didn’t confirm the edit hold. Save again to hold it before saving.".into(),
                    error => error.to_string(),
                });
                self.sync_edit(cx);
                cx.notify();
                return;
            }
            SaveResult::Dispatched(answer) => answer,
        };
        match answer {
            Ok(receipt) => {
                edit.attempt = None;
                if let Save::Update { text, files, .. } = action {
                    edit.written = true;
                    edit.message.text = text;
                    if let Some(files) = files {
                        edit.message.attachments = files;
                    }
                    edit.input.update(cx, |input, cx| {
                        input.replace_files(
                            files::draft_files(&edit.message.attachments, &self.images),
                            cx,
                        );
                        cx.notify();
                    });
                    self.commit(Save::Release, cx);
                } else if let Save::Send { params, .. } = action {
                    edit.input.update(cx, |input, cx| {
                        let mut normalized = files::draft_files(&params.attachments, &self.images);
                        for (file, previous) in normalized.iter_mut().zip(&input.files) {
                            if file.photo.is_none() {
                                file.photo = previous.photo.clone();
                            }
                        }
                        input.replace_files(normalized, cx);
                        cx.notify();
                    });
                    let held = params.undo_ms.is_some();
                    if held {
                        edit.new_send = Some(super::send::Sent::from(&receipt));
                        edit.saving = true;
                    }
                    if let Some(composer) = self.composer.upgrade() {
                        composer.update(cx, |composer, cx| composer.sent(receipt.command_id, cx));
                    }
                    if held {
                        self.sync_new_send(cx);
                    } else {
                        self.close_edit(cx);
                    }
                } else {
                    self.close_edit(cx);
                }
            }
            Err(CommandError::Uncertain { command_id }) => {
                self.next_recall = None;
                edit.error = Some(
                    if matches!(action, Save::Send { .. }) {
                        "The machine didn’t confirm this message. Send it again to repeat it."
                    } else {
                        "The machine didn’t confirm this save. Save again to repeat it."
                    }
                    .into(),
                );
                edit.attempt = Some((action, command_id));
            }
            Err(CommandError::Server(wire))
                if matches!(action, Save::Release)
                    && matches!(wire.reason.as_deref(), Some("queue_held" | "hold_mismatch")) =>
            {
                self.note = Some(
                    if wire.reason.as_deref() == Some("queue_held") {
                        "Another device is editing a message in this queue."
                    } else {
                        "Another message in this queue is held."
                    }
                    .into(),
                );
                self.close_edit(cx);
            }
            Err(error) => {
                self.next_recall = None;
                edit.attempt = None;
                if let CommandError::Server(wire) = &error {
                    edit.conflict = changed_queued_message(Some(wire));
                    if wire.reason.as_deref() == Some("queue_held") {
                        edit.hold = EditHold::Unheld { elsewhere: true };
                    }
                }
                edit.error = Some(error.to_string());
            }
        }
        self.sync_edit(cx);
        cx.notify();
    }

    pub(super) fn before_recall(
        &mut self,
        text: &str,
        attachments: &[Attachment],
        cx: &mut Context<Self>,
    ) -> BeforeRecall {
        let Some(edit) = self.edit.as_ref().filter(|edit| edit.in_composer) else {
            return BeforeRecall::Now;
        };
        if edit.saving || edit.gone || edit.conflict.is_some() || !self.online(cx) {
            return BeforeRecall::Stays(edit.input.focus_handle(cx));
        }
        let input = edit.input.clone();
        self.next_recall = Some((text.to_owned(), attachments.to_vec()));
        cx.defer(move |cx| input.update(cx, |input, cx| input.send(false, cx)));
        BeforeRecall::AfterSave
    }

    pub(super) fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = &self.edit else { return };
        if edit.saving {
            return;
        }
        self.next_edit = None;
        self.next_recall = None;
        if edit.gone || matches!(edit.hold, EditHold::Unheld { .. }) {
            self.close_edit(cx);
        } else {
            self.commit(Save::Release, cx);
        }
    }

    pub(super) fn conflict(&mut self, newer: bool, cx: &mut Context<Self>) {
        let Some(edit) = &mut self.edit else { return };
        let Some(current) = edit.conflict.take() else {
            return;
        };
        if newer {
            edit.input.update(cx, |input, cx| {
                input.set_text(&current.text, cx);
                input.replace_files(files::draft_files(&current.attachments, &self.images), cx);
                cx.notify();
            });
        }
        edit.message = current;
        edit.error = None;
        edit.attempt = None;
        cx.notify();
    }

    pub(super) fn close_edit(&mut self, cx: &mut Context<Self>) {
        if let Some(edit) = &self.edit
            && edit.written
        {
            let id = edit.message.id.clone();
            self.saved = Some(id.clone());
            self._flash = Some(cx.spawn(async move |queue, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1400))
                    .await;
                let _ = queue.update(cx, |queue, cx| {
                    if queue.saved.as_deref() == Some(&id) {
                        queue.saved = None;
                        cx.notify();
                    }
                });
            }));
        }
        self.edit = None;
        self.forget_if_settled(cx);
        if let Some((message, window)) = self.next_edit.take() {
            self.begin_edit(message, window, cx);
        }
        if let Some((text, attachments)) = self.next_recall.take()
            && let Some(composer) = self.composer.upgrade()
        {
            cx.defer(move |cx| {
                composer.update(cx, |composer, cx| composer.recall(&text, attachments, cx))
            });
        }
        cx.notify();
    }

    pub(super) fn connection_changed(&mut self, cx: &mut Context<Self>) {
        let online = self.online(cx);
        if online != self.was_online {
            self.was_online = online;
            self.epoch += 1;
            self.cancel_drag(cx);
            self.sync_edit(cx);
        }
        cx.notify();
    }

    pub(super) fn leave(&mut self, cx: &mut Context<Self>) {
        self.cancel_drag(cx);
        let Some(edit) = &self.edit else { return };
        self.keep(cx);
        if edit.saving || edit.gone {
            return;
        }
        if self.edit_changed(cx) {
            let input = edit.input.clone();
            cx.defer(move |cx| input.update(cx, |input, cx| input.send(false, cx)));
        } else {
            self.cancel_edit(cx);
        }
    }
}

use super::*;
use gpui::{Task, prelude::*};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::sessions::{
    CommandReceipt, SessionQueueEntryParams, SessionQueueMoveParams, SessionQueueRemoveParams,
    SessionQueueResumeParams, SessionStatus, SessionsQueueForceSteer, SessionsQueueMove,
    SessionsQueueRemove, SessionsQueueResume, SessionsQueueSteer,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Remove(String),
    Discard(Box<QueuedMessage>),
    Steer(String),
    Force(String),
    Resume,
    Move { id: String, before: Option<String> },
}

impl Action {
    pub fn key(&self) -> &str {
        match self {
            Self::Remove(id) | Self::Steer(id) | Self::Force(id) => id,
            Self::Discard(message) => &message.id,
            Self::Resume => "resume",
            Self::Move { .. } => super::drag::MOVE,
        }
    }

    fn run(
        &self,
        queue: &Queue,
        retry: Option<&str>,
        cx: &App,
    ) -> Task<Result<CommandReceipt, CommandError>> {
        let entry = || SessionQueueEntryParams {
            session_id: queue.session_id.clone(),
            queue_id: self.key().into(),
            app: None,
        };
        match self {
            Self::Remove(_) | Self::Discard(_) => match retry {
                Some(id) => queue.machine.retry::<SessionsQueueRemove>(id, cx),
                None => queue.machine.request::<SessionsQueueRemove>(
                    SessionQueueRemoveParams {
                        session_id: queue.session_id.clone(),
                        queue_id: self.key().into(),
                        expected: None,
                        app: None,
                    },
                    cx,
                ),
            },
            Self::Steer(_) => match retry {
                Some(id) => queue.machine.retry::<SessionsQueueSteer>(id, cx),
                None => queue.machine.request::<SessionsQueueSteer>(entry(), cx),
            },
            Self::Force(_) => match retry {
                Some(id) => queue.machine.retry::<SessionsQueueForceSteer>(id, cx),
                None => queue
                    .machine
                    .request::<SessionsQueueForceSteer>(entry(), cx),
            },
            Self::Resume => match retry {
                Some(id) => queue.machine.retry::<SessionsQueueResume>(id, cx),
                None => queue.machine.request::<SessionsQueueResume>(
                    SessionQueueResumeParams {
                        session_id: queue.session_id.clone(),
                        app: None,
                    },
                    cx,
                ),
            },
            Self::Move { id, before } => match retry {
                Some(command) => queue.machine.retry::<SessionsQueueMove>(command, cx),
                None => queue.machine.request::<SessionsQueueMove>(
                    SessionQueueMoveParams {
                        session_id: queue.session_id.clone(),
                        queue_id: id.clone(),
                        before_queue_id: before.clone(),
                        app: None,
                    },
                    cx,
                ),
            },
        }
    }
}

impl Queue {
    pub(super) fn resume_blocked(&self) -> bool {
        self.source.status == SessionStatus::Running || self.source.session.busy
    }

    pub(super) fn resume_tooltip(&self) -> &'static str {
        if self.resume_blocked() {
            "Available once the current turn finishes"
        } else {
            "Send the queued messages again, in order"
        }
    }

    pub(super) fn act(
        &mut self,
        action: Action,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let key = action.key().to_owned();
        if !self.online(cx)
            || self.pending.contains(&key)
            || (matches!(action, Action::Resume) && self.resume_blocked())
        {
            return;
        }
        if self
            .uncertain
            .get(&key)
            .is_some_and(|(held, _)| held != &action)
        {
            return;
        }
        let retry = self.uncertain.get(&key).map(|(_, id)| id.clone());
        if retry.is_none()
            && let Action::Discard(message) = &action
            && !self.prepare_discard(message, cx)
        {
            return;
        }
        let request = action.run(self, retry.as_deref(), cx);
        self.pending.insert(key.clone());
        self.failures.remove(&key);
        if let Action::Force(id) = &action {
            self.forcing.insert(id.clone());
        }
        if let Action::Move { id, before } = &action {
            self.drag.placing = Some(super::drag::Placing {
                id: id.clone(),
                before: before.clone(),
                receipt_revision: None,
            });
        }
        self.keep(cx);
        let queue = cx.entity();
        cx.spawn(async move |_, cx| {
            let answer = request.await;
            let mut refused = None;
            queue.update(cx, |queue, cx| {
                queue.pending.remove(&key);
                match answer {
                    Ok(receipt) => {
                        queue.uncertain.remove(&key);
                        if matches!(action, Action::Move { .. }) {
                            queue.placed_at(receipt.revision);
                        }
                        if let Action::Steer(id) = &action {
                            queue.steering.insert(id.clone());
                            queue.sync_edit(cx);
                        }
                    }
                    Err(CommandError::Uncertain { command_id }) => {
                        if matches!(action, Action::Move { .. }) {
                            queue.drag.placing = None;
                        }
                        queue.uncertain.insert(key.clone(), (action, command_id));
                        queue.failures.insert(key.clone(), "The machine didn’t confirm this action. Retry repeats the same request.".into());
                    }
                    Err(error) if queue.mark_steering_refusal(&key, &error) => {
                        queue.uncertain.remove(&key);
                        queue.forcing.remove(&key);
                        queue.sync_edit(cx);
                    }
                    Err(error) => {
                        queue.uncertain.remove(&key);
                        queue.steering.remove(&key);
                        queue.forcing.remove(&key);
                        if matches!(action, Action::Move { .. }) {
                            queue.drag.placing = None;
                        }
                        refused = Some(error.to_string());
                    }
                }
                queue.forget_if_settled(cx);
                cx.notify();
            });
            if let Some(error) = refused {
                let _ = window.update(cx, |_, window, cx| {
                    drop(window.prompt(gpui::PromptLevel::Critical, &error, None, &["OK"], cx));
                });
            }
        }).detach();
        cx.notify();
    }

    fn mark_steering_refusal(&mut self, id: &str, error: &CommandError) -> bool {
        use minicode_app_client::rules::follow_up::{QueueView, SESSION_BUSY, steering_queued};
        let CommandError::Server(error) = error else {
            return false;
        };
        if error.reason.as_deref() != Some(SESSION_BUSY) {
            return false;
        }
        let ids = self
            .source
            .session
            .queued_messages
            .iter()
            .map(|row| row.id.clone())
            .collect::<Vec<_>>();
        if steering_queued(
            [id],
            &QueueView {
                ids: &ids,
                running: self.source.session.busy,
                paused: self.source.session.queue_status
                    == Some(minicode_connection::minicode_protocol::sessions::QueueStatus::Paused),
            },
        )
        .is_empty()
        {
            return false;
        }
        self.steering.insert(id.to_owned());
        true
    }

    fn prepare_discard(&mut self, message: &QueuedMessage, cx: &mut Context<Self>) -> bool {
        let Some(composer) = self.composer.upgrade() else {
            return false;
        };
        let files = files::draft_files(&message.attachments, &self.images);
        let copied = composer.update(cx, |composer, cx| {
            if composer.is_empty(cx) {
                composer.set_text(&message.text, cx);
                composer.replace_files(files, cx);
                cx.notify();
                false
            } else if !message.text.is_empty() {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(message.text.clone()));
                true
            } else {
                false
            }
        });
        if copied {
            self.note = Some("Discarded. Its text is on the clipboard.".into());
        }
        true
    }
}

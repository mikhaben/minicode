use super::*;
use crate::settings::archives::{AfterRead, ArchiveOp, OpKey, OpState};
use minicode_app_client::rules::machine_status::LinkState;
use minicode_connection::link::CommandError;

const SESSION_WORKING: &str = "session_working";

impl SettingsSession {
    fn set_operation(&self, key: OpKey, state: Option<OpState>, cx: &mut Context<Self>) {
        self.archives.update(cx, |archives, cx| {
            match state {
                Some(state) => archives.operations.insert(key, state),
                None => archives.operations.remove(&key),
            };
            cx.notify();
        });
    }

    fn archive_call<R: 'static>(
        &self,
        key: OpKey,
        task: Task<Result<R, CommandError>>,
        cx: &mut Context<Self>,
    ) {
        self.set_operation(key.clone(), Some(OpState::Pending), cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _updated = this.update(cx, |this, cx| {
                let state = match result {
                    Ok(_) => None,
                    Err(CommandError::Uncertain { command_id }) => {
                        Some(OpState::Uncertain(command_id))
                    }
                    Err(CommandError::Server(wire))
                        if wire.reason.as_deref() == Some(SESSION_WORKING) =>
                    {
                        None
                    }
                    Err(error) => Some(OpState::Failed(error.to_string())),
                };
                this.set_operation(key, state, cx);
            });
        })
        .detach();
    }

    fn busy(&self, key: &OpKey, cx: &gpui::App) -> bool {
        matches!(
            self.archives.read(cx).operations.get(key),
            Some(OpState::Pending | OpState::Uncertain(_))
        )
    }

    pub(super) fn restore_archived(&self, chat: ArchivedChat, cx: &mut Context<Self>) {
        let key = OpKey::of(&chat, ArchiveOp::Restore);
        if self.busy(&key, cx) {
            return;
        }
        let params = SessionUpdateParams {
            project_id: chat.project_id,
            session_id: chat.session_id,
            title: None,
            archived: Some(false),
            stop_working: None,
            linked_work_item: None,
            fallback_models: None,
            attributes: Default::default(),
            expected_revision: None,
            app: None,
        };
        let task = self
            .machines
            .read(cx)
            .request::<SessionsUpdate>(&chat.machine, params, cx);
        self.archive_call(key, task, cx);
    }

    pub(super) fn delete_archived(&self, chat: ArchivedChat, cx: &mut Context<Self>) {
        let key = OpKey::of(&chat, ArchiveOp::Delete);
        if self.busy(&key, cx) {
            return;
        }
        let task = self.machines.read(cx).request::<SessionsDelete>(
            &chat.machine,
            SessionDeleteParams {
                project_id: chat.project_id,
                session_id: chat.session_id,
                app: None,
            },
            cx,
        );
        self.archive_call(key, task, cx);
    }

    pub(super) fn retry_archived(&self, key: OpKey, command_id: String, cx: &mut Context<Self>) {
        let machines = self.machines.read(cx);
        match key.op {
            ArchiveOp::Restore => {
                let task = machines.retry::<SessionsUpdate>(&key.machine, command_id, cx);
                self.archive_call(key, task, cx);
            }
            ArchiveOp::Delete => {
                let task = machines.retry::<SessionsDelete>(&key.machine, command_id, cx);
                self.archive_call(key, task, cx);
            }
        }
    }

    pub(super) fn save_archive_after(&mut self, days: Option<u32>, cx: &mut Context<Self>) {
        let stored = self
            .machine_settings
            .values()
            .daemon
            .sessions_auto_archive_days_minibot;
        let after = &self.archives.read(cx).after;
        if !after.online
            || after.saving.is_some()
            || after.read != AfterRead::Ready
            || days == stored
        {
            return;
        }
        self.archives.update(cx, |archives, cx| {
            archives.after.saving = Some(days);
            archives.after.save_error = None;
            cx.notify();
        });
        let task = self.machines.read(cx).request::<SettingsSet>(
            &self.machine,
            SettingsSetParams {
                key: SettingKey::SessionsAutoArchiveDaysMinibot,
                value: serde_json::json!(days),
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _updated = this.update(cx, |this, cx| {
                let error = match result {
                    Ok(result) => {
                        this.machine_settings.accept(result.saved, result.revision);
                        this.apply_machine_settings(cx);
                        None
                    }
                    Err(error) => Some(error.to_string()),
                };
                this.archives.update(cx, |archives, cx| {
                    archives.after.saving = None;
                    archives.after.save_error = error;
                    cx.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn archive_after_read(&self, read: AfterRead, cx: &mut Context<Self>) {
        self.archives.update(cx, |archives, cx| {
            if archives.after.read != read {
                archives.after.read = read;
                cx.notify();
            }
        });
    }

    pub(super) fn sync_archive_online(&self, cx: &mut Context<Self>) {
        let online = self
            .machines
            .read(cx)
            .status(&self.machine)
            .is_some_and(|status| status.link_state() == LinkState::Open);
        self.archives.update(cx, |archives, cx| {
            if archives.after.online != online {
                archives.after.online = online;
                cx.notify();
            }
        });
    }
}

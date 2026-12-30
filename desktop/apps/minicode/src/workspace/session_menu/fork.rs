use gpui::{App, Context, Window};
use minicode_app_client::rules::backend_labels::fork_refusal_message;
use minicode_app_client::rules::paths::path_key;
use minicode_app_client::rules::skills::has_native_commands;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::sessions::{
    ApprovalBlock, Block, SessionForkParams, SessionStatus, SessionsFork, ToolApproval, ToolBlock,
};
use minicode_ui::HugeIcon;
use minicode_ui::menu::MenuItem;

use crate::scope::{Scope, unscoped};
use crate::workspace::Workspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ForkState {
    Hidden,
    Disabled,
    Ready,
}

fn live_needs_input(session: &minicode_connection::minicode_protocol::sessions::Session) -> bool {
    session.pending_question.is_some()
        || session
            .native_agents
            .iter()
            .any(|agent| !agent.interactions.is_empty())
        || session.blocks.iter().any(|block| {
            matches!(
                &**block,
                Block::Approval(ApprovalBlock { decided: None, .. })
                    | Block::Tool(ToolBlock {
                        approval: Some(ToolApproval { decided: None, .. }),
                        ..
                    })
            )
        })
}

fn fork_error_text(error: &CommandError) -> String {
    let reason = match error {
        CommandError::Server(wire) => wire.reason.as_deref(),
        _ => None,
    };
    match fork_refusal_message(reason) {
        Some(worded) => worded.to_owned(),
        None => format!("Could not fork this chat. {error}"),
    }
}

impl Workspace {
    pub(crate) fn fork_state(&self, id: &str, cx: &App) -> ForkState {
        if let Some((view, _)) = self.views.get(id)
            && let Some(host) = view.read(cx).live().value()
        {
            let session = &host.session;
            let has_sent = session
                .blocks
                .iter()
                .any(|block| matches!(&**block, Block::User(user) if !user.draft));
            if !has_sent || session.inbox_ask.is_some() {
                return ForkState::Hidden;
            }
            let running = host.status == SessionStatus::Running || session.busy;
            let sending = session
                .sending
                .iter()
                .any(|message| message.refused.is_none());
            return if running || live_needs_input(session) || sending {
                ForkState::Disabled
            } else {
                ForkState::Ready
            };
        }
        let Some(row) = self.summary_of(id) else {
            return ForkState::Hidden;
        };
        if row.draft && row.latest_turn.is_none() && !row.sending {
            return ForkState::Hidden;
        }
        if row.status == SessionStatus::Running || row.needs_input || row.sending {
            ForkState::Disabled
        } else {
            ForkState::Ready
        }
    }

    pub(crate) fn can_fork_active_session(&self, cx: &App) -> bool {
        let Some(active) = self.decks.active_session() else {
            return false;
        };
        if self.new_sessions.contains_key(active) {
            return false;
        }
        self.fork_state(active, cx) == ForkState::Ready
    }

    pub(super) fn fork_menu_item(&self, clicked: &str, cx: &mut Context<Self>) -> Option<MenuItem> {
        let state = self.fork_state(clicked, cx);
        if state == ForkState::Hidden {
            return None;
        }
        Some(
            self.session_item(
                "Fork chat",
                |workspace, ids, window, cx| {
                    if let Some(id) = ids.first() {
                        workspace.fork_session(id, window, cx);
                    }
                },
                cx,
            )
            .icon(HugeIcon::GitBranch)
            .disabled(state == ForkState::Disabled),
        )
    }

    pub fn fork_active_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self.decks.active_session().map(str::to_owned) else {
            return;
        };
        if self.new_sessions.contains_key(&active) {
            return;
        }
        self.fork_session(&active, window, cx);
    }

    pub fn fork_session(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((machine, _, raw)) = self.target_of(id) else {
            return;
        };
        let (env, _) = unscoped(id);
        let row = self.summary_of(id);
        let source_cwd = row.as_ref().map(|row| row.cwd.clone());
        let source_harness = row.as_ref().map(|row| row.harness);
        let request = machine.request::<SessionsFork>(
            SessionForkParams {
                session_id: raw,
                app: None,
            },
            cx,
        );
        cx.spawn_in(window, async move |workspace, cx| {
            let outcome = request.await;
            let _ = workspace.update_in(cx, |workspace, window, cx| match outcome {
                Ok(receipt) => {
                    let scoped = Scope { env }.id(&receipt.session_id);
                    if !workspace.views.contains_key(&scoped)
                        && workspace.summary_of(&scoped).is_none()
                    {
                        let project = source_cwd.as_deref().and_then(|cwd| {
                            let (env, _) = unscoped(&scoped);
                            workspace
                                .picker_projects(env.as_deref())
                                .into_iter()
                                .find(|project| path_key(&project.path) == path_key(cwd))
                        });
                        let native = source_harness.is_some_and(|h| has_native_commands(&h));
                        let _ = workspace.mount_view(&scoped, machine, project, native, window, cx);
                    }
                    workspace.decks.open_agent(&scoped);
                    workspace.show_active(window, cx);
                }
                Err(error) => {
                    workspace.report(fork_error_text(&error));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::live_needs_input;
    use minicode_connection::minicode_protocol::sessions::{
        NativeAgent, NativeAvailability, NativeControlProfile, NativeInteraction,
        NativeInteractionKind, RequestId, Session,
    };

    #[test]
    fn live_needs_input_detects_pending_native_agent_interactions() {
        let mut session: Session = serde_json::from_value(serde_json::json!({
            "id": "s1",
            "harness": "claude",
            "model": "claude:sonnet-5",
            "modelSettings": {},
            "runtimeMode": "supervised",
            "title": "Chat",
            "cwd": "/tmp"
        }))
        .expect("synthetic session");
        assert!(!live_needs_input(&session));
        session.native_agents.push(NativeAgent {
            id: "na-1".into(),
            parent_agent_id: None,
            source_call_ids: Vec::new(),
            name: "Worker".into(),
            agent_type: None,
            model: None,
            effort: None,
            profile: NativeControlProfile::StopOnly,
            availability: NativeAvailability::Addressable,
            execution: None,
            interactions: vec![NativeInteraction {
                request_id: RequestId("req-1".into()),
                kind: NativeInteractionKind::Approval,
                title: "Run tests".into(),
                command: None,
                questions: Vec::new(),
                execution_id: "exec-1".into(),
            }],
            last_operation: None,
        });
        assert!(live_needs_input(&session));
    }
}

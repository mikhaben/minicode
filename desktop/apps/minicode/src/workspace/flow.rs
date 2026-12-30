use std::collections::HashMap;
#[path = "../notices/workspace_flow.rs"]
mod notice_tests;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Entity, TestAppContext, VisualTestContext};
use minicode_app_client::rules::composer_action::ComposerPrimaryAction;
use minicode_connection::link::CommandError;
use minicode_connection::link::ConnectInfoSource;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::Method;
use minicode_connection::minicode_protocol::history::{
    FoldersTopic, FoldersTopicParams, SessionFolder,
};
use minicode_connection::minicode_protocol::sessions::{
    ApprovalDecision, Block, HostSession, SessionStatus, TurnState,
};

use minicode_app_client::rules::machine_status::ConnectionState;

use super::Workspace;
use crate::device::{self, DeviceSettings};
use crate::machine::Machine;
use crate::rail::{self, Item, RailKey};
use crate::scope::{MachineScope, unscoped};
use crate::session_view::{Delivery, SessionView};
use crate::support::flow::{Sent, observed};
use minicode_app_client::rules::appearance::Paint;
use minicode_app_client::rules::requests::{ApprovalRequest, TurnRequest};
use minicode_app_client::rules::session_turns::{ReplyPart, Turn};
use minicode_ui::code_block::CodePath;
use minicode_ui::request_actions::RequestActionsEvent;

const WAIT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(10);

type Answer<T> = Arc<Mutex<Option<Result<T, CommandError>>>>;

struct Flow<'a> {
    workspace: Entity<Workspace>,
    cx: &'a mut VisualTestContext,
    sent: Arc<Sent>,
    data: tempfile::TempDir,
}

fn start<'a>(
    cx: &'a mut TestAppContext,
    handle: tokio::runtime::Handle,
    source: Arc<dyn ConnectInfoSource>,
) -> Flow<'a> {
    let data = tempfile::tempdir().expect("a temporary data root");
    start_in(cx, handle, source, data)
}

fn start_in<'a>(
    cx: &'a mut TestAppContext,
    handle: tokio::runtime::Handle,
    source: Arc<dyn ConnectInfoSource>,
    data: tempfile::TempDir,
) -> Flow<'a> {
    cx.executor().allow_parking();
    let (options, sent) = observed(crate::app::client_options());
    let mut settings = DeviceSettings::load(data.path());
    settings
        .set(device::UNDO_SEND, "false")
        .expect("the flow sends without the undo window");
    cx.update(crate::app::install_app_hooks);
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let machines = cx.new(|_| Machines::new(handle, options));
        let machine = Machine::local(machines, source, cx);
        Workspace::new(Some(machine), settings, None, None, false, cx)
    });
    Flow {
        workspace,
        cx,
        sent,
        data,
    }
}

fn open_view(workspace: &Workspace) -> &Entity<SessionView> {
    workspace.open.as_ref().expect("an open session")
}

fn live_value<'a>(workspace: &'a Workspace, cx: &'a App) -> Option<&'a HostSession> {
    open_view(workspace).read(cx).live().value()
}

fn primary(workspace: &Workspace, cx: &App) -> ComposerPrimaryAction {
    open_view(workspace)
        .read(cx)
        .composer()
        .read(cx)
        .primary_action(cx)
}

fn assistant_texts(value: &HostSession) -> Vec<String> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match block.as_ref() {
            Block::Assistant(block) => Some(block.text.clone()),
            _ => None,
        })
        .collect()
}

fn failed_turns(workspace: &Workspace, cx: &App) -> Option<(String, Vec<(String, String)>)> {
    let view = workspace.open.as_ref()?.read(cx);
    let value = view.live().value()?;
    let failed = value
        .session
        .blocks
        .iter()
        .filter_map(|block| match block.as_ref() {
            Block::User(block) => block.turn.as_ref(),
            _ => None,
        })
        .filter(|turn| turn.state == TurnState::Failed)
        .map(|turn| (turn.run_id.clone(), turn.error.clone().unwrap_or_default()))
        .collect();
    Some((view.key().session_id.clone(), failed))
}

fn user_texts(value: &HostSession) -> Vec<String> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match block.as_ref() {
            Block::User(block) => Some(block.text.clone()),
            _ => None,
        })
        .collect()
}

fn dock_text(workspace: &Workspace, cx: &App) -> Option<String> {
    let terminals = workspace.terminals().read(cx);
    let dock = terminals.dock()?;
    let pane = terminals.pane(&dock.pane.active_file_id)?;
    let emulator = pane.read(cx).view().read(cx).emulator();
    Some(
        (0..emulator.rows())
            .map(|row| emulator.row_text(row))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

impl Flow<'_> {
    fn until<T>(&mut self, label: &str, mut probe: impl FnMut(&Workspace, &App) -> Option<T>) -> T {
        self.until_flow(label, |flow| {
            flow.workspace
                .read_with(flow.cx, |workspace, cx| probe(workspace, cx))
        })
    }

    fn until_flow<T>(&mut self, label: &str, mut probe: impl FnMut(&mut Self) -> Option<T>) -> T {
        let started = Instant::now();
        let mut already_failed = HashMap::<String, Vec<(String, String)>>::new();
        loop {
            self.cx.run_until_parked();
            let failed = self.workspace.read_with(self.cx, |workspace, cx| {
                let (session, failed) = failed_turns(workspace, cx)?;
                let known = already_failed
                    .entry(session)
                    .or_insert_with(|| failed.clone());
                failed.into_iter().find(|turn| !known.contains(turn))
            });
            if let Some((_, error)) = failed {
                panic!("{label} cannot happen: a turn of the open session failed: {error}");
            }
            if let Some(found) = probe(self) {
                eprintln!("flow: {label} after {:?}", started.elapsed());
                return found;
            }
            if started.elapsed() > WAIT {
                let (problems, connection, open) =
                    self.workspace.read_with(self.cx, |workspace, cx| {
                        let open = workspace.open.as_ref().map(|view| {
                            let view = view.read(cx);
                            let live = view
                                .live()
                                .value()
                                .map(|value| (value.status, value.session.blocks.len()));
                            format!("live {live:?}, outgoing {:?}", view.outgoing())
                        });
                        (
                            workspace.problems.clone(),
                            format!("{:?}", workspace.shown_connection),
                            open,
                        )
                    });
                panic!(
                    "{label} did not happen within {WAIT:?}; connection {connection:?}, problems {problems:?}, open session {open:?}"
                );
            }
            std::thread::sleep(POLL);
        }
    }

    fn until_asked(&mut self) {
        self.until_flow("a prompt is asked", |flow| {
            flow.cx.has_pending_prompt().then_some(())
        });
    }

    fn until_sent(&mut self, needle: &str, times: usize) {
        let sent = self.sent.clone();
        self.until(
            &format!("{times} frames carrying {needle:?} are sent"),
            |_, _| {
                (sent
                    .frames
                    .lock()
                    .expect("sent frames")
                    .iter()
                    .filter(|frame| frame.contains(needle))
                    .count()
                    >= times)
                    .then_some(())
            },
        );
    }

    fn open(&mut self, session_id: &str) {
        let wanted = session_id.to_owned();
        self.until(
            &format!("session {session_id} is listed"),
            |workspace, _| {
                (workspace.sessions.is_loaded()
                    && workspace.link_open()
                    && workspace.sessions.rows().any(|row| row.id == wanted))
                .then_some(())
            },
        );
        self.workspace.update_in(self.cx, |workspace, window, cx| {
            workspace.open_id(session_id, window, cx)
        });
        self.until(
            &format!("session {session_id}'s snapshot arrives"),
            |workspace, cx| live_value(workspace, cx).map(|_| ()),
        );
    }

    fn open_beside(&mut self, session_id: &str) {
        let wanted = session_id.to_owned();
        let row = self.until(
            &format!("session {session_id} is listed"),
            |workspace, _| {
                if !workspace.sessions.is_loaded() || !workspace.link_open() {
                    return None;
                }
                workspace
                    .sessions
                    .rows()
                    .find(|row| row.id == wanted)
                    .cloned()
            },
        );
        let separate = gpui::Modifiers {
            alt: true,
            ..Default::default()
        };
        self.workspace.update_in(self.cx, |workspace, window, cx| {
            workspace.open_clicked(&row, separate, window, cx)
        });
        self.until(
            &format!("session {session_id}'s snapshot arrives"),
            |workspace, cx| {
                live_value(workspace, cx)
                    .filter(|_| workspace.decks.active_session() == Some(wanted.as_str()))
                    .map(|_| ())
            },
        );
    }

    fn first_idle(&mut self) -> String {
        self.until("an idle session is listed", |workspace, _| {
            if !workspace.sessions.is_loaded() {
                return None;
            }
            workspace
                .sessions
                .rows()
                .find(|row| row.status == SessionStatus::Idle && !row.needs_input && !row.archived)
                .map(|row| row.id.clone())
        })
    }

    fn view(&mut self) -> Entity<SessionView> {
        self.workspace
            .read_with(self.cx, |workspace, _| open_view(workspace).clone())
    }

    fn send(&mut self, text: &str) {
        self.send_with(text, false);
    }

    fn send_with(&mut self, text: &str, opposite: bool) {
        let composer = self
            .view()
            .read_with(self.cx, |view, _| view.composer().clone());
        composer.update(self.cx, |composer, cx| {
            composer.type_and_send(text, opposite, cx)
        });
    }

    fn until_sent_as(&mut self, method: &str, text: &str) {
        self.until_sent_with(&format!("\"method\":\"{method}\""), &[text]);
    }

    fn until_sent_with(&mut self, kind: &str, needles: &[&str]) {
        let sent = self.sent.clone();
        self.until(
            &format!("a {kind} frame carrying {needles:?} is sent"),
            |_, _| {
                sent.frames
                    .lock()
                    .expect("sent frames")
                    .iter()
                    .any(|frame| {
                        frame.contains(kind) && needles.iter().all(|needle| frame.contains(needle))
                    })
                    .then_some(())
            },
        );
    }

    fn stop(&mut self) {
        let composer = self
            .view()
            .read_with(self.cx, |view, _| view.composer().clone());
        composer.update(self.cx, |composer, cx| composer.stop(cx));
    }

    fn approval(&mut self) -> ApprovalRequest {
        self.until("an approval is pending", |workspace, cx| {
            let view = open_view(workspace).read(cx);
            view.request_actions()
                .iter()
                .find_map(|actions| match actions.read(cx).request() {
                    TurnRequest::Approval(approval) => Some(approval.clone()),
                    TurnRequest::Question { .. } => None,
                })
        })
    }

    fn allow(&mut self, approval: ApprovalRequest) {
        let actions = self.view().read_with(self.cx, |view, cx| {
            view.request_actions()
                .into_iter()
                .find(|actions| {
                    matches!(actions.read(cx).request(),
                        TurnRequest::Approval(shown) if shown.request_id == approval.request_id)
                })
                .expect("the approval's actions")
        });
        actions.update(self.cx, |_, cx| {
            cx.emit(RequestActionsEvent::Approve(ApprovalDecision::Allow))
        });
    }

    fn until_action(&mut self, label: &str, action: ComposerPrimaryAction) {
        self.until(label, |workspace, cx| {
            (primary(workspace, cx) == action).then_some(())
        });
    }

    fn uncertain(&mut self) -> u64 {
        self.until("the send is uncertain", |workspace, cx| {
            open_view(workspace)
                .read(cx)
                .outgoing()
                .iter()
                .find(|item| matches!(item.delivery, Delivery::Uncertain { .. }))
                .map(|item| item.local)
        })
    }

    fn retry(&mut self, local: u64) {
        self.view()
            .update(self.cx, |view, cx| view.retry(local, cx));
        self.until("the retried send is delivered", |workspace, cx| {
            open_view(workspace)
                .read(cx)
                .outgoing()
                .is_empty()
                .then_some(())
        });
    }

    fn call<M: Method>(&mut self, params: M::Params) -> M::Result
    where
        M::Result: Send,
    {
        self.call_on::<M>(None, params)
    }

    fn call_on<M: Method>(&mut self, env: Option<&str>, params: M::Params) -> M::Result
    where
        M::Result: Send,
    {
        let answer: Answer<M::Result> = Arc::default();
        let slot = answer.clone();
        let request = self.workspace.read_with(self.cx, |workspace, cx| {
            workspace
                .machine_of(env)
                .unwrap_or_else(|| panic!("a machine for {env:?}"))
                .request::<M>(params, cx)
        });
        self.cx
            .spawn(async move |_| {
                let result = request.await;
                *slot.lock().expect("answer slot") = Some(result);
            })
            .detach();
        let answered = self.until(&format!("{} answers", M::NAME), |_, _| {
            answer.lock().expect("answer slot").take()
        });
        answered.unwrap_or_else(|error| panic!("{}: {error}", M::NAME))
    }

    fn daemon_folders(&mut self, project_id: &str) -> Vec<SessionFolder> {
        let answer: Arc<Mutex<Option<Vec<SessionFolder>>>> = Arc::default();
        let slot = answer.clone();
        let (env, raw) = unscoped(project_id);
        let params = FoldersTopicParams {
            project_id: raw,
            app: None,
        };
        let mut subscription = self
            .workspace
            .read_with(self.cx, |workspace, cx| {
                workspace
                    .machine_of(env.as_deref())
                    .expect("the folder's machine")
                    .subscribe::<FoldersTopic>(params, cx)
            })
            .expect("a folders subscription");
        self.cx
            .spawn(async move |_| {
                if let Some(Ok(Step::Snapshot { data, .. })) = subscription.next().await {
                    *slot.lock().expect("folders slot") = Some(data.folders);
                }
            })
            .detach();
        self.until("the daemon's folders arrive", |_, _| {
            answer.lock().expect("folders slot").take()
        })
    }

    fn folder_header(&mut self, folder_id: &str) -> (String, String, String) {
        self.folder_header_on("/", folder_id)
    }

    fn folder_header_on(
        &mut self,
        place_prefix: &str,
        folder_id: &str,
    ) -> (String, String, String) {
        let wanted = folder_id.to_owned();
        let prefix = place_prefix.to_owned();
        self.until(
            &format!("folder {folder_id} is listed"),
            move |workspace, _| {
                workspace
                    .rail_items
                    .iter()
                    .find_map(|item| match (&item.key, &item.item) {
                        (
                            RailKey::Header(key),
                            Item::Header {
                                kind:
                                    rail::SectionKind::Folder {
                                        project, folder_id, ..
                                    },
                                ..
                            },
                        ) if *folder_id == wanted && project.starts_with(&prefix) => {
                            let owner = workspace.sessions.folder(project, folder_id)?;
                            Some((key.clone(), project.clone(), owner.project_id.clone()))
                        }
                        _ => None,
                    })
            },
        )
    }

    fn problems(&mut self) -> Vec<String> {
        self.workspace
            .read_with(self.cx, |workspace, _| workspace.problems.clone())
    }
}

mod launch_outcomes;
mod menu;
mod new_chat;
mod startup;
mod startup_isolation;
mod window_owners;
mod windows;

mod mock;

mod wire;

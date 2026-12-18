use minicode_kernel::LogCause;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use minicode_kernel::SessionId;
use minicode_protocol::notifications::NotificationKind;
use minicode_protocol::sessions::{Block, HostSession, RequestId};
use minicode_protocol::settings::NotificationCategory;
use minicode_sessions::api::{self, SessionsApi};

use super::service::{NewNotification, NotificationService};
use super::text::{SessionEvent, session_text};

pub(crate) struct InputWatcher {
    service: NotificationService,
    sessions: SessionsApi,
    notified: HashMap<String, HashSet<String>>,
}

impl InputWatcher {
    pub(crate) fn new(service: NotificationService, sessions: SessionsApi) -> InputWatcher {
        InputWatcher {
            service,
            sessions,
            notified: HashMap::new(),
        }
    }

    pub(crate) async fn run(
        mut self,
        mut desktops: watch::Receiver<usize>,
        rescan: Arc<Notify>,
        stop: CancellationToken,
    ) {
        let mut events = self.sessions.events();
        let mut attached = *desktops.borrow_and_update();
        let mut counting = true;
        self.scan().await;
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                () = rescan.notified() => self.scan().await,
                changed = desktops.changed(), if counting => {
                    if changed.is_err() {
                        counting = false;
                        continue;
                    }
                    let now = *desktops.borrow_and_update();
                    if now > attached
                        && let Err(error) = self.service.prune().await
                    {
                        warn("prune", &error);
                    }
                    attached = now;
                }
                event = events.recv() => match event {
                    Ok(api::SessionEvent::Changed { session_id, .. }) => {
                        if self.service.producing() {
                            self.check(&session_id).await;
                        }
                    }
                    Ok(_) => {}
                    Err(RecvError::Lagged(_)) => self.scan().await,
                    Err(RecvError::Closed) => return,
                },
            }
        }
    }

    async fn scan(&mut self) {
        if !self.service.producing() {
            return;
        }
        let waiting = self.sessions.waiting_sessions_any_app().await;
        let waiting = match waiting {
            Ok(waiting) => waiting,
            Err(error) => {
                warn("list_waiting", &error);
                return;
            }
        };
        let keep: HashSet<&String> = waiting.iter().collect();
        self.notified.retain(|session, _| keep.contains(session));
        for session in &waiting {
            self.check(&SessionId(session.clone())).await;
        }
    }

    async fn check(&mut self, id: &SessionId) {
        let summary = match self.sessions.summary_any_app(id).await {
            Ok(Some(summary)) => summary,
            Ok(None) => {
                self.notified.remove(&id.0);
                return;
            }
            Err(error) => {
                warn("read_session", &error);
                return;
            }
        };
        let project = match summary.needs_input {
            true => self.service.project_for(&summary.cwd),
            false => None,
        };
        let Some(project) = project else {
            self.notified.remove(&id.0);
            return;
        };
        let host = match self.sessions.session_any_app(id).await {
            Ok(Some(host)) => host,
            Ok(None) => {
                self.notified.remove(&id.0);
                return;
            }
            Err(error) => {
                warn("read_session", &error);
                return;
            }
        };
        let pending = match host.session.inbox_ask {
            Some(_) => Vec::new(),
            None => pending_inputs(&host),
        };
        if pending.is_empty() {
            self.notified.remove(&id.0);
            return;
        }
        let notified = self.notified.entry(id.0.clone()).or_default();
        notified.retain(|key| pending.iter().any(|input| &input.key == key));
        for input in pending {
            if !notified.insert(input.key.clone()) {
                continue;
            }
            match self.service.exists(&input.key).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => {
                    notified.remove(&input.key);
                    warn("look_up", &error);
                    continue;
                }
            }
            let (kind, event) = match input.kind {
                InputKind::Approval => (
                    NotificationKind::Approval,
                    SessionEvent::Approval(&input.request),
                ),
                InputKind::Question => (
                    NotificationKind::Question,
                    SessionEvent::Question(&input.request),
                ),
            };
            let product = self.service.product(host.session.harness);
            let text = session_text(&host.session, &product, event);
            let new = NewNotification {
                id: Some(input.key.clone()),
                kind,
                session_id: Some(id.clone()),
                project_id: Some(project.clone()),
                category: NotificationCategory::AgentInput,
                title: text.title,
                body: Some(text.body),
                occurred_at: Some(host.updated_at),
                app: Some(host.app),
            };
            if let Err(error) = self.service.notify(new).await {
                notified.remove(&input.key);
                warn("store", &error);
            }
            break;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputKind {
    Approval,
    Question,
}

impl InputKind {
    fn as_str(self) -> &'static str {
        match self {
            InputKind::Approval => "approval",
            InputKind::Question => "question",
        }
    }
}

struct PendingInput {
    key: String,
    kind: InputKind,
    request: RequestId,
}

pub fn pending_keys(host: &HostSession) -> Vec<String> {
    pending_inputs(host)
        .into_iter()
        .map(|input| input.key)
        .collect()
}

fn pending_inputs(host: &HostSession) -> Vec<PendingInput> {
    let session = &host.session;
    let run = host.run_id.as_deref().unwrap_or_default();
    let mut pending: Vec<PendingInput> = Vec::new();
    let mut push = |kind: InputKind, request: &RequestId| {
        let key = format!("input:{}:{run}:{}:{}", session.id, kind.as_str(), request.0);
        if !pending.iter().any(|input| input.key == key) {
            pending.push(PendingInput {
                key,
                kind,
                request: request.clone(),
            });
        }
    };
    for block in &session.blocks {
        match &**block {
            Block::Tool(tool) => {
                if let Some(approval) = &tool.approval
                    && approval.decided.is_none()
                {
                    push(InputKind::Approval, &approval.request_id);
                }
            }
            Block::Approval(approval) if approval.decided.is_none() => {
                push(InputKind::Approval, &approval.request_id);
            }
            _ => {}
        }
    }
    if let Some(question) = &session.pending_question {
        push(InputKind::Question, &question.request_id);
    }
    pending
}

fn warn(op: &'static str, error: &dyn LogCause) {
    tracing::warn!(
        event = "notifications.input",
        subsystem = "notifications",
        outcome = "error",
        op,
        error_kind = %error.cause(),
    );
}

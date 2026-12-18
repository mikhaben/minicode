use std::collections::HashSet;

use minicode_app_client::rules::requests::plan_cancel;
use minicode_app_client::rules::stop_all::{
    ComposerStopScope, StopRow, StopSession, composer_stop_scope, descendants_of, stop_all_message,
};
use minicode_protocol::agent::{ActiveSession, WatchRelation, WatchedSession};
use minicode_protocol::sessions::{HostSession, SessionCancelParams, SessionStatus};

pub const STOP_TITLE: &str = "Stop all work?";
pub const STOP_ACTION: &str = "Stop all";
pub const STOP_ERROR_TITLE: &str = "Backend session";

#[derive(Clone, Debug, PartialEq)]
struct Feed<T> {
    value: Option<T>,
    live: bool,
}

impl<T> Default for Feed<T> {
    fn default() -> Self {
        Feed {
            value: None,
            live: false,
        }
    }
}

impl<T> Feed<T> {
    fn set(&mut self, value: T) {
        self.value = Some(value);
        self.live = true;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandKind {
    Pending,
    Accepted,
    Refused,
    Uncertain,
}

impl CommandKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CommandKind::Pending => "pending",
            CommandKind::Accepted => "accepted",
            CommandKind::Refused => "refused",
            CommandKind::Uncertain => "uncertain",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StopCommand {
    pub kind: CommandKind,
    pub command_id: String,
    pub params: SessionCancelParams,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StopDispatch {
    pub command_id: String,
    pub params: SessionCancelParams,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundStopState {
    pub scope: ComposerStopScope,
    pub ready: bool,
    pub confirmable: bool,
    pub body: Option<String>,
    pub command: Option<CommandKind>,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct BackgroundStop {
    session_id: String,
    session: Feed<HostSession>,
    session_missing: bool,
    agents: Feed<Vec<WatchedSession>>,
    active: Feed<Vec<ActiveSession>>,
    projects: Option<Vec<String>>,
    machine_open: bool,
    listening: bool,
    active_error: Option<String>,
    command: Option<StopCommand>,
}

impl BackgroundStop {
    pub fn new(session_id: impl Into<String>, machine_open: bool) -> BackgroundStop {
        BackgroundStop {
            session_id: session_id.into(),
            session: Feed::default(),
            session_missing: false,
            agents: Feed::default(),
            active: Feed::default(),
            projects: None,
            machine_open,
            listening: machine_open,
            active_error: None,
            command: None,
        }
    }

    pub fn projects(&mut self, ids: Vec<String>) {
        self.projects = Some(ids);
    }

    pub fn session(&mut self, value: HostSession) {
        if !self.session_missing {
            self.session.set(value);
        }
    }

    pub fn session_missing(&mut self) {
        self.session_missing = true;
        self.session = Feed::default();
    }

    pub fn agents(&mut self, sessions: Vec<WatchedSession>) {
        if !self.session_missing {
            self.agents.set(sessions);
        }
    }

    pub fn active(&mut self, sessions: Vec<ActiveSession>) {
        self.active_error = None;
        self.active.set(sessions);
    }

    pub fn active_ended(&mut self, reason: &str) {
        if reason == "environment_offline" {
            self.listening = false;
        }
        self.active_error = Some(format!("Active agents unavailable: {reason}"));
        self.active.live = false;
    }

    pub fn machine(&mut self, open: bool) {
        if !open || !self.listening {
            self.active.live = false;
        }
        self.machine_open = open;
        self.listening = open;
    }

    pub fn command(&self) -> Option<&StopCommand> {
        self.command.as_ref()
    }

    fn locked(&self) -> bool {
        self.command.as_ref().is_some_and(|command| {
            matches!(command.kind, CommandKind::Pending | CommandKind::Uncertain)
        })
    }

    fn ready(&self) -> bool {
        !self.session_missing
            && self.machine_open
            && self.session.live
            && self.agents.live
            && self.active.live
            && self.projects.is_some()
    }

    fn scope(&self) -> ComposerStopScope {
        let Some(value) = self
            .session
            .value
            .as_ref()
            .filter(|value| value.session.id == self.session_id)
        else {
            return ComposerStopScope::None;
        };
        let mut projects: HashSet<&str> =
            self.projects.iter().flatten().map(String::as_str).collect();
        projects.insert(value.project_id.as_str());
        let resolved = |row: &StopRow| projects.contains(row.row.project_id.as_str());
        let direct: Vec<StopRow> = self
            .agents
            .value
            .iter()
            .flatten()
            .filter(|item| item.relation == WatchRelation::Child)
            .filter_map(|item| {
                item.row.as_ref().map(|row| StopRow {
                    id: &item.session_id,
                    row,
                })
            })
            .filter(resolved)
            .collect();
        let known: HashSet<&str> = std::iter::once(self.session_id.as_str())
            .chain(direct.iter().map(|row| row.id))
            .collect();
        let feed: Vec<StopRow> = self
            .active
            .value
            .iter()
            .flatten()
            .filter(|agent| !known.contains(agent.id.as_str()))
            .map(|agent| StopRow {
                id: &agent.id,
                row: &agent.row,
            })
            .filter(resolved)
            .collect();
        let rows: Vec<StopRow> = direct.iter().chain(&feed).copied().collect();
        let deeper = descendants_of(&rows, &self.session_id)
            .into_iter()
            .filter(|row| !known.contains(row.id));
        let mut seen = HashSet::new();
        let below: Vec<StopRow> = direct
            .iter()
            .copied()
            .chain(deeper)
            .filter(|row| seen.insert(row.id))
            .collect();
        composer_stop_scope(
            StopSession {
                harness: value.session.harness.as_str(),
                background_tasks: &value.session.background_tasks,
                background_agents: value.session.background_agents,
                busy: value.status == SessionStatus::Running || value.session.busy,
            },
            &below,
        )
    }

    pub fn state(&self) -> BackgroundStopState {
        let scope = self.scope();
        let ready = self.ready();
        let (confirmable, body) = match &scope {
            ComposerStopScope::IdleAll(work) => (
                ready && !self.locked() && work.agents.len() + work.commands.len() > 0,
                Some(stop_all_message(work)),
            ),
            _ => (false, None),
        };
        BackgroundStopState {
            scope,
            ready,
            confirmable,
            body,
            command: self.command.as_ref().map(|command| command.kind),
            error: self.active_error.clone(),
        }
    }

    pub fn confirm(&mut self, command_id: impl FnOnce() -> String) -> Option<StopDispatch> {
        if !self.state().confirmable {
            return None;
        }
        let params = plan_cancel(self.session.value.as_ref()?, true)?;
        let command = StopCommand {
            kind: CommandKind::Pending,
            command_id: command_id(),
            params,
        };
        let dispatch = StopDispatch {
            command_id: command.command_id.clone(),
            params: command.params.clone(),
        };
        self.command = Some(command);
        Some(dispatch)
    }

    pub fn retry(&mut self) -> Option<StopDispatch> {
        if !self.ready() {
            return None;
        }
        let command = self
            .command
            .as_mut()
            .filter(|command| command.kind == CommandKind::Uncertain)?;
        command.kind = CommandKind::Pending;
        Some(StopDispatch {
            command_id: command.command_id.clone(),
            params: command.params.clone(),
        })
    }

    pub fn settle(&mut self, command_id: &str, kind: CommandKind) -> bool {
        let Some(command) = self.command.as_mut().filter(|command| {
            command.kind == CommandKind::Pending && command.command_id == command_id
        }) else {
            return false;
        };
        command.kind = kind;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn session(tasks: &[&str]) -> HostSession {
        serde_json::from_value(json!({
            "projectId": "p", "app": "minibot", "revision": 1, "createdAt": 0, "updatedAt": 0, "status": "idle",
            "session": { "id": "root", "title": "Mini", "cwd": "/synthetic", "harness": "claude", "model": "claude:opus",
                "modelSettings": {}, "runtimeMode": "supervised", "blocks": [], "backgroundTasks": tasks }
        }))
        .expect("a synthetic session")
    }

    fn ready() -> BackgroundStop {
        let mut stop = BackgroundStop::new("root", true);
        stop.projects(vec!["p".into()]);
        stop.session(session(&["pnpm dev"]));
        stop.agents(Vec::new());
        stop.active(Vec::new());
        stop
    }

    #[test]
    fn a_late_answer_to_a_timed_out_stop_after_its_retry_was_accepted_publishes_nothing() {
        let mut stop = ready();
        let sent = stop.confirm(|| "c1".into()).expect("a stop");
        assert!(stop.settle(&sent.command_id, CommandKind::Uncertain));
        let again = stop.retry().expect("a retry");
        assert_eq!(again, sent);
        assert!(stop.settle(&again.command_id, CommandKind::Accepted));
        assert!(!stop.settle(&sent.command_id, CommandKind::Accepted));
        assert_eq!(stop.retry(), None);
        assert_eq!(stop.state().command, Some(CommandKind::Accepted));
    }

    #[test]
    fn a_pending_stop_cannot_be_confirmed_again() {
        let mut stop = ready();
        assert!(stop.confirm(|| "c1".into()).is_some());
        assert_eq!(stop.confirm(|| "c2".into()), None);
        assert!(!stop.state().confirmable);
    }
}

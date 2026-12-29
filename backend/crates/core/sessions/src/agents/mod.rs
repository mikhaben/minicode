pub mod grants;
pub mod interactions;
pub mod reports;

use std::path::PathBuf;

use minicode_protocol::sessions::{AgentModeSetting, Session};
use minicode_protocol::{AppId, HarnessId};
use minicode_transcript::agent_app::{EnvironmentBlock, format_environment};

pub const AGENT_CLI: &str = "minicode-cli";

const BACKGROUND_WAKE_COMMAND: &str = "background-wake:";

pub(crate) fn background_wake_command() -> minicode_kernel::CommandId {
    minicode_kernel::CommandId(format!("{BACKGROUND_WAKE_COMMAND}{}", uuid::Uuid::new_v4()))
}

pub fn is_background_wake_command(id: &str) -> bool {
    id.starts_with(BACKGROUND_WAKE_COMMAND)
}

pub const MAX_AGENT_DEPTH: u32 = 3;

pub(crate) const MAX_LIVE_CHILDREN: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentMode {
    Operator,
    Orchestrate,
    Own,
}

impl AgentMode {
    pub fn of(setting: Option<AgentModeSetting>) -> Option<AgentMode> {
        match setting {
            Some(AgentModeSetting::Operator) => Some(AgentMode::Operator),
            Some(AgentModeSetting::Orchestrate) | None => Some(AgentMode::Orchestrate),
            Some(AgentModeSetting::Off | AgentModeSetting::Unknown) => None,
        }
    }

    pub fn grant(setting: Option<AgentModeSetting>) -> Option<AgentMode> {
        match setting {
            Some(AgentModeSetting::Off) => Some(AgentMode::Own),
            setting => AgentMode::of(setting),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            AgentMode::Operator => "operator",
            AgentMode::Orchestrate => "orchestrate",
            AgentMode::Own => "own",
        }
    }

    pub fn setting(self) -> AgentModeSetting {
        match self {
            AgentMode::Operator => AgentModeSetting::Operator,
            AgentMode::Orchestrate => AgentModeSetting::Orchestrate,
            AgentMode::Own => AgentModeSetting::Off,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreationKind {
    Attached,
    Tab,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCreation {
    pub creator_id: String,
    pub creator_harness: HarnessId,
    pub kind: CreationKind,
    pub depth: u32,
    pub may_orchestrate: bool,
    pub reports_at_creation: bool,
}

impl NewCreation {
    pub fn row(&self, session_id: &str) -> AgentCreation {
        AgentCreation {
            session_id: session_id.to_owned(),
            creator_id: self.creator_id.clone(),
            creator_harness: self.creator_harness,
            parent_id: (self.kind == CreationKind::Attached).then(|| self.creator_id.clone()),
            kind: self.kind,
            depth: self.depth,
            may_orchestrate: self.may_orchestrate,
            reports_at_creation: self.reports_at_creation,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCreation {
    pub session_id: String,
    pub creator_id: String,
    pub creator_harness: HarnessId,
    pub parent_id: Option<String>,
    pub kind: CreationKind,
    pub depth: u32,
    pub may_orchestrate: bool,
    pub reports_at_creation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCli {
    pub path: PathBuf,
    pub bin_dir: PathBuf,
    pub target: PathBuf,
}

impl AgentCli {
    pub fn link(bin_dir: PathBuf, daemon_exe: PathBuf) -> AgentCli {
        AgentCli {
            path: bin_dir.join(AGENT_CLI),
            bin_dir,
            target: daemon_exe,
        }
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        minicode_platform::fs::ensure_private_dir(&self.bin_dir)?;
        minicode_platform::fs::link_atomic(&self.path, &self.target)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentEndpoint {
    pub socket: PathBuf,
    pub cli: AgentCli,
}

pub(crate) fn app_instructions(
    session: &Session,
    app: AppId,
    mode: Option<AgentModeSetting>,
) -> String {
    format_environment(&EnvironmentBlock {
        session_id: &session.id,
        parent: session.parent_session_id.as_deref(),
        cli: AgentMode::grant(mode).is_some(),
        parent_wakes: app == AppId::MINICODE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_session_orchestrates_unless_set_otherwise() {
        assert_eq!(AgentMode::of(None), Some(AgentMode::Orchestrate));
        assert_eq!(
            AgentMode::of(Some(AgentModeSetting::Operator)),
            Some(AgentMode::Operator)
        );
        assert_eq!(AgentMode::of(Some(AgentModeSetting::Off)), None);
        assert_eq!(AgentMode::of(Some(AgentModeSetting::Unknown)), None);
        assert_eq!(
            AgentMode::grant(Some(AgentModeSetting::Off)),
            Some(AgentMode::Own)
        );
        assert_eq!(AgentMode::grant(None), Some(AgentMode::Orchestrate));
        assert_eq!(AgentMode::grant(Some(AgentModeSetting::Unknown)), None);
    }

    #[test]
    fn the_instructions_never_change_during_a_sessions_life() {
        let mut session: Session = serde_json::from_value(serde_json::json!({
            "id": "s1", "harness": "claude", "model": "claude:sonnet-5", "modelSettings": {},
            "runtimeMode": "supervised", "title": "First", "cwd": "/work/app", "blocks": [],
            "parentSessionId": "p1",
        }))
        .unwrap();
        let first = app_instructions(&session, AppId::MINICODE, None);
        session.title = "Renamed".into();
        session.cwd = "/work/app-worktree".into();
        assert_eq!(app_instructions(&session, AppId::MINICODE, None), first);
        for mode in [AgentModeSetting::Operator, AgentModeSetting::Off] {
            assert_eq!(
                app_instructions(&session, AppId::MINICODE, Some(mode)),
                first
            );
        }
        assert!(first.contains("Session p1 started you."), "{first}");
        assert!(first.contains("wakes an idle parent"), "{first}");
        let minibot = app_instructions(&session, AppId::new("minibot"), None);
        assert!(!minibot.contains("wakes an idle parent"), "{minibot}");
    }

    #[test]
    fn the_cli_link_follows_the_daemon_and_comes_back() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("old-minicode-host");
        let daemon = root.path().join("minicode-host");
        let cli = AgentCli::link(root.path().join("agent-cli"), daemon.clone());
        AgentCli::link(cli.bin_dir.clone(), old).ensure().unwrap();
        cli.ensure().unwrap();
        assert_eq!(std::fs::read_link(&cli.path).unwrap(), daemon);
        std::fs::remove_file(&cli.path).unwrap();
        cli.ensure().unwrap();
        assert_eq!(std::fs::read_link(&cli.path).unwrap(), daemon);
        let names: Vec<_> = std::fs::read_dir(&cli.bin_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, [AGENT_CLI]);
    }
}

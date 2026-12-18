use serde::Deserialize;

use crate::{HostError, Namespace};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    NotInstalled,
    Stopped,
    Starting,
    Running,
    Failed,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::NotInstalled => "not_installed",
            State::Stopped => "stopped",
            State::Starting => "starting",
            State::Running => "running",
            State::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BootPhase {
    OpeningStore,
    StartingModules,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    Same,
    Newer,
    Older,
    Unordered,
}

impl Order {
    pub fn as_str(self) -> &'static str {
        match self {
            Order::Same => "same",
            Order::Newer => "newer",
            Order::Older => "older",
            Order::Unordered => "unordered",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Installed,
    RolledBack,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fault {
    #[serde(default)]
    pub reason: String,
    pub message: String,
    pub at: Option<i64>,
    pub build: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stamp {
    pub committed_at: i64,
    pub commit: String,
    pub dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledBuild {
    pub build_id: String,
    pub version: String,
    pub protocol: u32,
    pub stamp: Option<Stamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningBuild {
    pub build_id: String,
    pub protocol: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateBuild {
    pub build_id: String,
    pub version: String,
    pub protocol: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub build: CandidateBuild,
    pub order: Order,
    pub protocol_differs: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastInstall {
    pub build_id: String,
    pub at: i64,
    pub outcome: Outcome,
    pub reason: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatus {
    pub namespace: Namespace,
    pub state: State,
    pub installed: bool,
    pub loaded: Option<bool>,
    pub stop_requested: bool,
    pub pid: Option<u32>,
    pub phase: Option<BootPhase>,
    pub overdue: Option<bool>,
    pub fault: Option<Fault>,
    pub damage: Option<String>,
    pub installed_build: Option<InstalledBuild>,
    pub running_build: Option<RunningBuild>,
    pub running_work: Option<u32>,
    pub last_good_build_id: Option<String>,
    pub last_install: Option<LastInstall>,
    pub candidate: Option<Candidate>,
    pub candidate_error: Option<String>,
    #[serde(default)]
    pub notes: Vec<String>,
}

impl ServiceStatus {
    pub fn parse(bytes: &[u8]) -> Result<Self, HostError> {
        serde_json::from_slice(bytes).map_err(|error| {
            HostError::new("unavailable", format!("Invalid service status: {error}"))
        })
    }

    pub fn order(&self) -> Option<Order> {
        self.candidate.as_ref().map(|candidate| candidate.order)
    }

    pub fn update_failed(&self) -> Option<&LastInstall> {
        let candidate = self.candidate.as_ref()?;
        self.last_install
            .as_ref()
            .filter(|last| last.outcome != Outcome::Installed)
            .filter(|last| last.build_id == candidate.build.build_id)
    }

    pub fn update_ready(&self) -> bool {
        self.order() == Some(Order::Newer) && self.running_work.is_some_and(|work| work > 0)
    }

    pub fn fault_message(&self) -> Option<&str> {
        self.fault.as_ref().map(|fault| fault.message.as_str())
    }

    pub fn keep_candidate_of(&mut self, earlier: &ServiceStatus) {
        if self.candidate.is_none() && self.candidate_error.is_none() {
            self.candidate = earlier.candidate.clone();
            self.candidate_error = earlier.candidate_error.clone();
        }
    }
}

use std::path::{Path, PathBuf};

use serde::Serialize;

use super::control::boot_overdue;
use super::order::standing_of;
use super::outcome::{self, LastInstall};
use super::{ServiceError, service_host};
use crate::daemon::cli::Place;
use crate::daemon::endpoint::{self, BootPhase, DataDir};
use crate::daemon::fault;
use crate::daemon::lifecycle::{self, CONNECT_WITHIN, generation_of, held};
use crate::daemon::payload::{self, Damage};
use minicode_client::{EndpointRecord, Step};
use minicode_kernel::build_order::Standing;
use minicode_platform::fs::FileLock;
use minicode_platform::payload::{Stamp, VersionFile, read_payload};
use minicode_platform::service::ServiceHost;
use minicode_protocol::backend::{BackendStatusTopic, NoParams};
use minicode_protocol::{Namespace, PROTOCOL_GENERATION};

pub(crate) struct StatusOptions {
    pub place: Place,
    pub candidate: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    NotInstalled,
    Stopped,
    Starting,
    Running,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StatusFault {
    pub reason: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstalledBuild {
    pub build_id: String,
    pub version: String,
    pub protocol: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stamp: Option<Stamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunningBuild {
    pub build_id: String,
    pub protocol: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CandidateBuild {
    pub build_id: String,
    pub version: String,
    pub protocol: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Candidate {
    pub build: CandidateBuild,
    pub order: &'static str,
    pub protocol_differs: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServiceStatus {
    pub namespace: Namespace,
    pub state: State,
    pub installed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loaded: Option<bool>,
    pub stop_requested: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<BootPhase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overdue: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fault: Option<StatusFault>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damage: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_build: Option<InstalledBuild>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_build: Option<RunningBuild>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_work: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_good_build_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_install: Option<LastInstall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate: Option<Candidate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_error: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

enum Daemon {
    Serving(EndpointRecord),
    Booting(Option<u32>),
}

pub(crate) async fn status(o: StatusOptions) -> Result<ServiceStatus, ServiceError> {
    let host = match o.place.namespace {
        Namespace::Dev => None,
        Namespace::Prod => Some(service_host()?),
    };
    Ok(status_of(&o.place, host.as_ref(), o.candidate.as_deref()).await)
}

pub(crate) async fn status_of(
    place: &Place,
    host: Option<&ServiceHost>,
    candidate: Option<&Path>,
) -> ServiceStatus {
    let data = &place.data;
    let mut notes = Vec::new();
    let loaded = match host {
        Some(host) => host
            .loaded()
            .await
            .map_err(|error| notes.push(error.message))
            .ok(),
        None => None,
    };
    let (installed_version, damage) = match payload::active(data) {
        Ok(active) => (active.map(|active| active.build), None),
        Err(Damage(damage)) => (payload::installed_build(data), Some(damage)),
    };
    let launcher = data.launcher().is_file();
    let tree = data.check_tree();
    let mut fault = None;
    let daemon = match tree {
        Ok(()) => match held(&data.lock()) {
            Ok(true) => Some(observe(data)),
            Ok(false) => None,
            Err(error) => {
                notes.push(error.to_string());
                None
            }
        },
        Err(error) => {
            match error.fault() {
                Some(refused) => {
                    fault = Some(StatusFault {
                        reason: refused.reason.to_owned(),
                        message: refused.message,
                        at: None,
                        build: None,
                    });
                }
                None => notes.push(error.to_string()),
            }
            None
        }
    };
    if fault.is_none()
        && let Some(recorded) = fault::read(data.root())
    {
        fault = Some(StatusFault {
            reason: recorded.reason,
            message: recorded.message,
            at: Some(recorded.at),
            build: Some(recorded.build),
        });
    }
    let stop_requested = lifecycle::stop_requested(data);
    let installed = launcher && installed_version.is_some() && damage.is_none();
    let (state, pid, boot, serving) = match daemon {
        Some(Daemon::Serving(record)) => (State::Running, Some(record.pid), None, Some(record)),
        Some(Daemon::Booting(pid)) => {
            let boot = endpoint::read_boot(data).filter(|boot| Some(boot.pid) == pid);
            (State::Starting, pid, boot, None)
        }
        None if !installed || damage.is_some() => (State::NotInstalled, None, None, None),
        None if stop_requested => (State::Stopped, None, None, None),
        None if fault.is_some() => (State::Failed, None, None, None),
        None => (State::Stopped, None, None, None),
    };
    let running_work = match &serving {
        Some(record) if generation_of(record) == PROTOCOL_GENERATION => running_work(data).await,
        _ => None,
    };
    let (candidate, candidate_error) = match candidate {
        Some(root) => {
            match describe_candidate(root, installed_version.as_ref(), serving.as_ref()) {
                Ok(candidate) => (Some(candidate), None),
                Err(error) => (None, Some(error)),
            }
        }
        None => (None, None),
    };
    ServiceStatus {
        namespace: place.namespace,
        state,
        installed,
        loaded,
        stop_requested,
        pid,
        phase: boot.as_ref().map(|boot| boot.phase),
        overdue: boot
            .as_ref()
            .map(|boot| boot_overdue(boot, minicode_kernel::now_ms())),
        fault,
        damage,
        installed_build: installed_version.map(|build| InstalledBuild {
            build_id: build.build_id,
            version: build.version,
            protocol: build.protocol,
            stamp: build.stamp,
        }),
        running_build: serving.as_ref().map(|record| RunningBuild {
            build_id: record.build.clone(),
            protocol: generation_of(record),
        }),
        running_work,
        last_good_build_id: payload::last_good_build(data),
        last_install: outcome::read(data),
        candidate,
        candidate_error,
        notes,
    }
}

fn observe(data: &DataDir) -> Daemon {
    let holder = FileLock::holder(&data.lock());
    match endpoint::read(data) {
        Some(record) if holder.is_none_or(|pid| pid == record.pid) => Daemon::Serving(record),
        _ => Daemon::Booting(holder),
    }
}

async fn running_work(data: &DataDir) -> Option<u32> {
    let asked = async {
        let client = lifecycle::connect_once(data, "service status").await.ok()?;
        let mut status = client
            .subscribe::<BackendStatusTopic>(NoParams {}, None)
            .await
            .ok()?;
        match status.next().await? {
            Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => Some(data.running.total),
            _ => None,
        }
    };
    tokio::time::timeout(CONNECT_WITHIN, asked)
        .await
        .ok()
        .flatten()
}

fn describe_candidate(
    root: &Path,
    installed: Option<&VersionFile>,
    serving: Option<&EndpointRecord>,
) -> Result<Candidate, String> {
    let payload = read_payload(root)
        .map_err(|error| error.message)?
        .ok_or_else(|| format!("{} holds no payload", root.display()))?;
    let order = match installed {
        Some(installed) => standing_of(&payload.version, installed),
        None => Standing::Newer,
    };
    let reference = serving
        .map(generation_of)
        .or(installed.map(|installed| installed.protocol));
    let version = payload.version;
    Ok(Candidate {
        protocol_differs: reference.is_some_and(|protocol| protocol != version.protocol),
        order: order.as_str(),
        build: CandidateBuild {
            build_id: version.build_id,
            version: version.version,
            protocol: version.protocol,
        },
    })
}

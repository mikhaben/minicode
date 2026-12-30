use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_agents::machines::{
    MachineProblemInput, build_problems, filter_jobs_for_session, ssh_command, value_or_unknown,
};
use minicode_agents::{AgentCaller, AgentMachines};
use minicode_client::{RawRequest, RawStep, RawSubscribe};
use minicode_jobs::JobsService;
use minicode_kernel::Clock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_monitor::MonitorModule;
use minicode_protocol::backend::{BackendStatus, BackendStatusTopic, MachineStorage};
use minicode_protocol::jobs::{Job, JobBatteryState, JobRole, JobsActiveState, JobsActiveTopic};
use minicode_protocol::monitor::{MachineStats, MonitorStatsTopic};
use minicode_protocol::remote::{Machine, MachineConnection};
use minicode_protocol::remote_agents::{RemoteAgentStatusResult, RemoteAgentsStatus};
use minicode_protocol::{AppId, Method, Topic};
use minicode_remote::setup::{ConnectedLink, RemoteService};
use minicode_remote_agents::RemoteAgentsService;
use minicode_runtime::WorkFence;
use minicode_runtime::backend::BootInfo;
use minicode_runtime::storage::Storage;
use minicode_sessions::api::SessionsApi;
use serde_json::{Value, json};

const SAMPLE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone)]
struct CachedStatus {
    observed_at: i64,
    stats: Option<MachineStats>,
    storage: Option<MachineStorage>,
    jobs: Option<JobsActiveState>,
    remote_agents: Option<RemoteAgentStatusResult>,
    running_work: Option<u32>,
    version: Option<String>,
}

pub(crate) struct DaemonMachines {
    boot: Arc<BootInfo>,
    monitor: Arc<MonitorModule>,
    remote: RemoteService,
    jobs: Arc<JobsService>,
    remote_agents: Arc<RemoteAgentsService>,
    sessions: SessionsApi,
    storage: Storage,
    fence: WorkFence,
    clock: Clock,
    cache: Mutex<HashMap<String, CachedStatus>>,
}

impl DaemonMachines {
    #[allow(
        clippy::too_many_arguments,
        reason = "machine status aggregates existing daemon services"
    )]
    pub(crate) fn new(
        boot: Arc<BootInfo>,
        monitor: Arc<MonitorModule>,
        remote: RemoteService,
        jobs: Arc<JobsService>,
        remote_agents: Arc<RemoteAgentsService>,
        sessions: SessionsApi,
        storage: Storage,
        fence: WorkFence,
        clock: Clock,
    ) -> DaemonMachines {
        DaemonMachines {
            boot,
            monitor,
            remote,
            jobs,
            remote_agents,
            sessions,
            storage,
            fence,
            clock,
            cache: Mutex::new(HashMap::new()),
        }
    }

    fn saved_machines(&self) -> Result<Vec<Machine>, BackendError> {
        super::saved_machines(&self.remote)
    }

    async fn allowed_sessions(&self, caller: &AgentCaller) -> BTreeSet<String> {
        let mut allowed = BTreeSet::new();
        allowed.insert(caller.session.0.clone());
        if let Ok(subtree) = self.sessions.subtree(&caller.session.0).await {
            allowed.extend(subtree);
        }
        allowed
    }

    async fn read_local_stats(&self) -> Option<MachineStats> {
        let mut rx = self.monitor.subscribe();
        let current = rx.borrow().data.to_value();
        if let Ok(stats) = serde_json::from_value::<MachineStats>(current) {
            return Some(stats);
        }
        let waited = tokio::time::timeout(SAMPLE_TIMEOUT, rx.changed()).await;
        if waited.ok().and_then(Result::ok).is_some() {
            let value = rx.borrow().data.to_value();
            serde_json::from_value::<MachineStats>(value).ok()
        } else {
            None
        }
    }

    async fn local_status(&self, caller: &AgentCaller) -> Result<Value, BackendError> {
        let stats = self.read_local_stats().await;
        let storage = self.storage.current();
        let jobs = self.jobs.active_state(caller.app).await.ok();
        let remote_agents = self.remote_agents.local_status().await.ok();
        let running_work = self.fence.running().await.ok().map(|counts| counts.total());
        let battery = minicode_platform::power::battery();
        let allowed = self.allowed_sessions(caller).await;
        let problems = build_problems(&MachineProblemInput {
            local: true,
            connection: MachineConnection::Connected,
            storage: storage.as_ref(),
            stats: stats.as_ref(),
            jobs: jobs.as_ref(),
        });
        let jobs_view = jobs.as_ref().map(|state| {
            let local_running: Vec<Job> = state
                .running
                .iter()
                .filter(|job| job.role != JobRole::Origin)
                .cloned()
                .collect();
            let local_queued: Vec<Job> = state
                .queued
                .iter()
                .filter(|job| job.role != JobRole::Origin)
                .cloned()
                .collect();
            let (own_running, other_running) = filter_jobs_for_session(&local_running, &allowed);
            let (own_queued, other_queued) = filter_jobs_for_session(&local_queued, &allowed);
            json!({
                "slots": state.slots,
                "paused": state.paused,
                "acceptRemote": state.accept_remote,
                "running": own_running,
                "queued": own_queued,
                "otherRunningCount": other_running + state.other_apps_running,
                "otherQueuedCount": other_queued + state.other_apps_queued,
                "batteryBlocked": state.battery_blocked,
                "updateReserved": state.update_reserved,
            })
        });
        Ok(json!({
            "local": true,
            "name": minicode_platform::host_name(),
            "environmentId": self.boot.environment_id().unwrap_or_default(),
            "connection": "connected",
            "version": env!("CARGO_PKG_VERSION"),
            "system": format!("{} · {}", std::env::consts::OS, std::env::consts::ARCH),
            "sshCommand": Value::Null,
            "stale": false,
            "ageMs": 0,
            "cpu": value_or_unknown(stats.as_ref().map(|s| &s.cpu)),
            "memory": value_or_unknown(stats.as_ref().map(|s| &s.memory)),
            "disk": value_or_unknown(stats.as_ref().and_then(|s| s.disk.as_ref())),
            "storage": value_or_unknown(storage),
            "gpus": value_or_unknown(stats.as_ref().map(|s| &s.gpus)),
            "battery": match battery {
                Ok(Some(b)) => json!({ "percent": b.percent, "charging": b.charging }),
                Ok(None) => json!("none"),
                Err(_) => json!("unknown"),
            },
            "runningWork": value_or_unknown(running_work),
            "jobs": value_or_unknown(jobs_view),
            "readyHarnesses": value_or_unknown(remote_agents.as_ref().map(|s| &s.ready_harnesses)),
            "remoteAgents": value_or_unknown(remote_agents.as_ref().map(|s| json!({
                "acceptRemote": s.accept_remote,
                "limit": s.limit,
                "activeCount": s.active_count,
                "activeChildren": s.active_children,
            }))),
            "problems": problems,
        }))
    }

    async fn read_remote_topic<T: serde::de::DeserializeOwned>(
        link: &ConnectedLink,
        topic: &str,
        params: Value,
    ) -> Option<T> {
        let mut sub = tokio::time::timeout(
            SAMPLE_TIMEOUT,
            link.client.subscribe_raw(RawSubscribe {
                topic: topic.to_owned(),
                params,
                cursor: None,
                env: None,
            }),
        )
        .await
        .ok()?
        .ok()?;
        let step = tokio::time::timeout(SAMPLE_TIMEOUT, sub.next())
            .await
            .ok()??;
        match step {
            RawStep::Snapshot { data, .. } | RawStep::Event { data, .. } => {
                match serde_json::from_value::<T>(data) {
                    Ok(parsed) => Some(parsed),
                    Err(error) => {
                        tracing::warn!(
                            event = "machines.remote_topic_decode",
                            subsystem = "machines",
                            topic,
                            "cannot decode remote topic snapshot: {error}"
                        );
                        None
                    }
                }
            }
            _ => None,
        }
    }

    async fn remote_status(
        &self,
        caller: &AgentCaller,
        machine: &Machine,
    ) -> Result<Value, BackendError> {
        let allowed = self.allowed_sessions(caller).await;
        let now = self.clock.now_ms();
        let connected = self
            .remote
            .connected_links()
            .into_iter()
            .find(|link| link.environment_id == machine.environment_id);
        let (stats, storage, jobs, remote_agents, running_work, version, stale, age_ms) =
            if let Some(link) = connected {
                let stats = Self::read_remote_topic::<MachineStats>(
                    &link,
                    MonitorStatsTopic::NAME,
                    json!({}),
                )
                .await;
                let backend = Self::read_remote_topic::<BackendStatus>(
                    &link,
                    BackendStatusTopic::NAME,
                    json!({}),
                )
                .await;
                let jobs = Self::read_remote_topic::<JobsActiveState>(
                    &link,
                    JobsActiveTopic::NAME,
                    json!({ "app": caller.app }),
                )
                .await;
                let remote_agents = match tokio::time::timeout(
                    SAMPLE_TIMEOUT,
                    link.client.request(RawRequest {
                        method: RemoteAgentsStatus::NAME.to_owned(),
                        params: json!({ "app": caller.app }),
                        command_id: None,
                        env: None,
                    }),
                )
                .await
                {
                    Ok(Ok(val)) => match serde_json::from_value::<RemoteAgentStatusResult>(val) {
                        Ok(parsed) => Some(parsed),
                        Err(error) => {
                            tracing::warn!(
                                event = "machines.remote_agents_decode",
                                subsystem = "machines",
                                "cannot decode remoteAgents.status: {error}"
                            );
                            None
                        }
                    },
                    _ => None,
                };
                let storage = backend.as_ref().and_then(|status| status.storage);
                let running_work = backend.as_ref().map(|status| status.running.total);
                let version = machine.version.clone();
                let cached = CachedStatus {
                    observed_at: now,
                    stats: stats.clone(),
                    storage,
                    jobs: jobs.clone(),
                    remote_agents: remote_agents.clone(),
                    running_work,
                    version: version.clone(),
                };
                self.cache
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(machine.environment_id.clone(), cached);
                (
                    stats,
                    storage,
                    jobs,
                    remote_agents,
                    running_work,
                    version,
                    false,
                    Some(0_i64),
                )
            } else {
                let cached = self
                    .cache
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&machine.environment_id)
                    .cloned();
                match cached {
                    Some(cached) => (
                        cached.stats,
                        cached.storage,
                        cached.jobs,
                        cached.remote_agents,
                        cached.running_work,
                        cached.version.or_else(|| machine.version.clone()),
                        true,
                        Some(now.saturating_sub(cached.observed_at)),
                    ),
                    None => (
                        None,
                        None,
                        None,
                        None,
                        None,
                        machine.version.clone(),
                        true,
                        None,
                    ),
                }
            };
        let problems = build_problems(&MachineProblemInput {
            local: false,
            connection: machine.connection,
            storage: storage.as_ref(),
            stats: stats.as_ref(),
            jobs: jobs.as_ref(),
        });
        let jobs_view = jobs.as_ref().map(|state| {
            let local_running: Vec<Job> = state
                .running
                .iter()
                .filter(|job| job.role != JobRole::Origin)
                .cloned()
                .collect();
            let local_queued: Vec<Job> = state
                .queued
                .iter()
                .filter(|job| job.role != JobRole::Origin)
                .cloned()
                .collect();
            let (own_running, other_running) = filter_jobs_for_session(&local_running, &allowed);
            let (own_queued, other_queued) = filter_jobs_for_session(&local_queued, &allowed);
            json!({
                "slots": state.slots,
                "paused": state.paused,
                "acceptRemote": state.accept_remote,
                "running": own_running,
                "queued": own_queued,
                "otherRunningCount": other_running + state.other_apps_running,
                "otherQueuedCount": other_queued + state.other_apps_queued,
                "batteryBlocked": state.battery_blocked,
                "updateReserved": state.update_reserved,
            })
        });
        let project_allowed = match self.sessions.summary_any_app(&caller.session).await {
            Ok(Some(summary)) if !summary.project_id.is_empty() => self
                .jobs
                .store()
                .allowed_machines(&summary.project_id)
                .await
                .ok()
                .map(|envs| envs.iter().any(|env| env == &machine.environment_id)),
            _ => None,
        };
        let remote_battery = match jobs.as_ref().map(|state| &state.battery) {
            Some(JobBatteryState::Reading { percent, charging }) => {
                json!({ "percent": percent, "charging": charging })
            }
            Some(JobBatteryState::None) => json!("none"),
            Some(JobBatteryState::Unknown) | None => json!("unknown"),
        };
        Ok(json!({
            "local": false,
            "id": machine.id,
            "name": machine.name,
            "environmentId": machine.environment_id,
            "connection": machine.connection,
            "version": value_or_unknown(version),
            "system": machine.target,
            "sshCommand": ssh_command(&machine.ssh),
            "stale": stale,
            "ageMs": value_or_unknown(age_ms),
            "acceptRemote": value_or_unknown(jobs.as_ref().map(|s| s.accept_remote)),
            "projectAllowed": value_or_unknown(project_allowed),
            "cpu": value_or_unknown(stats.as_ref().map(|s| &s.cpu)),
            "memory": value_or_unknown(stats.as_ref().map(|s| &s.memory)),
            "disk": value_or_unknown(stats.as_ref().and_then(|s| s.disk.as_ref())),
            "storage": value_or_unknown(storage),
            "gpus": value_or_unknown(stats.as_ref().map(|s| &s.gpus)),
            "battery": remote_battery,
            "runningWork": value_or_unknown(running_work),
            "jobs": value_or_unknown(jobs_view),
            "readyHarnesses": value_or_unknown(remote_agents.as_ref().map(|s| &s.ready_harnesses)),
            "remoteAgents": value_or_unknown(remote_agents.as_ref().map(|s| json!({
                "acceptRemote": s.accept_remote,
                "limit": s.limit,
                "activeCount": s.active_count,
                "activeChildren": s.active_children,
            }))),
            "problems": problems,
        }))
    }
}

impl AgentMachines for DaemonMachines {
    fn list<'a>(&'a self, caller: &'a AgentCaller) -> BoxFuture<'a, Result<Value, BackendError>> {
        async move {
            let local_jobs = self.jobs.active_state(caller.app).await.ok();
            let mut entries = vec![json!({
                "local": true,
                "id": "local",
                "name": minicode_platform::host_name(),
                "environmentId": self.boot.environment_id().unwrap_or_default(),
                "connection": "connected",
                "sshCommand": Value::Null,
                "version": env!("CARGO_PKG_VERSION"),
                "slots": value_or_unknown(local_jobs.as_ref().map(|s| s.slots)),
                "runningCount": value_or_unknown(local_jobs.as_ref().map(|s| {
                    s.running.iter().filter(|j| j.role != JobRole::Origin).count() as u32
                        + s.other_apps_running
                })),
                "queuedCount": value_or_unknown(local_jobs.as_ref().map(|s| {
                    s.queued.iter().filter(|j| j.role != JobRole::Origin).count() as u32
                        + s.other_apps_queued
                })),
                "acceptRemote": value_or_unknown(local_jobs.as_ref().map(|s| s.accept_remote)),
            })];
            let connected_links = self.remote.connected_links();
            for machine in self.saved_machines()? {
                let link = connected_links
                    .iter()
                    .find(|link| link.environment_id == machine.environment_id);
                let remote_jobs = match link {
                    Some(link) => {
                        Self::read_remote_topic::<JobsActiveState>(
                            link,
                            JobsActiveTopic::NAME,
                            json!({ "app": AppId::MINICODE }),
                        )
                        .await
                    }
                    None => None,
                };
                entries.push(json!({
                    "local": false,
                    "id": machine.id,
                    "name": machine.name,
                    "environmentId": machine.environment_id,
                    "connection": machine.connection,
                    "sshCommand": ssh_command(&machine.ssh),
                    "version": value_or_unknown(machine.version.clone()),
                    "slots": value_or_unknown(remote_jobs.as_ref().map(|s| s.slots)),
                    "runningCount": value_or_unknown(remote_jobs.as_ref().map(|s| {
                        s.running.iter().filter(|j| j.role != JobRole::Origin).count() as u32
                            + s.other_apps_running
                    })),
                    "queuedCount": value_or_unknown(remote_jobs.as_ref().map(|s| {
                        s.queued.iter().filter(|j| j.role != JobRole::Origin).count() as u32
                            + s.other_apps_queued
                    })),
                    "acceptRemote": value_or_unknown(remote_jobs.as_ref().map(|s| s.accept_remote)),
                }));
            }
            Ok(json!({ "machines": entries }))
        }
        .boxed()
    }

    fn status<'a>(
        &'a self,
        caller: &'a AgentCaller,
        name: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Value, BackendError>> {
        async move {
            let Some(selector) = name.map(str::trim).filter(|s| !s.is_empty()) else {
                return self.local_status(caller).await;
            };
            let local_name = minicode_platform::host_name();
            if selector.eq_ignore_ascii_case("local")
                || selector.eq_ignore_ascii_case(&local_name)
                || self.boot.environment_id() == Some(selector)
            {
                return self.local_status(caller).await;
            }
            let machines = self.saved_machines()?;
            let found = machines.into_iter().find(|machine| {
                machine.id == selector
                    || machine.environment_id == selector
                    || machine.name.eq_ignore_ascii_case(selector)
            });
            let Some(machine) = found else {
                return Err(BackendError::new(
                    ErrorCode::NotFound,
                    format!("machine {selector:?} was not found; run `minicode-cli machines list`"),
                )
                .with_reason("unknown_machine"));
            };
            self.remote_status(caller, &machine).await
        }
        .boxed()
    }
}

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use futures::future::BoxFuture;
use futures::{FutureExt, StreamExt, stream};
use minicode_client::{RawRequest, RawStep, RawSubscribe};
use minicode_jobs::{RemoteLinks, RemoteMachineRef, RemoteTopicStream};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::jobs::{
    JOBS_CAPABILITY, JobBatteryState, JobRole, JobsActiveState, JobsActiveTopic,
    RemoteMachineJobsStatus,
};
use minicode_protocol::remote::{Machine, MachineConnection};
use minicode_protocol::{AppId, EndReason, Topic};
use minicode_remote::gateway::call_failure;
use minicode_remote::setup::{ConnectedLink, RemoteService};
use minicode_runtime::backend::BootInfo;
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

#[derive(Clone, PartialEq, Eq)]
struct RemoteJobsSummary {
    slots: u32,
    running: u32,
    queued: u32,
    paused: bool,
    accept_remote: bool,
    battery: JobBatteryState,
}

impl RemoteJobsSummary {
    fn from_state(state: &JobsActiveState) -> Self {
        let running = state
            .running
            .iter()
            .filter(|j| j.role != JobRole::Origin)
            .count() as u32
            + state.other_apps_running;
        let queued = state
            .queued
            .iter()
            .filter(|j| j.role != JobRole::Origin)
            .count() as u32
            + state.other_apps_queued;
        Self {
            slots: state.slots,
            running,
            queued,
            paused: state.paused,
            accept_remote: state.accept_remote,
            battery: state.battery.clone(),
        }
    }
}

#[derive(Clone)]
struct CachedRemoteJobs {
    name: String,
    incarnation: u64,
    summary: RemoteJobsSummary,
    state: JobsActiveState,
}

pub(crate) struct DaemonRemoteLinks {
    boot: Arc<BootInfo>,
    remote: RemoteService,
    cached_jobs: Arc<Mutex<HashMap<String, CachedRemoteJobs>>>,
    last_contact: Arc<Mutex<HashMap<String, i64>>>,
    cache_tx: tokio::sync::watch::Sender<()>,
}

impl DaemonRemoteLinks {
    pub(crate) fn new(boot: Arc<BootInfo>, remote: RemoteService) -> DaemonRemoteLinks {
        let (cache_tx, _) = tokio::sync::watch::channel(());
        DaemonRemoteLinks {
            boot,
            remote,
            cached_jobs: Arc::new(Mutex::new(HashMap::new())),
            last_contact: Arc::new(Mutex::new(HashMap::new())),
            cache_tx,
        }
    }
}

fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn is_machine_idle(state: &JobsActiveState) -> bool {
    if !state.accept_remote
        || state.paused
        || state.slots == 0
        || state.battery_blocked.is_some()
        || state.update_reserved
    {
        return false;
    }
    let running = state
        .running
        .iter()
        .filter(|job| job.role != JobRole::Origin)
        .count() as u32
        + state.other_apps_running;
    let queued = state
        .queued
        .iter()
        .filter(|job| job.role != JobRole::Origin)
        .count() as u32
        + state.other_apps_queued;
    running < state.slots && queued == 0
}

async fn watch_remote_jobs_link(
    link: ConnectedLink,
    cache: Arc<Mutex<HashMap<String, CachedRemoteJobs>>>,
    last_contact: Arc<Mutex<HashMap<String, i64>>>,
    cache_tx: tokio::sync::watch::Sender<()>,
    stop: CancellationToken,
) {
    let env_id = link.environment_id.clone();
    let name = link.name.clone();
    let incarnation = link.incarnation;
    let mut backoff = std::time::Duration::from_secs(1);
    while !stop.is_cancelled() {
        let mut sub = match tokio::select! {
            () = stop.cancelled() => break,
            res = link.client.subscribe_raw(RawSubscribe {
                topic: JobsActiveTopic::NAME.to_owned(),
                params: json!({ "app": AppId::MINICODE }),
                cursor: None,
                env: None,
            }) => res,
        } {
            Ok(sub) => {
                backoff = std::time::Duration::from_secs(1);
                sub
            }
            Err(_) => {
                tokio::select! {
                    () = stop.cancelled() => break,
                    _ = tokio::time::sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(std::time::Duration::from_secs(10));
                continue;
            }
        };
        loop {
            tokio::select! {
                () = stop.cancelled() => break,
                step = sub.next() => match step {
                    Some(RawStep::Snapshot { data, .. } | RawStep::Event { data, .. }) => {
                        match serde_json::from_value::<JobsActiveState>(data) {
                            Ok(state) => {
                                let summary = RemoteJobsSummary::from_state(&state);
                                let mut map = cache.lock().unwrap_or_else(PoisonError::into_inner);
                                let changed = map
                                    .get(&env_id)
                                    .is_none_or(|prev| prev.summary != summary || prev.name != name);
                                map.insert(
                                    env_id.clone(),
                                    CachedRemoteJobs {
                                        name: name.clone(),
                                        incarnation,
                                        summary,
                                        state,
                                    },
                                );
                                drop(map);
                                if changed {
                                    let _ = cache_tx.send(());
                                }
                            }
                            Err(error) => {
                                tracing::warn!(
                                    event = "jobs.remote_active_decode",
                                    subsystem = "jobs",
                                    environment = %env_id,
                                    "cannot decode remote jobs.active snapshot: {error}"
                                );
                            }
                        }
                    }
                    Some(RawStep::End { .. } | RawStep::Error { .. }) | None => break,
                    _ => {}
                }
            }
        }
        if !stop.is_cancelled() {
            tokio::select! {
                () = stop.cancelled() => break,
                _ = tokio::time::sleep(backoff) => {}
            }
            backoff = (backoff * 2).min(std::time::Duration::from_secs(10));
        }
    }
    let mut map = cache.lock().unwrap_or_else(PoisonError::into_inner);
    if map
        .get(&env_id)
        .is_some_and(|entry| entry.incarnation == incarnation)
    {
        map.remove(&env_id);
        drop(map);
        last_contact
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(env_id, now_unix_ms());
        let _ = cache_tx.send(());
    }
}

impl RemoteLinks for DaemonRemoteLinks {
    fn local_environment_id(&self) -> String {
        self.boot.environment_id().unwrap_or_default().to_owned()
    }

    fn idle_machines(&self, allowed_envs: &[String]) -> Vec<String> {
        if allowed_envs.is_empty() {
            return Vec::new();
        }
        let cache = self
            .cached_jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut idle = Vec::new();
        for (env_id, entry) in cache.iter() {
            if allowed_envs.iter().any(|allowed| allowed == env_id) && is_machine_idle(&entry.state)
            {
                idle.push(entry.name.clone());
            }
        }
        idle.sort();
        idle
    }

    fn cached_machines(&self) -> Result<Vec<RemoteMachineJobsStatus>, BackendError> {
        let machines = super::super::saved_machines(&self.remote)?;
        let cache = self
            .cached_jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let contacts = self
            .last_contact
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut out: Vec<RemoteMachineJobsStatus> = machines
            .into_iter()
            .map(|m| {
                let online = m.connection == MachineConnection::Connected;
                if let Some(entry) = cache.get(&m.environment_id) {
                    let last_contact_at = if online {
                        None
                    } else {
                        contacts.get(&m.environment_id).copied()
                    };
                    RemoteMachineJobsStatus {
                        environment_id: m.environment_id,
                        name: m.name,
                        online,
                        slots: Some(entry.summary.slots),
                        running: entry.summary.running,
                        queued: entry.summary.queued,
                        paused: entry.summary.paused,
                        accept_remote: entry.summary.accept_remote,
                        battery: entry.summary.battery.clone(),
                        last_contact_at,
                    }
                } else {
                    RemoteMachineJobsStatus {
                        last_contact_at: if online {
                            None
                        } else {
                            contacts.get(&m.environment_id).copied()
                        },
                        environment_id: m.environment_id,
                        name: m.name,
                        online,
                        slots: None,
                        running: 0,
                        queued: 0,
                        paused: false,
                        accept_remote: false,
                        battery: JobBatteryState::Unknown,
                    }
                }
            })
            .collect();
        out.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then_with(|| a.environment_id.cmp(&b.environment_id))
        });
        Ok(out)
    }

    fn ssh_command(&self, environment_id: &str) -> Option<String> {
        super::super::saved_machines(&self.remote)
            .ok()?
            .into_iter()
            .find(|machine| machine.environment_id == environment_id)
            .map(|machine| minicode_agents::machines::ssh_command(&machine.ssh))
    }

    fn on_remote_cache_change(&self) -> Option<tokio::sync::watch::Receiver<()>> {
        Some(self.cache_tx.subscribe())
    }

    fn watch_links(&self, stop: CancellationToken) -> BoxFuture<'static, ()> {
        let remote = self.remote.clone();
        let cache = Arc::clone(&self.cached_jobs);
        let last_contact = Arc::clone(&self.last_contact);
        let cache_tx = self.cache_tx.clone();
        async move {
            let mut changes = remote.link_changes();
            let mut watchers: HashMap<String, (u64, CancellationToken, JoinHandle<()>)> =
                HashMap::new();
            loop {
                let links = remote.connected_links();
                let active: HashMap<String, ConnectedLink> = links
                    .into_iter()
                    .filter(|link| {
                        link.client
                            .welcome()
                            .capabilities
                            .iter()
                            .any(|cap| cap == JOBS_CAPABILITY)
                    })
                    .map(|link| (link.environment_id.clone(), link))
                    .collect();

                let stale: Vec<String> = watchers
                    .iter()
                    .filter(|(env_id, (inc, _, _))| {
                        active
                            .get(*env_id)
                            .is_none_or(|link| link.incarnation != *inc)
                    })
                    .map(|(env_id, _)| env_id.clone())
                    .collect();
                for env_id in stale {
                    if let Some((_, cancel, handle)) = watchers.remove(&env_id) {
                        cancel.cancel();
                        handle.abort();
                    }
                    let removed = cache
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&env_id)
                        .is_some();
                    if removed {
                        last_contact
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .insert(env_id, now_unix_ms());
                    }
                    let _ = cache_tx.send(());
                }

                for (env_id, link) in active {
                    if watchers.contains_key(&env_id) {
                        continue;
                    }
                    let child_stop = stop.child_token();
                    let inc = link.incarnation;
                    let handle = tokio::spawn(watch_remote_jobs_link(
                        link,
                        Arc::clone(&cache),
                        Arc::clone(&last_contact),
                        cache_tx.clone(),
                        child_stop.clone(),
                    ));
                    watchers.insert(env_id, (inc, child_stop, handle));
                }
                let _ = cache_tx.send(());

                tokio::select! {
                    () = stop.cancelled() => break,
                    changed = changes.changed() => {
                        if changed.is_err() {
                            break;
                        }
                    }
                }
            }
            for (_, (_, cancel, handle)) in watchers {
                cancel.cancel();
                handle.abort();
            }
        }
        .boxed()
    }

    fn resolve_machine<'a>(
        &'a self,
        selector: &'a str,
    ) -> BoxFuture<'a, Result<RemoteMachineRef, BackendError>> {
        let selector = selector.to_owned();
        async move {
            let machines = super::super::saved_machines(&self.remote)?;
            let matches: Vec<Machine> = machines
                .into_iter()
                .filter(|machine| {
                    machine.id == selector
                        || machine.environment_id == selector
                        || machine.name.eq_ignore_ascii_case(&selector)
                })
                .collect();
            if matches.len() > 1 {
                return Err(BackendError::new(
                    ErrorCode::Conflict,
                    format!(
                        "multiple machines match {selector:?}; specify the machine id or environment id"
                    ),
                )
                .with_reason("machine_ambiguous"));
            }
            let Some(machine) = matches.into_iter().next() else {
                return Err(BackendError::new(
                    ErrorCode::NotFound,
                    format!("no connected machine matches {selector:?}"),
                )
                .with_reason("unknown_machine"));
            };
            let connected = self.remote.connected_links().into_iter().find(|link| {
                link.machine_id == machine.id || link.environment_id == machine.environment_id
            });
            let cached = self
                .cached_jobs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&machine.environment_id)
                .map(|entry| entry.state.accept_remote);
            let (is_connected, capabilities, actual_env) = match connected {
                Some(link) => (
                    true,
                    link.client.welcome().capabilities.clone(),
                    Some(link.client.welcome().environment_id.clone()),
                ),
                None => (false, Vec::new(), None),
            };
            Ok(RemoteMachineRef {
                machine_id: machine.id,
                name: machine.name,
                environment_id: machine.environment_id,
                connected: is_connected,
                capabilities,
                accept_remote: cached,
                actual_environment_id: actual_env,
            })
        }
        .boxed()
    }

    fn call<'a>(
        &'a self,
        environment_id: &'a str,
        app: AppId,
        method: &'a str,
        mut params: Value,
    ) -> BoxFuture<'a, Result<Value, BackendError>> {
        async move {
            let link = self.remote.link_of(environment_id).await?;
            if let Some(fields) = params.as_object_mut() {
                fields.insert("app".to_owned(), json!(app));
            }
            link.client
                .request(RawRequest {
                    method: method.to_owned(),
                    params,
                    command_id: None,
                    env: None,
                })
                .await
                .map_err(|error| {
                    call_failure(
                        error,
                        &link.name,
                        &format!("answered {method}"),
                        &format!("answered {method} as something"),
                        None,
                    )
                })
        }
        .boxed()
    }

    fn subscribe<'a>(
        &'a self,
        environment_id: &'a str,
        app: AppId,
        topic: &'a str,
        mut params: Value,
    ) -> BoxFuture<'a, Result<RemoteTopicStream, BackendError>> {
        async move {
            let link = self.remote.link_of(environment_id).await?;
            if let Some(fields) = params.as_object_mut() {
                fields.insert("app".to_owned(), json!(app));
            }
            let mut sub = link
                .client
                .subscribe_raw(RawSubscribe {
                    topic: topic.to_owned(),
                    params,
                    cursor: None,
                    env: None,
                })
                .await
                .map_err(|error| {
                    call_failure(
                        error,
                        &link.name,
                        &format!("subscribed to {topic}"),
                        &format!("subscribed to {topic} as something"),
                        None,
                    )
                })?;
            let first = loop {
                match sub.next().await {
                    Some(RawStep::Snapshot { data, .. } | RawStep::Event { data, .. }) => {
                        break data;
                    }
                    Some(RawStep::End {
                        error: Some(error), ..
                    }) => return Err(error),
                    Some(RawStep::End { reason, .. }) => {
                        let error = match reason {
                            EndReason::NotFound => BackendError::new(
                                ErrorCode::NotFound,
                                format!("remote {topic} subscription ended: not found"),
                            )
                            .with_reason(if topic == "session" {
                                "session_not_found"
                            } else {
                                "not_found"
                            }),
                            _ => BackendError::new(
                                ErrorCode::Unavailable,
                                format!("remote {topic} subscription ended ({reason:?})"),
                            )
                            .with_reason("environment_offline"),
                        };
                        return Err(error);
                    }
                    Some(RawStep::Error { error }) => {
                        return Err(call_failure(
                            error,
                            &link.name,
                            &format!("subscribed to {topic}"),
                            &format!("subscribed to {topic} as something"),
                            None,
                        ));
                    }
                    None => {
                        return Err(BackendError::new(
                            ErrorCode::Unavailable,
                            format!("{} closed the {topic} subscription", link.name),
                        )
                        .with_reason("environment_offline"));
                    }
                    _ => continue,
                }
            };
            let rest = stream::unfold(sub, |mut sub| async move {
                loop {
                    match sub.next().await {
                        Some(RawStep::Snapshot { data, .. } | RawStep::Event { data, .. }) => {
                            return Some((data, sub));
                        }
                        Some(RawStep::End { .. } | RawStep::Error { .. }) | None => return None,
                        _ => continue,
                    }
                }
            });
            let items = stream::once(std::future::ready(first)).chain(rest);
            Ok(Box::pin(items) as RemoteTopicStream)
        }
        .boxed()
    }

    fn on_link_change(&self) -> Option<tokio::sync::watch::Receiver<()>> {
        Some(self.remote.link_changes())
    }
}

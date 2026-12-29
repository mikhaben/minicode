use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use futures::future::BoxFuture;
use futures::{FutureExt, StreamExt, stream};
use minicode_client::{RawRequest, RawStep, RawSubscribe};
use minicode_jobs::{
    AwakeKeeper, BatteryReader, BatteryReading, JobResultNotice, JobStore, ProjectInfo, Projects,
    RemoteLinks, RemoteMachineRef, RemoteTopicStream, ResultDelivery, SessionAccess,
    SessionAccessInfo,
};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, SessionId};
use minicode_platform::process::git::GitRunner;
use minicode_protocol::jobs::{
    JOBS_CAPABILITY, JobBatteryState, JobOutcome, JobRole, JobsActiveState, JobsActiveTopic,
    RemoteMachineJobsStatus,
};
use minicode_protocol::remote::{Machine, MachineConnection};
use minicode_protocol::sessions::{
    Actor, AgentMessage, AgentMessageKind, AgentMessageStatus, JobSender, RuntimeMode,
    SessionsQueue,
};
use minicode_protocol::{AppId, EndReason, Method, Topic};
use minicode_remote::gateway::call_failure;
use minicode_remote::setup::{ConnectedLink, RemoteService};
use minicode_runtime::backend::BootInfo;
use minicode_sessions::api::{CommandContext, SessionsApi};
use minicode_sessions::ports::ActiveSessionWork;
use minicode_transcript::agent_app::agent_turn_text;
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub(crate) struct SessionActiveJobs(pub(crate) JobStore);

impl ActiveSessionWork for SessionActiveJobs {
    fn has_active_work<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, bool> {
        async move {
            self.0
                .has_active_for_session(session_id)
                .await
                .unwrap_or(false)
        }
        .boxed()
    }
}

pub(crate) struct DaemonSessionAccess {
    sessions: SessionsApi,
}

impl DaemonSessionAccess {
    pub(crate) fn new(sessions: SessionsApi) -> DaemonSessionAccess {
        DaemonSessionAccess { sessions }
    }
}

impl SessionAccess for DaemonSessionAccess {
    fn session_of(&self, token: &str) -> Option<SessionAccessInfo> {
        self.sessions
            .grants()
            .session_of(token)
            .map(|grant| SessionAccessInfo {
                session_id: grant.session_id,
                app: grant.app,
            })
    }

    fn descendants<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, BackendError>> {
        async move { self.sessions.subtree(session_id).await }.boxed()
    }

    fn is_full_access<'a>(
        &'a self,
        app: AppId,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>> {
        let id = SessionId(session_id.to_owned());
        async move {
            let Some(session) = self.sessions.session(app, &id).await? else {
                return Ok(false);
            };
            Ok(session.session.runtime_mode == RuntimeMode::FullAccess)
        }
        .boxed()
    }

    fn is_remote_child<'a>(
        &'a self,
        app: AppId,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>> {
        let id = SessionId(session_id.to_owned());
        async move {
            let Some(session) = self.sessions.session(app, &id).await? else {
                return Ok(false);
            };
            Ok(session
                .attributes
                .get("module:remote-agents")
                .and_then(|attrs| attrs.get("remote_child"))
                == Some(&minicode_protocol::sessions::AttrValue::Bool(true)))
        }
        .boxed()
    }

    fn is_session_alive<'a>(
        &'a self,
        app: AppId,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>> {
        let id = SessionId(session_id.to_owned());
        async move {
            let Some(session) = self.sessions.session(app, &id).await? else {
                return Ok(false);
            };
            Ok(!session.archived)
        }
        .boxed()
    }
}

pub(crate) struct DaemonProjects {
    sessions: SessionsApi,
    git: GitRunner,
}

impl DaemonProjects {
    pub(crate) fn new(sessions: SessionsApi, git: GitRunner) -> DaemonProjects {
        DaemonProjects { sessions, git }
    }

    async fn git_roots(&self, dir: &Path) -> Option<(PathBuf, PathBuf)> {
        let out = self
            .git
            .text(dir, &["rev-parse", "--show-toplevel", "--git-common-dir"])
            .await?;
        let mut lines = out.lines();
        let toplevel_raw = lines.next()?.trim();
        let common_raw = lines.next()?.trim();
        if toplevel_raw.is_empty() || common_raw.is_empty() {
            return None;
        }
        let toplevel = canonical_or_plain(Path::new(toplevel_raw));
        let common_path = Path::new(common_raw);
        let common_abs = if common_path.is_absolute() {
            common_path.to_path_buf()
        } else {
            dir.join(common_path)
        };
        let common = canonical_or_plain(&common_abs);
        Some((toplevel, common))
    }

    async fn git_common_dir(&self, dir: &Path) -> Option<PathBuf> {
        let out = self
            .git
            .text(dir, &["rev-parse", "--git-common-dir"])
            .await?;
        let raw = out.lines().next()?.trim();
        if raw.is_empty() {
            return None;
        }
        let path = Path::new(raw);
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            dir.join(path)
        };
        Some(canonical_or_plain(&abs))
    }
}

fn canonical_or_plain(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn relative_subdir(base: &Path, target: &Path) -> Option<String> {
    let rel = target.strip_prefix(base).ok()?;
    (!rel.as_os_str().is_empty()).then(|| rel.to_string_lossy().into_owned())
}

impl Projects for DaemonProjects {
    fn resolve_cwd<'a>(
        &'a self,
        cwd: &'a str,
        session_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<ProjectInfo>, BackendError>> {
        let target_raw = PathBuf::from(cwd);
        let session_id = session_id.map(str::to_owned);
        async move {
            let target = canonical_or_plain(&target_raw);
            let git_info = self.git_roots(&target).await;
            let projects = self.sessions.projects().await?;

            if let Some(sid) = session_id.as_deref()
                && let Ok(Some(summary)) = self
                    .sessions
                    .summary_any_app(&SessionId(sid.to_owned()))
                    .await
                && let Some(project) = projects
                    .iter()
                    .find(|p| p.id == summary.project_id && !p.cwd.starts_with("remote://"))
            {
                let proj_root = canonical_or_plain(Path::new(&project.cwd));
                if let Some((toplevel, common)) = &git_info {
                    if self.git_common_dir(&proj_root).await.as_ref() == Some(common) {
                        return Ok(Some(ProjectInfo {
                            id: project.id.clone(),
                            root: proj_root,
                            checkout_root: toplevel.clone(),
                            rel_dir: relative_subdir(toplevel, &target),
                        }));
                    }
                } else if target.starts_with(&proj_root) {
                    return Ok(Some(ProjectInfo {
                        id: project.id.clone(),
                        root: proj_root.clone(),
                        checkout_root: proj_root.clone(),
                        rel_dir: relative_subdir(&proj_root, &target),
                    }));
                } else {
                    let sess_root = canonical_or_plain(Path::new(&summary.cwd));
                    if target.starts_with(&sess_root) {
                        return Ok(Some(ProjectInfo {
                            id: project.id.clone(),
                            root: proj_root,
                            checkout_root: sess_root.clone(),
                            rel_dir: relative_subdir(&sess_root, &target),
                        }));
                    }
                }
            }

            if let Some((toplevel, common)) = &git_info {
                for project in &projects {
                    if project.cwd.starts_with("remote://") {
                        continue;
                    }
                    let proj_root = canonical_or_plain(Path::new(&project.cwd));
                    if self.git_common_dir(&proj_root).await.as_ref() == Some(common) {
                        return Ok(Some(ProjectInfo {
                            id: project.id.clone(),
                            root: proj_root,
                            checkout_root: toplevel.clone(),
                            rel_dir: relative_subdir(toplevel, &target),
                        }));
                    }
                }
            }

            let mut best: Option<(usize, ProjectInfo)> = None;
            for project in projects {
                if project.cwd.starts_with("remote://") {
                    continue;
                }
                let root = canonical_or_plain(Path::new(&project.cwd));
                if !target.starts_with(&root) {
                    continue;
                }
                let len = root.as_os_str().len();
                let (checkout_root, rel_dir) = match &git_info {
                    Some((toplevel, _)) => (toplevel.clone(), relative_subdir(toplevel, &target)),
                    None => (root.clone(), relative_subdir(&root, &target)),
                };
                if best.as_ref().is_none_or(|(best_len, _)| len > *best_len) {
                    best = Some((
                        len,
                        ProjectInfo {
                            id: project.id,
                            root,
                            checkout_root,
                            rel_dir,
                        },
                    ));
                }
            }
            Ok(best.map(|(_, info)| info))
        }
        .boxed()
    }

    fn list_roots(&self) -> BoxFuture<'_, Result<Vec<PathBuf>, BackendError>> {
        async move {
            let projects = self.sessions.projects().await?;
            Ok(projects
                .into_iter()
                .filter(|p| !p.cwd.starts_with("remote://"))
                .map(|p| canonical_or_plain(Path::new(&p.cwd)))
                .collect())
        }
        .boxed()
    }
}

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
        let machines = super::saved_machines(&self.remote)?;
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
            let machines = super::saved_machines(&self.remote)?;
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
            let connected = self
                .remote
                .connected_links()
                .into_iter()
                .find(|link| link.machine_id == machine.id || link.environment_id == machine.environment_id);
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

pub(crate) struct DaemonResultDelivery {
    sessions: SessionsApi,
}

impl DaemonResultDelivery {
    pub(crate) fn new(sessions: SessionsApi) -> DaemonResultDelivery {
        DaemonResultDelivery { sessions }
    }
}

fn outcome_summary(outcome: &JobOutcome) -> (String, AgentMessageStatus) {
    match outcome {
        JobOutcome::Exited { code: 0 } => ("exited 0".to_owned(), AgentMessageStatus::Settled),
        JobOutcome::Exited { code } => (format!("exited {code}"), AgentMessageStatus::Failed),
        JobOutcome::Signaled { signal } => (
            format!("killed by signal {signal}"),
            AgentMessageStatus::Failed,
        ),
        JobOutcome::Stopped { by } => (
            format!("stopped ({})", by.as_str()),
            AgentMessageStatus::Stopped,
        ),
        JobOutcome::NotStarted { message } => (
            format!("not started: {message}"),
            AgentMessageStatus::Failed,
        ),
        JobOutcome::Lost { message } => (format!("lost: {message}"), AgentMessageStatus::Failed),
        JobOutcome::Unknown => ("ended".to_owned(), AgentMessageStatus::Failed),
    }
}

impl ResultDelivery for DaemonResultDelivery {
    fn job_ended<'a>(
        &'a self,
        notice: JobResultNotice<'a>,
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        let session_id = notice.session_id.to_owned();
        let job_id = notice.job_id.to_owned();
        let title = notice.title.to_owned();
        let machine = notice.machine.to_owned();
        let outcome = notice.outcome.clone();
        let commit = notice.commit.map(str::to_owned);
        let duration_ms = notice.duration_ms;
        let missing_files = notice.missing_files.to_vec();
        let app = notice.app;
        async move {
            let Some(summary) = self
                .sessions
                .summary_any_app(&SessionId(session_id.clone()))
                .await?
            else {
                return Ok(());
            };
            if summary.archived {
                return Ok(());
            }
            let (outcome_text, status) = outcome_summary(&outcome);
            let duration = duration_ms
                .map(|ms| format!("{}s", ms / 1000))
                .unwrap_or_else(|| "unknown".to_owned());
            let commit_text = commit
                .as_deref()
                .map(|sha| &sha[..sha.len().min(12)])
                .unwrap_or("unknown");
            let mut body = format!(
                "Remote job `{title}` on {machine} finished: {outcome_text} (commit {commit_text}, duration {duration}). Inspect output with `minicode-cli jobs logs {job_id} --tail 40`."
            );
            if !missing_files.is_empty() {
                let capped = minicode_jobs::policy::cap_file_warnings(&missing_files);
                body.push_str("\nMissing collected files:\n");
                for warning in &capped {
                    body.push_str("- ");
                    body.push_str(warning);
                    body.push('\n');
                }
            }
            let message = AgentMessage {
                version: 1,
                kind: AgentMessageKind::Outcome,
                from: session_id.clone(),
                to: session_id.clone(),
                origin: Some(Actor::daemon()),
                status: Some(status),
                delivery_id: Some(format!("job:{job_id}")),
                job: Some(JobSender {
                    job_id: job_id.clone(),
                    title,
                    machine,
                }),
                body,
                ..AgentMessage::default()
            };
            let params = json!({
                "sessionId": session_id,
                "text": agent_turn_text(std::slice::from_ref(&message)),
                "followUp": "steer",
            });
            let sent = CommandContext {
                messages: vec![message],
                ..CommandContext::system(CommandId(format!("job-result:{job_id}")), app)
            };
            match self.sessions.command(SessionsQueue::NAME, params, sent).await {
                Ok(_) => Ok(()),
                Err(error) if error.code == ErrorCode::NotFound => Ok(()),
                Err(error)
                    if matches!(
                        error.reason.as_deref(),
                        Some("session_archived" | "session_deleted" | "session_retiring")
                    ) =>
                {
                    Ok(())
                }
                Err(error) => {
                    if let Ok(latest) = self
                        .sessions
                        .summary_any_app(&SessionId(session_id.clone()))
                        .await
                        && latest.is_none_or(|summary| summary.archived)
                    {
                        return Ok(());
                    }
                    Err(error)
                }
            }
        }
        .boxed()
    }
}

pub(crate) struct PlatformBatteryReader;

impl BatteryReader for PlatformBatteryReader {
    fn read(&self) -> io::Result<Option<BatteryReading>> {
        Ok(
            minicode_platform::power::battery()?.map(|reading| BatteryReading {
                percent: reading.percent,
                charging: reading.charging,
            }),
        )
    }
}

pub(crate) struct PlatformAwakeKeeper;

impl AwakeKeeper for PlatformAwakeKeeper {
    fn acquire(&self, reason: &str) -> io::Result<Box<dyn Send + Sync>> {
        let guard = minicode_platform::power::stay_awake(reason)?;
        Ok(Box::new(guard))
    }
}

pub(crate) fn ports(
    boot: Arc<BootInfo>,
    sessions: SessionsApi,
    remote: RemoteService,
    git: GitRunner,
) -> minicode_jobs::JobsPorts {
    minicode_jobs::JobsPorts {
        sessions: Arc::new(DaemonSessionAccess::new(sessions.clone())),
        projects: Arc::new(DaemonProjects::new(sessions.clone(), git)),
        remote: Arc::new(DaemonRemoteLinks::new(boot, remote)),
        delivery: Arc::new(DaemonResultDelivery::new(sessions)),
        battery: Arc::new(PlatformBatteryReader),
        awake: Arc::new(PlatformAwakeKeeper),
        process: Arc::new(minicode_jobs::SystemProcessInspector),
    }
}

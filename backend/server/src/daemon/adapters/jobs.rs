use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_client::{RawRequest, RawStep, RawSubscribe};
use minicode_jobs::{
    AwakeKeeper, BatteryReader, BatteryReading, JobStore, ProjectInfo, Projects, RemoteLinks,
    RemoteMachineRef, ResultDelivery, SessionAccess, SessionAccessInfo,
};
use minicode_kernel::SessionId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::process::git::GitRunner;
use minicode_protocol::jobs::{JOBS_CAPABILITY, JobOutcome, JobsActiveState, JobsActiveTopic};
use minicode_protocol::remote::Machine;
use minicode_protocol::sessions::RuntimeMode;
use minicode_protocol::{AppId, Topic};
use minicode_remote::gateway::call_failure;
use minicode_remote::setup::{ConnectedLink, RemoteService};
use minicode_runtime::backend::BootInfo;
use minicode_sessions::api::SessionsApi;
use minicode_sessions::ports::ActiveSessionWork;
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
}

#[derive(Clone)]
struct CachedRemoteJobs {
    name: String,
    incarnation: u64,
    state: JobsActiveState,
}

pub(crate) struct DaemonRemoteLinks {
    boot: Arc<BootInfo>,
    remote: RemoteService,
    cached_jobs: Arc<Mutex<HashMap<String, CachedRemoteJobs>>>,
}

impl DaemonRemoteLinks {
    pub(crate) fn new(boot: Arc<BootInfo>, remote: RemoteService) -> DaemonRemoteLinks {
        DaemonRemoteLinks {
            boot,
            remote,
            cached_jobs: Arc::new(Mutex::new(HashMap::new())),
        }
    }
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
    let running = state.running.len() as u32 + state.other_apps_running;
    let queued = state.queued.len() as u32 + state.other_apps_queued;
    running < state.slots && queued == 0
}

async fn watch_remote_jobs_link(
    link: ConnectedLink,
    cache: Arc<Mutex<HashMap<String, CachedRemoteJobs>>>,
    stop: CancellationToken,
) {
    let env_id = link.environment_id.clone();
    let name = link.name.clone();
    let incarnation = link.incarnation;
    let mut sub = match link
        .client
        .subscribe_raw(RawSubscribe {
            topic: JobsActiveTopic::NAME.to_owned(),
            params: json!({ "app": AppId::MINICODE }),
            cursor: None,
            env: None,
        })
        .await
    {
        Ok(sub) => sub,
        Err(_) => return,
    };
    loop {
        tokio::select! {
            () = stop.cancelled() => break,
            step = sub.next() => match step {
                Some(RawStep::Snapshot { data, .. } | RawStep::Event { data, .. }) => {
                    if let Ok(state) = serde_json::from_value::<JobsActiveState>(data) {
                        cache
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .insert(
                                env_id.clone(),
                                CachedRemoteJobs {
                                    name: name.clone(),
                                    incarnation,
                                    state,
                                },
                            );
                    }
                }
                Some(RawStep::End { .. } | RawStep::Error { .. }) | None => break,
                _ => {}
            }
        }
    }
    let mut map = cache.lock().unwrap_or_else(PoisonError::into_inner);
    if map
        .get(&env_id)
        .is_some_and(|entry| entry.incarnation == incarnation)
    {
        map.remove(&env_id);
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

    fn watch_links(&self, stop: CancellationToken) -> BoxFuture<'static, ()> {
        let remote = self.remote.clone();
        let cache = Arc::clone(&self.cached_jobs);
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
                    cache
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&env_id);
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
                        child_stop.clone(),
                    ));
                    watchers.insert(env_id, (inc, child_stop, handle));
                }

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
            let snapshot = self.remote.machines().borrow().data.to_value();
            let machines: Vec<Machine> = serde_json::from_value(
                snapshot
                    .get("machines")
                    .cloned()
                    .unwrap_or_else(|| json!([])),
            )
            .unwrap_or_default();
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
            Ok(RemoteMachineRef {
                machine_id: machine.id,
                name: machine.name,
                environment_id: machine.environment_id,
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
}

pub(crate) struct DaemonResultDelivery;

impl ResultDelivery for DaemonResultDelivery {
    fn job_ended<'a>(
        &'a self,
        _session_id: &'a str,
        _job_id: &'a str,
        _title: &'a str,
        _outcome: &'a JobOutcome,
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        async { Ok(()) }.boxed()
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
        projects: Arc::new(DaemonProjects::new(sessions, git)),
        remote: Arc::new(DaemonRemoteLinks::new(boot, remote)),
        delivery: Arc::new(DaemonResultDelivery),
        battery: Arc::new(PlatformBatteryReader),
        awake: Arc::new(PlatformAwakeKeeper),
        process: Arc::new(minicode_jobs::SystemProcessInspector),
    }
}

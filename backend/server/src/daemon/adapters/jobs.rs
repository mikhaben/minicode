use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_client::RawRequest;
use minicode_jobs::{
    AwakeKeeper, BatteryReader, BatteryReading, JobStore, ProjectInfo, Projects, RemoteLinks,
    RemoteMachineRef, ResultDelivery, SessionAccess, SessionAccessInfo,
};
use minicode_kernel::SessionId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::jobs::JobOutcome;
use minicode_protocol::remote::Machine;
use minicode_protocol::sessions::RuntimeMode;
use minicode_protocol::{AppId, Method};
use minicode_remote::gateway::call_failure;
use minicode_remote::setup::RemoteService;
use minicode_runtime::backend::BootInfo;
use minicode_sessions::api::SessionsApi;
use minicode_sessions::ports::ActiveSessionWork;
use serde_json::{Value, json};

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
}

impl DaemonProjects {
    pub(crate) fn new(sessions: SessionsApi) -> DaemonProjects {
        DaemonProjects { sessions }
    }
}

impl Projects for DaemonProjects {
    fn resolve_cwd<'a>(
        &'a self,
        cwd: &'a str,
    ) -> BoxFuture<'a, Result<Option<ProjectInfo>, BackendError>> {
        let target = PathBuf::from(cwd);
        async move {
            let projects = self.sessions.projects().await?;
            let mut best: Option<(usize, ProjectInfo)> = None;
            for project in projects {
                if project.cwd.starts_with("remote://") {
                    continue;
                }
                let root = Path::new(&project.cwd);
                let Ok(rel) = target.strip_prefix(root) else {
                    continue;
                };
                let len = project.cwd.len();
                let rel_dir =
                    (!rel.as_os_str().is_empty()).then(|| rel.to_string_lossy().into_owned());
                if best.as_ref().is_none_or(|(best_len, _)| len > *best_len) {
                    best = Some((
                        len,
                        ProjectInfo {
                            id: project.id,
                            root: root.to_path_buf(),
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

pub(crate) struct DaemonRemoteLinks {
    boot: Arc<BootInfo>,
    remote: RemoteService,
    store: JobStore,
}

impl DaemonRemoteLinks {
    pub(crate) fn new(
        boot: Arc<BootInfo>,
        remote: RemoteService,
        store: JobStore,
    ) -> DaemonRemoteLinks {
        DaemonRemoteLinks {
            boot,
            remote,
            store,
        }
    }
}

impl RemoteLinks for DaemonRemoteLinks {
    fn local_environment_id(&self) -> String {
        self.boot.environment_id().unwrap_or_default().to_owned()
    }

    fn idle_machines<'a>(&'a self, project_id: Option<&'a str>) -> BoxFuture<'a, Vec<String>> {
        async move {
            let allowed = match project_id {
                Some(project_id) => self
                    .store
                    .allowed_machines(project_id)
                    .await
                    .unwrap_or_default(),
                None => return Vec::new(),
            };
            if allowed.is_empty() {
                return Vec::new();
            }
            let links = self.remote.connected_links();
            let mut idle = Vec::new();
            for link in links {
                if !allowed.iter().any(|env| env == &link.environment_id) {
                    continue;
                }
                if !link
                    .client
                    .welcome()
                    .capabilities
                    .iter()
                    .any(|cap| cap == minicode_protocol::jobs::JOBS_CAPABILITY)
                {
                    continue;
                }
                let answer = link
                    .client
                    .request(RawRequest {
                        method: minicode_protocol::jobs::JobsList::NAME.to_owned(),
                        params: json!({ "app": AppId::MINICODE, "includeEnded": false }),
                        command_id: None,
                        env: None,
                    })
                    .await;
                if let Ok(value) = answer
                    && value
                        .get("jobs")
                        .and_then(Value::as_array)
                        .is_some_and(Vec::is_empty)
                {
                    idle.push(link.name);
                }
            }
            idle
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
            let found = machines.into_iter().find(|machine| {
                machine.id == selector
                    || machine.environment_id == selector
                    || machine.name.eq_ignore_ascii_case(&selector)
            });
            let Some(machine) = found else {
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
    store: JobStore,
) -> minicode_jobs::JobsPorts {
    minicode_jobs::JobsPorts {
        sessions: Arc::new(DaemonSessionAccess::new(sessions.clone())),
        projects: Arc::new(DaemonProjects::new(sessions)),
        remote: Arc::new(DaemonRemoteLinks::new(boot, remote, store)),
        delivery: Arc::new(DaemonResultDelivery),
        battery: Arc::new(PlatformBatteryReader),
        awake: Arc::new(PlatformAwakeKeeper),
        process: Arc::new(minicode_jobs::SystemProcessInspector),
    }
}

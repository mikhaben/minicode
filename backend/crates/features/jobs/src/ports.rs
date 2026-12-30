use std::io;
use std::path::PathBuf;
use std::pin::Pin;

use futures::future::BoxFuture;
use futures::{FutureExt, Stream};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::AppId;
use minicode_protocol::jobs::{JobOutcome, RemoteMachineJobsStatus};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionAccessInfo {
    pub session_id: String,
    pub app: AppId,
}

pub trait SessionAccess: Send + Sync {
    fn session_of(&self, token: &str) -> Option<SessionAccessInfo>;

    fn descendants<'a>(
        &'a self,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, BackendError>>;

    fn is_full_access<'a>(
        &'a self,
        app: AppId,
        session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>>;

    fn is_remote_child<'a>(
        &'a self,
        _app: AppId,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>> {
        async { Ok(false) }.boxed()
    }

    fn is_session_alive<'a>(
        &'a self,
        _app: AppId,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>> {
        async { Ok(true) }.boxed()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectInfo {
    pub id: String,
    pub root: PathBuf,
    pub checkout_root: PathBuf,
    pub rel_dir: Option<String>,
}

pub trait Projects: Send + Sync {
    fn resolve_cwd<'a>(
        &'a self,
        cwd: &'a str,
        session_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<ProjectInfo>, BackendError>>;

    fn list_roots(&self) -> BoxFuture<'_, Result<Vec<PathBuf>, BackendError>> {
        async { Ok(Vec::new()) }.boxed()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMachineRef {
    pub machine_id: String,
    pub name: String,
    pub environment_id: String,
    pub connected: bool,
    pub capabilities: Vec<String>,
    pub accept_remote: Option<bool>,
    pub actual_environment_id: Option<String>,
}

pub type RemoteTopicStream = Pin<Box<dyn Stream<Item = Value> + Send>>;

pub trait RemoteLinks: Send + Sync {
    fn local_environment_id(&self) -> String;

    fn idle_machines(&self, allowed_envs: &[String]) -> Vec<String>;

    fn cached_machines(&self) -> Result<Vec<RemoteMachineJobsStatus>, BackendError> {
        Ok(Vec::new())
    }

    fn on_remote_cache_change(&self) -> Option<tokio::sync::watch::Receiver<()>> {
        None
    }

    fn ssh_command(&self, _environment_id: &str) -> Option<String> {
        None
    }

    fn watch_links(&self, stop: CancellationToken) -> BoxFuture<'static, ()> {
        async move {
            stop.cancelled().await;
        }
        .boxed()
    }

    fn resolve_machine<'a>(
        &'a self,
        selector: &'a str,
    ) -> BoxFuture<'a, Result<RemoteMachineRef, BackendError>>;

    fn call<'a>(
        &'a self,
        environment_id: &'a str,
        app: AppId,
        method: &'a str,
        params: Value,
    ) -> BoxFuture<'a, Result<Value, BackendError>>;

    fn subscribe<'a>(
        &'a self,
        environment_id: &'a str,
        app: AppId,
        topic: &'a str,
        params: Value,
    ) -> BoxFuture<'a, Result<RemoteTopicStream, BackendError>> {
        let env_id = environment_id.to_owned();
        let _ = (app, topic, params);
        async move {
            Err(BackendError::new(
                ErrorCode::Unavailable,
                format!("remote machine {env_id} is not connected"),
            )
            .with_reason("environment_offline"))
        }
        .boxed()
    }

    fn on_link_change(&self) -> Option<tokio::sync::watch::Receiver<()>> {
        None
    }
}

#[derive(Debug, Clone)]
pub struct JobResultNotice<'a> {
    pub app: AppId,
    pub session_id: &'a str,
    pub job_id: &'a str,
    pub title: &'a str,
    pub machine: Option<&'a str>,
    pub outcome: &'a JobOutcome,
    pub commit: Option<&'a str>,
    pub started: bool,
    pub duration_ms: Option<i64>,
    pub missing_files: &'a [String],
    pub user_stopped: bool,
    pub ssh_command: Option<&'a str>,
}

pub trait ResultDelivery: Send + Sync {
    fn job_ended<'a>(
        &'a self,
        notice: JobResultNotice<'a>,
    ) -> BoxFuture<'a, Result<(), BackendError>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryReading {
    pub percent: u8,
    pub charging: bool,
}

pub trait BatteryReader: Send + Sync {
    fn read(&self) -> io::Result<Option<BatteryReading>>;
}

pub trait AwakeKeeper: Send + Sync {
    fn acquire(&self, reason: &str) -> io::Result<Box<dyn Send + Sync>>;
}

pub trait ProcessInspector: Send + Sync {
    fn is_alive(&self, pid: u32, started_at: &str) -> io::Result<bool>;

    fn is_group_alive(&self, pid: u32, started_at: &str) -> io::Result<bool> {
        self.is_alive(pid, started_at)
    }
}

pub struct SystemProcessInspector;

impl ProcessInspector for SystemProcessInspector {
    fn is_alive(&self, pid: u32, started_at: &str) -> io::Result<bool> {
        Ok(minicode_platform::process::try_started_at(pid)?
            .is_some_and(|current| current == started_at))
    }

    fn is_group_alive(&self, pid: u32, started_at: &str) -> io::Result<bool> {
        let identity = minicode_kernel::ProcessIdentity {
            pid,
            pgid: pid,
            started_at: started_at.to_owned(),
        };
        minicode_platform::process::is_group_alive(&identity)
    }
}

pub struct NoopSessionAccess;

impl SessionAccess for NoopSessionAccess {
    fn session_of(&self, _token: &str) -> Option<SessionAccessInfo> {
        None
    }

    fn descendants<'a>(
        &'a self,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, BackendError>> {
        async { Ok(Vec::new()) }.boxed()
    }

    fn is_full_access<'a>(
        &'a self,
        _app: AppId,
        _session_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>> {
        async { Ok(false) }.boxed()
    }
}

pub struct NoopProjects;

impl Projects for NoopProjects {
    fn resolve_cwd<'a>(
        &'a self,
        _cwd: &'a str,
        _session_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Option<ProjectInfo>, BackendError>> {
        async { Ok(None) }.boxed()
    }
}

pub struct NoopRemoteLinks;

impl RemoteLinks for NoopRemoteLinks {
    fn local_environment_id(&self) -> String {
        String::new()
    }

    fn idle_machines(&self, _allowed_envs: &[String]) -> Vec<String> {
        Vec::new()
    }

    fn resolve_machine<'a>(
        &'a self,
        selector: &'a str,
    ) -> BoxFuture<'a, Result<RemoteMachineRef, BackendError>> {
        let selector = selector.to_owned();
        async move {
            Err(BackendError::new(
                ErrorCode::Unavailable,
                format!("remote machine {selector} is not available"),
            )
            .with_reason("environment_offline"))
        }
        .boxed()
    }

    fn call<'a>(
        &'a self,
        environment_id: &'a str,
        _app: AppId,
        _method: &'a str,
        _params: Value,
    ) -> BoxFuture<'a, Result<Value, BackendError>> {
        let env_id = environment_id.to_owned();
        async move {
            Err(BackendError::new(
                ErrorCode::Unavailable,
                format!("remote machine {env_id} is not connected"),
            )
            .with_reason("environment_offline"))
        }
        .boxed()
    }
}

pub struct NoopResultDelivery;

impl ResultDelivery for NoopResultDelivery {
    fn job_ended<'a>(
        &'a self,
        _notice: JobResultNotice<'a>,
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        async { Ok(()) }.boxed()
    }
}

pub struct NoopBatteryReader;

impl BatteryReader for NoopBatteryReader {
    fn read(&self) -> io::Result<Option<BatteryReading>> {
        Ok(None)
    }
}

pub struct NoopAwakeKeeper;

impl AwakeKeeper for NoopAwakeKeeper {
    fn acquire(&self, _reason: &str) -> io::Result<Box<dyn Send + Sync>> {
        Ok(Box::new(()))
    }
}

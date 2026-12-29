mod lifecycle;
mod ops;
mod tool;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::jobs::{
    DeviceActiveParams, DeviceActiveResult, DeviceCloseParams, DeviceCloseResult, DeviceLeaseInfo,
    DeviceListParams, DeviceListResult, DeviceRunnerCloseParams, DeviceRunnerListParams,
    DevicesRunnerClose, DevicesRunnerList, JOBS_CAPABILITY,
};
use minicode_protocol::{AppId, Method};
use minicode_runtime::CallContext;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use self::tool::{simctl_list_available, validate_handle};
use crate::service::{Caller, JobsService};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum BootOwnership {
    Booting,
    Confirmed,
    Borrowed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedDeviceLease {
    handle: String,
    udid: String,
    name: String,
    runtime: String,
    agent_session: String,
    booted_by_us: bool,
    #[serde(default)]
    boot_state: Option<BootOwnership>,
}

impl PersistedDeviceLease {
    fn should_shut_down(&self) -> bool {
        match self.boot_state {
            Some(BootOwnership::Confirmed | BootOwnership::Booting) => true,
            Some(BootOwnership::Borrowed) => false,
            None => self.booted_by_us,
        }
    }
}

#[derive(Debug, Clone)]
struct RunnerDeviceLease {
    handle: String,
    app: AppId,
    owner_session_id: String,
    owner_origin_env: Option<String>,
    udid: String,
    name: String,
    runtime: String,
    agent_session: String,
    booted_by_us: bool,
    opened_at: i64,
    last_activity_at: i64,
    action_lock: Arc<Mutex<()>>,
    cancel: CancellationToken,
}

impl RunnerDeviceLease {
    fn to_wire(&self, machine_id: Option<String>, machine_name: Option<String>) -> DeviceLeaseInfo {
        DeviceLeaseInfo {
            handle: self.handle.clone(),
            udid: self.udid.clone(),
            name: self.name.clone(),
            runtime: self.runtime.clone(),
            machine_id,
            machine_name,
            session_id: self.owner_session_id.clone(),
            booted_by_us: self.booted_by_us,
            opened_at: self.opened_at,
            last_activity_at: self.last_activity_at,
        }
    }
}

#[derive(Debug, Clone)]
struct OriginDeviceBinding {
    handle: String,
    app: AppId,
    session_id: String,
    project_id: String,
    remote_env: String,
    machine_name: String,
    remote_handle: String,
    udid: String,
    name: String,
    runtime: String,
    booted_by_us: bool,
    opened_at: i64,
    last_activity_at: i64,
}

impl OriginDeviceBinding {
    fn to_wire(&self) -> DeviceLeaseInfo {
        DeviceLeaseInfo {
            handle: self.handle.clone(),
            udid: self.udid.clone(),
            name: self.name.clone(),
            runtime: self.runtime.clone(),
            machine_id: Some(self.remote_env.clone()),
            machine_name: Some(self.machine_name.clone()),
            session_id: self.session_id.clone(),
            booted_by_us: self.booted_by_us,
            opened_at: self.opened_at,
            last_activity_at: self.last_activity_at,
        }
    }
}

#[derive(Default)]
struct DevicesInner {
    runner_lease: Option<RunnerDeviceLease>,
    origin_handles: HashMap<String, OriginDeviceBinding>,
}

#[derive(Default)]
pub(crate) struct DevicesState {
    runner_lock: Arc<Mutex<()>>,
    sweep_running: AtomicBool,
    inner: Mutex<DevicesInner>,
}

impl DevicesState {
    pub(crate) async fn has_open_devices(&self) -> bool {
        let guard = self.inner.lock().await;
        guard.runner_lease.is_some() || !guard.origin_handles.is_empty()
    }
}

impl JobsService {
    pub(super) async fn require_remote_device_consent(
        &self,
        caller: &Caller,
        on: &str,
        cwd: Option<&str>,
    ) -> Result<(AppId, String, String, crate::ports::RemoteMachineRef), BackendError> {
        let Caller::Agent { app, session_id } = caller else {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "remote simulator control requires a live Minicode agent session",
            )
            .with_reason("needs_session"));
        };
        if self
            .ports
            .sessions
            .is_remote_child(*app, session_id)
            .await?
        {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "a remote child session uses simulators directly on its machine without --on",
            )
            .with_reason("remote_child"));
        }
        if !self.ports.sessions.is_full_access(*app, session_id).await? {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "remote simulator control requires a session in full-access mode",
            )
            .with_reason("needs_full_access"));
        }
        let remote = self.ports.remote.resolve_machine(on).await?;
        if !remote.connected {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!("machine {} is offline", remote.name),
            )
            .with_reason("environment_offline"));
        }
        if !remote.capabilities.iter().any(|cap| cap == JOBS_CAPABILITY) {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!("machine {} does not support jobs/devices", remote.name),
            )
            .with_reason("unsupported_remote"));
        }
        let cwd_text = cwd.unwrap_or("");
        let project = self
            .ports
            .projects
            .resolve_cwd(cwd_text, Some(session_id))
            .await?
            .ok_or_else(|| {
                BackendError::new(
                    ErrorCode::Forbidden,
                    "remote simulator control requires an open Minicode project allowed to use that machine",
                )
                .with_reason("project_not_allowed")
            })?;
        let allowed = self.store.allowed_machines(&project.id).await?;
        if !allowed.iter().any(|env| env == &remote.environment_id) {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                format!(
                    "project {} is not allowed to use {}",
                    project.id, remote.name
                ),
            )
            .with_reason("project_not_allowed"));
        }
        Ok((*app, session_id.clone(), project.id, remote))
    }

    pub(super) async fn require_runner_simulators_enabled(
        &self,
        ctx: &CallContext,
        app: Option<&AppId>,
    ) -> Result<AppId, BackendError> {
        let app = self.require_bridge(ctx, app)?;
        let enabled = self.live.lock().await.accept_simulators;
        if !enabled {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "remote simulators are turned off on this machine",
            )
            .with_reason("simulators_remote_disabled"));
        }
        Ok(app)
    }

    pub async fn devices_list(
        &self,
        ctx: &CallContext,
        params: DeviceListParams,
    ) -> Result<DeviceListResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        if let Some(on) = params.on.as_deref() {
            let (app, _sid, _proj, remote) = self
                .require_remote_device_consent(&caller, on, params.cwd.as_deref())
                .await?;
            let val = self
                .ports
                .remote
                .call(
                    &remote.environment_id,
                    app,
                    DevicesRunnerList::NAME,
                    json!(DeviceRunnerListParams { app: Some(app) }),
                )
                .await?;
            return serde_json::from_value(val).map_err(|e| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot decode devices.runner.list: {e}"),
                )
            });
        }
        if let Caller::Agent { app, session_id } = &caller
            && !self.ports.sessions.is_full_access(*app, session_id).await?
        {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "simulator control requires full-access mode",
            )
            .with_reason("needs_full_access"));
        }
        self.list_local_devices().await
    }

    pub async fn devices_runner_list(
        &self,
        ctx: &CallContext,
        params: DeviceRunnerListParams,
    ) -> Result<DeviceListResult, BackendError> {
        let _app = self
            .require_runner_simulators_enabled(ctx, params.app.as_ref())
            .await?;
        self.list_local_devices().await
    }

    async fn list_local_devices(&self) -> Result<DeviceListResult, BackendError> {
        let env = self.device_tool_env().await?;
        let devices = simctl_list_available(&env).await?;
        let active = self
            .devices
            .inner
            .lock()
            .await
            .runner_lease
            .as_ref()
            .map(|lease| lease.to_wire(None, None));
        Ok(DeviceListResult { devices, active })
    }

    pub async fn devices_close(
        &self,
        ctx: &CallContext,
        params: DeviceCloseParams,
    ) -> Result<DeviceCloseResult, BackendError> {
        validate_handle(&params.device)?;
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        let binding = self
            .devices
            .inner
            .lock()
            .await
            .origin_handles
            .get(&params.device)
            .cloned();
        if let Some(binding) = binding {
            let caller_session = match &caller {
                Caller::Agent { app, session_id } => {
                    if *app != binding.app || session_id != &binding.session_id {
                        return Err(BackendError::new(
                            ErrorCode::Forbidden,
                            "only the session that opened this simulator may close it",
                        )
                        .with_reason("device_owner"));
                    }
                    Some(session_id.clone())
                }
                Caller::Client { app, .. } => {
                    if *app != binding.app {
                        return Err(BackendError::new(
                            ErrorCode::NotFound,
                            format!("device {} was not found", params.device),
                        )
                        .with_reason("device_not_found"));
                    }
                    None
                }
            };
            let origin_env = self.ports.remote.local_environment_id();
            let val = self
                .ports
                .remote
                .call(
                    &binding.remote_env,
                    binding.app,
                    DevicesRunnerClose::NAME,
                    json!(DeviceRunnerCloseParams {
                        app: Some(binding.app),
                        origin_env,
                        session_id: caller_session,
                        device: binding.remote_handle.clone(),
                    }),
                )
                .await;
            return match val {
                Ok(v) => {
                    self.devices
                        .inner
                        .lock()
                        .await
                        .origin_handles
                        .remove(&params.device);
                    serde_json::from_value(v).map_err(|e| {
                        BackendError::new(
                            ErrorCode::Internal,
                            format!("cannot decode devices.runner.close: {e}"),
                        )
                    })
                }
                Err(error) if error.reason.as_deref() == Some("device_not_found") => {
                    self.devices
                        .inner
                        .lock()
                        .await
                        .origin_handles
                        .remove(&params.device);
                    Ok(DeviceCloseResult {
                        closed: true,
                        shut_down: false,
                        message: None,
                    })
                }
                Err(error) => Err(error),
            };
        }

        let (app, caller_session) = match &caller {
            Caller::Agent { app, session_id } => (*app, Some(session_id.as_str())),
            Caller::Client { app, .. } => (*app, None),
        };
        self.close_local_device(app, None, caller_session, &params.device)
            .await
    }

    pub async fn devices_runner_close(
        &self,
        ctx: &CallContext,
        params: DeviceRunnerCloseParams,
    ) -> Result<DeviceCloseResult, BackendError> {
        let app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_handle(&params.device)?;
        self.close_local_device(
            app,
            Some(params.origin_env.as_str()),
            params.session_id.as_deref(),
            &params.device,
        )
        .await
    }

    async fn close_local_device(
        &self,
        app: AppId,
        origin_env: Option<&str>,
        session_id: Option<&str>,
        handle: &str,
    ) -> Result<DeviceCloseResult, BackendError> {
        let _guard = self.devices.runner_lock.lock().await;
        let lease = {
            let inner = self.devices.inner.lock().await;
            let Some(current) = inner.runner_lease.as_ref() else {
                return Err(BackendError::new(
                    ErrorCode::NotFound,
                    format!("device {handle} is not open"),
                )
                .with_reason("device_not_found"));
            };
            if current.handle != handle || current.app != app {
                return Err(BackendError::new(
                    ErrorCode::NotFound,
                    format!("device {handle} is not open"),
                )
                .with_reason("device_not_found"));
            }
            if let Some(expected_origin) = origin_env
                && current.owner_origin_env.as_deref() != Some(expected_origin)
            {
                return Err(BackendError::new(
                    ErrorCode::Forbidden,
                    "only the owning machine may close this simulator",
                )
                .with_reason("device_owner"));
            }
            if let Some(sid) = session_id
                && current.owner_session_id != sid
            {
                return Err(BackendError::new(
                    ErrorCode::Forbidden,
                    "only the session that opened this simulator may close it",
                )
                .with_reason("device_owner"));
            }
            inner.runner_lease.clone()
        };
        let Some(lease) = lease else {
            return Ok(DeviceCloseResult {
                closed: false,
                shut_down: false,
                message: None,
            });
        };
        let closed_handle = lease.handle.clone();
        let result = self.release_runner_lease(lease).await;
        let mut inner = self.devices.inner.lock().await;
        if inner
            .runner_lease
            .as_ref()
            .is_some_and(|cur| cur.handle == closed_handle)
        {
            inner.runner_lease = None;
        }
        result
    }

    pub async fn devices_active(
        &self,
        ctx: &CallContext,
        params: DeviceActiveParams,
    ) -> Result<DeviceActiveResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        let app = caller.app();
        let inner = self.devices.inner.lock().await;
        let mut out = Vec::new();
        if let Some(lease) = &inner.runner_lease
            && lease.app == app
            && caller
                .session_id()
                .is_none_or(|sid| sid == lease.owner_session_id)
        {
            out.push(lease.to_wire(None, None));
        }
        for binding in inner.origin_handles.values() {
            if binding.app == app
                && caller
                    .session_id()
                    .is_none_or(|sid| sid == binding.session_id)
            {
                out.push(binding.to_wire());
            }
        }
        out.sort_by(|a, b| {
            a.opened_at
                .cmp(&b.opened_at)
                .then_with(|| a.handle.cmp(&b.handle))
        });
        Ok(DeviceActiveResult { devices: out })
    }

    pub async fn devices_runner_active(
        &self,
        ctx: &CallContext,
        params: DeviceActiveParams,
    ) -> Result<DeviceActiveResult, BackendError> {
        let app = self
            .require_runner_simulators_enabled(ctx, params.app.as_ref())
            .await?;
        let inner = self.devices.inner.lock().await;
        let mut out = Vec::new();
        if let Some(lease) = &inner.runner_lease
            && lease.app == app
        {
            out.push(lease.to_wire(None, None));
        }
        Ok(DeviceActiveResult { devices: out })
    }
}

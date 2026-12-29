mod lifecycle;
mod tool;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::jobs::{
    DeviceActionKind, DeviceActionParams, DeviceActionResult, DeviceActiveParams,
    DeviceActiveResult, DeviceCloseParams, DeviceCloseResult, DeviceLeaseInfo, DeviceListParams,
    DeviceListResult, DeviceOpenParams, DeviceOpenResult, DeviceRunnerActionParams,
    DeviceRunnerCloseParams, DeviceRunnerListParams, DeviceRunnerOpenParams, DevicesRunnerAction,
    DevicesRunnerClose, DevicesRunnerList, DevicesRunnerOpen, JOBS_CAPABILITY,
};
use minicode_protocol::{AppId, Method};
use minicode_runtime::CallContext;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Mutex;
use uuid::Uuid;

use self::tool::{
    execute_device_action, simctl_boot, simctl_list_available, simctl_shutdown,
    validate_device_action, validate_handle, validate_udid,
};
use crate::service::{Caller, JobsService};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedDeviceLease {
    handle: String,
    udid: String,
    name: String,
    runtime: String,
    agent_session: String,
    booted_by_us: bool,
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
    async fn require_remote_device_consent(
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

    async fn require_runner_simulators_enabled(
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
        let env = self.device_tool_env().await;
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

    pub async fn devices_open(
        &self,
        ctx: &CallContext,
        params: DeviceOpenParams,
    ) -> Result<DeviceOpenResult, BackendError> {
        validate_udid(&params.udid)?;
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        if let Some(on) = params.on.as_deref() {
            let (app, session_id, project_id, remote) = self
                .require_remote_device_consent(&caller, on, params.cwd.as_deref())
                .await?;
            let origin_env = self.ports.remote.local_environment_id();
            let val = self
                .ports
                .remote
                .call(
                    &remote.environment_id,
                    app,
                    DevicesRunnerOpen::NAME,
                    json!(DeviceRunnerOpenParams {
                        app: Some(app),
                        origin_env,
                        session_id: session_id.clone(),
                        udid: params.udid.clone(),
                    }),
                )
                .await?;
            let remote_opened: DeviceOpenResult = serde_json::from_value(val).map_err(|e| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot decode devices.runner.open: {e}"),
                )
            })?;
            let now = self.clock.now_ms();
            let mut inner = self.devices.inner.lock().await;
            if let Some(existing) = inner.origin_handles.values_mut().find(|b| {
                b.app == app
                    && b.session_id == session_id
                    && b.remote_env == remote.environment_id
                    && b.remote_handle == remote_opened.device
            }) {
                existing.project_id = project_id;
                existing.last_activity_at = now;
                let handle = existing.handle.clone();
                let info = existing.to_wire();
                return Ok(DeviceOpenResult {
                    device: handle,
                    info,
                });
            }
            let local_handle = format!("dev-{}", Uuid::now_v7());
            let binding = OriginDeviceBinding {
                handle: local_handle.clone(),
                app,
                session_id,
                project_id,
                remote_env: remote.environment_id.clone(),
                machine_name: remote.name.clone(),
                remote_handle: remote_opened.device,
                udid: remote_opened.info.udid,
                name: remote_opened.info.name,
                runtime: remote_opened.info.runtime,
                booted_by_us: remote_opened.info.booted_by_us,
                opened_at: now,
                last_activity_at: now,
            };
            let info = binding.to_wire();
            inner.origin_handles.insert(local_handle.clone(), binding);
            return Ok(DeviceOpenResult {
                device: local_handle,
                info,
            });
        }

        let (app, session_id) = match caller {
            Caller::Agent { app, session_id } => {
                if !self.ports.sessions.is_full_access(app, &session_id).await? {
                    return Err(BackendError::new(
                        ErrorCode::Forbidden,
                        "simulator control requires full-access mode",
                    )
                    .with_reason("needs_full_access"));
                }
                (app, session_id)
            }
            Caller::Client { app, .. } => (app, "client".to_owned()),
        };
        self.open_local_device(app, None, session_id, params.udid, false)
            .await
    }

    pub async fn devices_runner_open(
        &self,
        ctx: &CallContext,
        params: DeviceRunnerOpenParams,
    ) -> Result<DeviceOpenResult, BackendError> {
        let app = self
            .require_runner_simulators_enabled(ctx, params.app.as_ref())
            .await?;
        validate_udid(&params.udid)?;
        if params.origin_env.trim().is_empty() || params.session_id.trim().is_empty() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "originEnv and sessionId are required",
            ));
        }
        self.open_local_device(
            app,
            Some(params.origin_env),
            params.session_id,
            params.udid,
            true,
        )
        .await
    }

    async fn open_local_device(
        &self,
        app: AppId,
        origin_env: Option<String>,
        session_id: String,
        udid: String,
        require_remote_enabled: bool,
    ) -> Result<DeviceOpenResult, BackendError> {
        let _guard = self.devices.runner_lock.lock().await;
        if require_remote_enabled && !self.live.lock().await.accept_simulators {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "remote simulators are turned off on this machine",
            )
            .with_reason("simulators_remote_disabled"));
        }
        {
            let mut inner = self.devices.inner.lock().await;
            if let Some(existing) = inner.runner_lease.as_mut() {
                if existing.app == app
                    && existing.owner_origin_env == origin_env
                    && existing.owner_session_id == session_id
                    && existing.udid == udid
                {
                    existing.last_activity_at = self.clock.now_ms();
                    return Ok(DeviceOpenResult {
                        device: existing.handle.clone(),
                        info: existing.to_wire(None, None),
                    });
                }
                return Err(BackendError::new(
                    ErrorCode::Conflict,
                    format!(
                        "simulator {} is already held by session {}",
                        existing.udid, existing.owner_session_id
                    ),
                )
                .with_reason("device_held"));
            }
        }
        let env = self.device_tool_env().await;
        let available = simctl_list_available(&env).await?;
        let Some(sim) = available.into_iter().find(|d| d.udid == udid) else {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("simulator {udid} does not exist on this machine"),
            )
            .with_reason("device_not_found"));
        };
        let booted_by_us = !sim.booted;
        let now = self.clock.now_ms();
        let handle = format!("dev-{}", Uuid::now_v7());
        let agent_session = format!("mc-{handle}");
        let lease = RunnerDeviceLease {
            handle: handle.clone(),
            app,
            owner_session_id: session_id,
            owner_origin_env: origin_env,
            udid: sim.udid.clone(),
            name: sim.name,
            runtime: sim.runtime,
            agent_session,
            booted_by_us,
            opened_at: now,
            last_activity_at: now,
        };
        self.persist_device_lease(&lease)?;
        if booted_by_us && let Err(error) = simctl_boot(&sim.udid, &env).await {
            let _ = simctl_shutdown(&sim.udid, &env).await;
            self.remove_persisted_device_lease();
            return Err(error);
        }
        let info = lease.to_wire(None, None);
        self.devices.inner.lock().await.runner_lease = Some(lease);
        Ok(DeviceOpenResult {
            device: handle,
            info,
        })
    }

    pub async fn devices_action(
        &self,
        ctx: &CallContext,
        params: DeviceActionParams,
    ) -> Result<DeviceActionResult, BackendError> {
        validate_handle(&params.device)?;
        validate_device_action(&params.action)?;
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
                            "only the session that opened this simulator may control it",
                        )
                        .with_reason("device_owner"));
                    }
                    if !self.ports.sessions.is_full_access(*app, session_id).await? {
                        return Err(BackendError::new(
                            ErrorCode::Forbidden,
                            "remote simulator control requires a session in full-access mode",
                        )
                        .with_reason("needs_full_access"));
                    }
                    let allowed = self.store.allowed_machines(&binding.project_id).await?;
                    if !allowed.iter().any(|env| env == &binding.remote_env) {
                        return Err(BackendError::new(
                            ErrorCode::Forbidden,
                            format!(
                                "project {} is no longer allowed to use {}",
                                binding.project_id, binding.machine_name
                            ),
                        )
                        .with_reason("project_not_allowed"));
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
                    if !matches!(params.action, DeviceActionKind::Screenshot) {
                        return Err(BackendError::new(
                            ErrorCode::Forbidden,
                            "UI clients may only capture screenshots or close an open simulator",
                        )
                        .with_reason("device_owner"));
                    }
                    None
                }
            };
            let is_owner_action = caller_session.is_some();
            let origin_env = self.ports.remote.local_environment_id();
            let val = match self
                .ports
                .remote
                .call(
                    &binding.remote_env,
                    binding.app,
                    DevicesRunnerAction::NAME,
                    json!(DeviceRunnerActionParams {
                        app: Some(binding.app),
                        origin_env,
                        session_id: caller_session,
                        device: binding.remote_handle.clone(),
                        action: params.action,
                    }),
                )
                .await
            {
                Ok(val) => val,
                Err(error) if error.reason.as_deref() == Some("device_not_found") => {
                    self.devices
                        .inner
                        .lock()
                        .await
                        .origin_handles
                        .remove(&params.device);
                    return Err(error);
                }
                Err(error) => return Err(error),
            };
            let result: DeviceActionResult = serde_json::from_value(val).map_err(|e| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot decode devices.runner.action: {e}"),
                )
            })?;
            if is_owner_action {
                let now = self.clock.now_ms();
                if let Some(entry) = self
                    .devices
                    .inner
                    .lock()
                    .await
                    .origin_handles
                    .get_mut(&params.device)
                {
                    entry.last_activity_at = now;
                }
            }
            return Ok(result);
        }

        let (app, caller_session, client_screenshot_only) = match &caller {
            Caller::Agent { app, session_id } => {
                if !self.ports.sessions.is_full_access(*app, session_id).await? {
                    return Err(BackendError::new(
                        ErrorCode::Forbidden,
                        "simulator control requires full-access mode",
                    )
                    .with_reason("needs_full_access"));
                }
                (*app, Some(session_id.as_str()), false)
            }
            Caller::Client { app, .. } => (*app, None, true),
        };
        if client_screenshot_only && !matches!(params.action, DeviceActionKind::Screenshot) {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "UI clients may only capture screenshots or close an open simulator",
            )
            .with_reason("device_owner"));
        }
        self.run_local_device_action(app, None, caller_session, &params.device, params.action)
            .await
    }

    pub async fn devices_runner_action(
        &self,
        ctx: &CallContext,
        params: DeviceRunnerActionParams,
    ) -> Result<DeviceActionResult, BackendError> {
        let app = self
            .require_runner_simulators_enabled(ctx, params.app.as_ref())
            .await?;
        validate_handle(&params.device)?;
        validate_device_action(&params.action)?;
        if params.session_id.is_none() && !matches!(params.action, DeviceActionKind::Screenshot) {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "sessionId is required for simulator control actions",
            )
            .with_reason("device_owner"));
        }
        self.run_local_device_action(
            app,
            Some(params.origin_env.as_str()),
            params.session_id.as_deref(),
            &params.device,
            params.action,
        )
        .await
    }

    async fn run_local_device_action(
        &self,
        app: AppId,
        origin_env: Option<&str>,
        session_id: Option<&str>,
        handle: &str,
        action: DeviceActionKind,
    ) -> Result<DeviceActionResult, BackendError> {
        let lease = {
            let mut guard = self.devices.inner.lock().await;
            let Some(lease) = guard.runner_lease.as_mut() else {
                return Err(BackendError::new(
                    ErrorCode::NotFound,
                    format!("device {handle} is not open"),
                )
                .with_reason("device_not_found"));
            };
            if lease.handle != handle || lease.app != app {
                return Err(BackendError::new(
                    ErrorCode::NotFound,
                    format!("device {handle} is not open"),
                )
                .with_reason("device_not_found"));
            }
            if let Some(expected_origin) = origin_env
                && lease.owner_origin_env.as_deref() != Some(expected_origin)
            {
                return Err(BackendError::new(
                    ErrorCode::Forbidden,
                    "only the owning machine may control this simulator",
                )
                .with_reason("device_owner"));
            }
            if let Some(sid) = session_id {
                if lease.owner_session_id != sid {
                    return Err(BackendError::new(
                        ErrorCode::Forbidden,
                        "only the session that opened this simulator may control it",
                    )
                    .with_reason("device_owner"));
                }
                lease.last_activity_at = self.clock.now_ms();
            }
            lease.clone()
        };

        let resolved_install = if let DeviceActionKind::Install { job_id, path, .. } = &action {
            Some(
                self.resolve_collected_install_path(&lease, job_id, path)
                    .await?,
            )
        } else {
            None
        };
        let shots_dir = self
            .runtime
            .as_ref()
            .map(|rt| rt.jobs_root.join("device-shots"))
            .unwrap_or_else(std::env::temp_dir);
        let env = self.device_tool_env().await;
        execute_device_action(
            &lease.udid,
            &lease.agent_session,
            &shots_dir,
            &env,
            action,
            resolved_install.as_deref(),
        )
        .await
    }

    async fn resolve_collected_install_path(
        &self,
        lease: &RunnerDeviceLease,
        job_id: &str,
        rel_path: &str,
    ) -> Result<PathBuf, BackendError> {
        let Some(job) = self.store.get(job_id).await? else {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("job {job_id} was not found on this runner"),
            )
            .with_reason("job_not_found"));
        };
        if job.app != lease.app {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("job {job_id} was not found on this runner"),
            )
            .with_reason("job_not_found"));
        }
        if lease.owner_origin_env.is_some() && job.origin_env != lease.owner_origin_env {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                format!("job {job_id} does not belong to the calling machine"),
            )
            .with_reason("job_owner"));
        }
        let Some(files_dir) = self.job_files_dir(job_id) else {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("job {job_id} has no stored collected files"),
            )
            .with_reason("job_files_missing"));
        };
        let canonical_root = fs::canonicalize(&files_dir).map_err(|_| {
            BackendError::new(
                ErrorCode::NotFound,
                format!("job {job_id} has no stored collected files"),
            )
            .with_reason("job_files_missing")
        })?;
        let candidate = files_dir.join(Path::new(rel_path));
        let canonical_target = fs::canonicalize(&candidate).map_err(|_| {
            BackendError::new(
                ErrorCode::NotFound,
                format!("collected path {rel_path} was not found in job {job_id}"),
            )
            .with_reason("install_path_missing")
        })?;
        if !canonical_target.starts_with(&canonical_root) || canonical_target == canonical_root {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                format!("path {rel_path} escapes job {job_id}'s collected files"),
            )
            .with_reason("path_outside_job_files"));
        }
        Ok(canonical_target)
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
            let mut inner = self.devices.inner.lock().await;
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
            inner.runner_lease.take()
        };
        let Some(lease) = lease else {
            return Ok(DeviceCloseResult {
                closed: false,
                shut_down: false,
                message: None,
            });
        };
        self.release_runner_lease(lease).await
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

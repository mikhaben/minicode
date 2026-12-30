use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use minicode_kernel::EnvMap;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::Method;
use minicode_protocol::jobs::{DeviceCloseResult, DeviceRunnerCloseParams, DevicesRunnerClose};
use serde_json::json;

use super::tool::{agent_device_close, simctl_list_available, simctl_shutdown};
use super::{BootOwnership, OriginDeviceBinding, PersistedDeviceLease, RunnerDeviceLease};
use crate::policy::{DEVICE_ACTION_TIMEOUT, device_idle_timeout};
use crate::service::JobsService;

fn ensure_agent_device_state_dir(data_dir: &Path) -> Result<PathBuf, BackendError> {
    let jobs_dir = data_dir.join("jobs");
    fs::create_dir_all(&jobs_dir).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!(
                "cannot create jobs data dir {}: {error}",
                jobs_dir.display()
            ),
        )
    })?;
    let state_dir = jobs_dir.join("agent-device-state");
    let created = match fs::symlink_metadata(&state_dir) {
        Ok(_) => false,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            #[cfg(unix)]
            let res = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = fs::DirBuilder::new();
                builder.mode(0o700);
                builder.create(&state_dir)
            };
            #[cfg(not(unix))]
            let res = fs::create_dir(&state_dir);
            match res {
                Ok(()) => true,
                Err(create_err) if create_err.kind() == std::io::ErrorKind::AlreadyExists => false,
                Err(create_err) => {
                    return Err(BackendError::new(
                        ErrorCode::Internal,
                        format!(
                            "cannot create agent-device state dir {}: {create_err}",
                            state_dir.display()
                        ),
                    ));
                }
            }
        }
        Err(error) => {
            return Err(BackendError::new(
                ErrorCode::Internal,
                format!(
                    "cannot inspect agent-device state dir {}: {error}",
                    state_dir.display()
                ),
            ));
        }
    };
    let meta = fs::symlink_metadata(&state_dir).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!(
                "cannot inspect agent-device state dir {}: {error}",
                state_dir.display()
            ),
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(BackendError::new(
            ErrorCode::Internal,
            format!(
                "agent-device state path {} must be a private directory",
                state_dir.display()
            ),
        )
        .with_reason("invalid_device_state_dir"));
    }
    #[cfg(unix)]
    if !created {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o700)).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot set permissions on {}: {error}", state_dir.display()),
            )
        })?;
    }
    #[cfg(not(unix))]
    let _ = created;
    fs::canonicalize(&state_dir).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!(
                "cannot resolve agent-device state dir {}: {error}",
                state_dir.display()
            ),
        )
    })
}

impl JobsService {
    pub(super) async fn device_tool_env(&self) -> Result<EnvMap, BackendError> {
        let mut env = if let Some(rt) = &self.runtime {
            rt.login.get().await
        } else {
            EnvMap(std::env::vars_os().collect())
        };
        env.0
            .insert("AGENT_DEVICE_NO_UPDATE_NOTIFIER".into(), "1".into());
        if let Some(rt) = &self.runtime {
            let state_dir = ensure_agent_device_state_dir(&rt.data_dir)?;
            env.0
                .insert("AGENT_DEVICE_STATE_DIR".into(), state_dir.into_os_string());
        }
        Ok(env)
    }

    fn persisted_device_path(&self) -> Option<PathBuf> {
        self.runtime
            .as_ref()
            .map(|rt| rt.data_dir.join("jobs").join("active_device.json"))
    }

    pub(super) fn persist_device_lease(
        &self,
        lease: &RunnerDeviceLease,
        boot_state: BootOwnership,
    ) -> Result<(), BackendError> {
        let Some(path) = self.persisted_device_path() else {
            return Ok(());
        };
        let persisted = PersistedDeviceLease {
            handle: lease.handle.clone(),
            udid: lease.udid.clone(),
            name: lease.name.clone(),
            runtime: lease.runtime.clone(),
            agent_session: lease.agent_session.clone(),
            booted_by_us: lease.booted_by_us,
            boot_state: Some(boot_state),
        };
        let bytes = serde_json::to_vec(&persisted).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot encode device lease: {error}"),
            )
        })?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot create device state dir: {error}"),
                )
            })?;
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, bytes).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot write device lease {}: {error}", tmp.display()),
            )
        })?;
        fs::rename(&tmp, &path).map_err(|error| {
            let _ = fs::remove_file(&tmp);
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot save device lease {}: {error}", path.display()),
            )
        })?;
        Ok(())
    }

    pub(super) fn remove_persisted_device_lease(&self) {
        if let Some(path) = self.persisted_device_path() {
            let _ = fs::remove_file(path);
        }
    }

    pub(super) async fn retry_persisted_device_shutdown(
        &self,
        env: &EnvMap,
    ) -> Result<(), BackendError> {
        let Some(path) = self.persisted_device_path() else {
            return Ok(());
        };
        if !path.exists() {
            return Ok(());
        }
        let Ok(raw) = fs::read(&path) else {
            return Ok(());
        };
        if let Ok(persisted) = serde_json::from_slice::<PersistedDeviceLease>(&raw) {
            if persisted.boot_state == Some(BootOwnership::Booting) {
                tracing::warn!(
                    event = "jobs.device_boot_uncertain",
                    subsystem = "jobs",
                    udid = %persisted.udid,
                    "previous simulator boot never confirmed; releasing lease without shutting simulator down"
                );
            } else if persisted.should_shut_down() {
                agent_device_close(&persisted.udid, &persisted.agent_session, env).await;
                if let Err(error) = simctl_shutdown(&persisted.udid, env).await {
                    let vanished = simctl_list_available(env)
                        .await
                        .is_ok_and(|devices| !devices.iter().any(|d| d.udid == persisted.udid));
                    if !vanished {
                        return Err(BackendError::new(
                            ErrorCode::Unavailable,
                            format!(
                                "previous simulator {} still failed to shut down: {error}",
                                persisted.udid
                            ),
                        )
                        .with_reason("device_shutdown_pending"));
                    }
                }
            }
        }
        let _ = fs::remove_file(&path);
        Ok(())
    }

    pub(crate) fn spawn_recover_devices_on_boot(&self) {
        let Some(path) = self.persisted_device_path() else {
            return;
        };
        if !path.exists() {
            return;
        }
        let Ok(guard) = std::sync::Arc::clone(&self.devices.runner_lock).try_lock_owned() else {
            return;
        };
        let service = self.clone();
        tokio::spawn(async move {
            let _guard = guard;
            service.recover_devices_on_boot_locked().await;
        });
    }

    async fn recover_devices_on_boot_locked(&self) {
        let Some(path) = self.persisted_device_path() else {
            return;
        };
        let Ok(raw) = fs::read(&path) else {
            return;
        };
        let env = match self.device_tool_env().await {
            Ok(env) => env,
            Err(error) => {
                tracing::warn!(
                    event = "jobs.device_boot_env",
                    subsystem = "jobs",
                    %error,
                    "cannot prepare device tool environment during boot recovery"
                );
                return;
            }
        };
        let mut keep_record = false;
        if let Ok(persisted) = serde_json::from_slice::<PersistedDeviceLease>(&raw) {
            agent_device_close(&persisted.udid, &persisted.agent_session, &env).await;
            if persisted.boot_state == Some(BootOwnership::Booting) {
                tracing::warn!(
                    event = "jobs.device_boot_uncertain",
                    subsystem = "jobs",
                    udid = %persisted.udid,
                    "boot recovery found unconfirmed simulator boot; releasing lease without shutting simulator down"
                );
            } else if persisted.should_shut_down()
                && let Err(error) = simctl_shutdown(&persisted.udid, &env).await
            {
                let vanished = simctl_list_available(&env)
                    .await
                    .is_ok_and(|devices| !devices.iter().any(|d| d.udid == persisted.udid));
                if !vanished {
                    tracing::warn!(
                        event = "jobs.device_boot_shutdown",
                        subsystem = "jobs",
                        udid = %persisted.udid,
                        %error,
                        "boot recovery simulator shutdown failed; keeping lease record for next restart"
                    );
                    keep_record = true;
                }
            }
        }
        if !keep_record {
            let _ = fs::remove_file(&path);
        }
    }

    pub(super) async fn release_runner_lease(
        &self,
        lease: RunnerDeviceLease,
    ) -> Result<DeviceCloseResult, BackendError> {
        lease.cancel.cancel();
        let _ = tokio::time::timeout(DEVICE_ACTION_TIMEOUT, lease.action_lock.lock()).await;
        let env = self.device_tool_env().await?;
        agent_device_close(&lease.udid, &lease.agent_session, &env).await;
        let (shut_down, message, keep_record) = if lease.booted_by_us {
            match simctl_shutdown(&lease.udid, &env).await {
                Ok(()) => (true, None, false),
                Err(error) => {
                    tracing::warn!(
                        event = "jobs.device_shutdown",
                        subsystem = "jobs",
                        udid = %lease.udid,
                        %error,
                        "simulator shutdown failed"
                    );
                    (false, Some(error), true)
                }
            }
        } else {
            (false, None, false)
        };
        if !keep_record {
            self.remove_persisted_device_lease();
        }
        Ok(DeviceCloseResult {
            closed: true,
            shut_down,
            message,
        })
    }

    pub(crate) fn spawn_accept_simulators_disabled(&self) {
        let service = self.clone();
        tokio::spawn(async move {
            service.handle_accept_simulators_disabled().await;
        });
    }

    async fn handle_accept_simulators_disabled(&self) {
        let _guard = self.devices.runner_lock.lock().await;
        let lease = {
            let inner = self.devices.inner.lock().await;
            inner
                .runner_lease
                .as_ref()
                .filter(|lease| lease.owner_origin_env.is_some())
                .cloned()
        };
        if let Some(lease) = lease {
            let handle = lease.handle.clone();
            let _ = self.release_runner_lease(lease).await;
            let mut inner = self.devices.inner.lock().await;
            if inner
                .runner_lease
                .as_ref()
                .is_some_and(|cur| cur.handle == handle)
            {
                inner.runner_lease = None;
            }
        }
    }

    pub(crate) fn spawn_device_sweep(&self) {
        if self
            .devices
            .sweep_running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let service = self.clone();
        tokio::spawn(async move {
            service.sweep_devices().await;
            service
                .devices
                .sweep_running
                .store(false, Ordering::Release);
        });
    }

    pub(crate) async fn sweep_devices(&self) {
        let idle_ms = device_idle_timeout().as_millis() as i64;

        let runner_candidate = self.devices.inner.lock().await.runner_lease.clone();
        if let Some(lease) = runner_candidate {
            let now = self.clock.now_ms();
            let timed_out = now.saturating_sub(lease.last_activity_at) >= idle_ms;
            let local_session_dead =
                if lease.owner_origin_env.is_none() && lease.owner_session_id != "client" {
                    matches!(
                        self.ports
                            .sessions
                            .is_session_alive(lease.app, &lease.owner_session_id)
                            .await,
                        Ok(false)
                    )
                } else {
                    false
                };
            if timed_out || local_session_dead {
                let _guard = self.devices.runner_lock.lock().await;
                let now_check = self.clock.now_ms();
                let expired = {
                    let inner = self.devices.inner.lock().await;
                    inner
                        .runner_lease
                        .as_ref()
                        .filter(|cur| {
                            cur.handle == lease.handle
                                && (local_session_dead
                                    || now_check.saturating_sub(cur.last_activity_at) >= idle_ms)
                        })
                        .cloned()
                };
                if let Some(expired) = expired {
                    let handle = expired.handle.clone();
                    if let Err(error) = self.release_runner_lease(expired).await {
                        tracing::warn!(
                            event = "jobs.device_idle_release",
                            subsystem = "jobs",
                            %error,
                            handle = %handle,
                            "runner idle device release failed"
                        );
                    }
                    let mut inner = self.devices.inner.lock().await;
                    if inner
                        .runner_lease
                        .as_ref()
                        .is_some_and(|cur| cur.handle == handle)
                    {
                        inner.runner_lease = None;
                    }
                }
            }
        }

        let origin_bindings: Vec<OriginDeviceBinding> = self
            .devices
            .inner
            .lock()
            .await
            .origin_handles
            .values()
            .cloned()
            .collect();
        for binding in origin_bindings {
            let now = self.clock.now_ms();
            let timed_out = now.saturating_sub(binding.last_activity_at) >= idle_ms;
            let session_dead = matches!(
                self.ports
                    .sessions
                    .is_session_alive(binding.app, &binding.session_id)
                    .await,
                Ok(false)
            );
            if timed_out || session_dead {
                let origin_env = self.ports.remote.local_environment_id();
                let res = self
                    .ports
                    .remote
                    .call(
                        &binding.remote_env,
                        binding.app,
                        DevicesRunnerClose::NAME,
                        json!(DeviceRunnerCloseParams {
                            app: Some(binding.app),
                            origin_env,
                            session_id: Some(binding.session_id.clone()),
                            device: binding.remote_handle.clone(),
                        }),
                    )
                    .await;
                let should_drop = match res {
                    Ok(_) => true,
                    Err(error) if error.reason.as_deref() == Some("device_not_found") => true,
                    Err(error) if error.reason.as_deref() == Some("environment_offline") => {
                        tracing::warn!(
                            event = "jobs.device_sweep_offline",
                            subsystem = "jobs",
                            %error,
                            handle = %binding.handle,
                            "origin sweep close saw runner offline"
                        );
                        timed_out
                    }
                    Err(error) => {
                        tracing::warn!(
                            event = "jobs.device_sweep_close",
                            subsystem = "jobs",
                            %error,
                            handle = %binding.handle,
                            "origin sweep close failed"
                        );
                        false
                    }
                };
                if should_drop {
                    let mut inner = self.devices.inner.lock().await;
                    if inner
                        .origin_handles
                        .get(&binding.handle)
                        .is_some_and(|cur| {
                            cur.remote_handle == binding.remote_handle
                                && (session_dead
                                    || self.clock.now_ms().saturating_sub(cur.last_activity_at)
                                        >= idle_ms)
                        })
                    {
                        inner.origin_handles.remove(&binding.handle);
                    }
                }
            }
        }
    }
}

use std::fs;
use std::path::PathBuf;

use minicode_kernel::error::BackendError;
use minicode_protocol::Method;
use minicode_protocol::jobs::{DeviceCloseResult, DeviceRunnerCloseParams, DevicesRunnerClose};
use serde_json::json;

use super::tool::{agent_device_close, simctl_shutdown};
use super::{OriginDeviceBinding, PersistedDeviceLease, RunnerDeviceLease};
use crate::policy::device_idle_timeout;
use crate::service::JobsService;

impl JobsService {
    fn persisted_device_path(&self) -> Option<PathBuf> {
        self.runtime
            .as_ref()
            .map(|rt| rt.jobs_root.join("active_device.json"))
    }

    pub(super) fn persist_device_lease(&self, lease: &RunnerDeviceLease) {
        let Some(path) = self.persisted_device_path() else {
            return;
        };
        let persisted = PersistedDeviceLease {
            handle: lease.handle.clone(),
            udid: lease.udid.clone(),
            name: lease.name.clone(),
            runtime: lease.runtime.clone(),
            agent_session: lease.agent_session.clone(),
            booted_by_us: lease.booted_by_us,
        };
        let Ok(bytes) = serde_json::to_vec(&persisted) else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, bytes).is_ok() {
            let _ = fs::rename(&tmp, &path);
        }
    }

    fn remove_persisted_device_lease(&self) {
        if let Some(path) = self.persisted_device_path() {
            let _ = fs::remove_file(path);
        }
    }

    pub(crate) async fn recover_devices_on_boot(&self) {
        let Some(path) = self.persisted_device_path() else {
            return;
        };
        let Ok(raw) = fs::read(&path) else {
            return;
        };
        let _ = fs::remove_file(&path);
        if let Ok(persisted) = serde_json::from_slice::<PersistedDeviceLease>(&raw) {
            agent_device_close(&persisted.udid, &persisted.agent_session).await;
            if persisted.booted_by_us {
                simctl_shutdown(&persisted.udid).await;
            }
        }
    }

    pub(super) async fn release_runner_lease(
        &self,
        lease: RunnerDeviceLease,
    ) -> Result<DeviceCloseResult, BackendError> {
        agent_device_close(&lease.udid, &lease.agent_session).await;
        let shut_down = if lease.booted_by_us {
            simctl_shutdown(&lease.udid).await;
            true
        } else {
            false
        };
        self.remove_persisted_device_lease();
        Ok(DeviceCloseResult {
            closed: true,
            shut_down,
        })
    }

    pub(crate) async fn handle_accept_simulators_disabled(&self) {
        let _guard = self.devices.runner_lock.lock().await;
        let taken = {
            let mut inner = self.devices.inner.lock().await;
            if inner
                .runner_lease
                .as_ref()
                .is_some_and(|lease| lease.owner_origin_env.is_some())
            {
                inner.runner_lease.take()
            } else {
                None
            }
        };
        if let Some(lease) = taken {
            let _ = self.release_runner_lease(lease).await;
        }
    }

    pub(crate) async fn sweep_devices(&self) {
        let now = self.clock.now_ms();
        let idle_ms = device_idle_timeout().as_millis() as i64;

        let runner_candidate = self.devices.inner.lock().await.runner_lease.clone();
        if let Some(lease) = runner_candidate {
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
                let taken = {
                    let mut inner = self.devices.inner.lock().await;
                    if inner
                        .runner_lease
                        .as_ref()
                        .is_some_and(|cur| cur.handle == lease.handle)
                    {
                        inner.runner_lease.take()
                    } else {
                        None
                    }
                };
                if let Some(expired) = taken {
                    let _ = self.release_runner_lease(expired).await;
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
                let _ = self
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
                self.devices
                    .inner
                    .lock()
                    .await
                    .origin_handles
                    .remove(&binding.handle);
            }
        }
    }
}

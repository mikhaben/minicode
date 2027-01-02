use super::*;

impl RemoteService {
    pub(super) async fn local_host(&self, stored: &StoredMachine) -> Option<LocalHost> {
        {
            let mut state = self.state();
            if state.saved_next.remove(&stored.id) || state.passwords.contains_key(&stored.id) {
                return None;
            }
        }
        if !lan::serves(&stored.target) {
            return None;
        }
        match self.inner.machines.local_host(&stored.environment_id).await {
            Ok(name) => LocalHost::parse(&name?),
            Err(error) => {
                tracing::warn!(
                    event = "remote.reconnect",
                    subsystem = "remote",
                    outcome = "error",
                    machine = %stored.id,
                    error_kind = %error.cause(),
                    "cannot read the machine's local name, so its saved address is used: {}",
                    error.message
                );
                None
            }
        }
    }

    pub(super) async fn local_link(
        &self,
        stored: &StoredMachine,
        host: &LocalHost,
        connection: &SshConnection,
        cancel: &CancellationToken,
    ) -> Option<Result<(), BackendError>> {
        let id = stored.id.as_str();
        let opened = self
            .inner
            .runner
            .spawn_local_bridge(connection, &stored.ssh, host, cancel)
            .await;
        let failed = match opened {
            Ok(None) => None,
            Ok(Some(opened)) => match self.link_saved(stored, opened, cancel).await {
                Ok(()) => {
                    tracing::info!(
                        event = "remote.reconnect",
                        subsystem = "remote",
                        outcome = "local",
                        machine = %id,
                        "the machine's bridge opened over the local network"
                    );
                    return Some(Ok(()));
                }
                Err(error) if error.reason.as_deref() == Some("environment_changed") => Some(error),
                Err(error) => return Some(Err(error)),
            },
            Err(error) => {
                if let Some(why) = error.unconfirmed() {
                    self.blocked(id, 0, why);
                }
                Some(error.to_backend("The local connection"))
            }
        };
        if let Some(refusal) = self.cleanup_refusal(id) {
            return Some(Err(refusal));
        }
        if cancel.is_cancelled() {
            return Some(Err(reconnect_cancelled()));
        }
        if let Some(error) = failed {
            tracing::info!(
                event = "remote.reconnect",
                subsystem = "remote",
                outcome = "local_failed",
                machine = %id,
                error_kind = %error.cause(),
                "the machine didn't answer over the local network; trying its saved address: {}",
                error.message
            );
        }
        None
    }

    pub(super) async fn learn_local_host(
        self,
        machine_id: String,
        client: Client,
        close: CancellationToken,
    ) {
        let learned = match describe_on(&client, &close).await {
            Ok(described) => match LocalHost::of(&described) {
                Some(host) => {
                    self.inner
                        .machines
                        .learn_local_host(&machine_id, &described.environment_id, host.as_str())
                        .await
                }
                None => return,
            },
            Err(_) if close.is_cancelled() => return,
            Err(error) => Err(error),
        };
        if let Err(error) = learned {
            tracing::info!(
                event = "remote.reconnect",
                subsystem = "remote",
                outcome = "error",
                machine = %machine_id,
                error_kind = %error.cause(),
                "cannot learn the machine's local name: {}",
                error.message
            );
        }
    }
}

use super::*;

impl RemoteService {
    #[allow(
        clippy::too_many_arguments,
        reason = "one link's parts, each used once"
    )]
    pub(super) async fn link(
        &self,
        machine_id: &str,
        name: &str,
        client: Client,
        owner: BridgeOwner,
        build: String,
        protocol: u32,
        by: By<'_>,
    ) -> Result<(), BackendError> {
        let previous = {
            let mut state = self.state();
            self.may_link(&state, machine_id, by)
                .map(|()| state.links.remove(machine_id))
        };
        let previous = match previous {
            Ok(previous) => previous,
            Err(refused) => {
                return Err(self
                    .close_bridge_of(machine_id, refused, client, owner)
                    .await);
            }
        };
        if let Some(previous) = previous {
            previous.close.cancel();
            previous.finished.cancelled().await;
            if let Some(refused) = self.cleanup_refusal(machine_id) {
                return Err(self
                    .close_bridge_of(machine_id, refused, client, owner)
                    .await);
            }
        }
        let refused = {
            let mut state = self.state();
            match self.may_link(&state, machine_id, by) {
                Err(refused) => Some((refused, client, owner)),
                Ok(()) => {
                    state.next_link += 1;
                    let id = state.next_link;
                    let welcome = client.welcome();
                    tracing::info!(
                        event = "remote.link.opened",
                        outcome = "ok",
                        link_id = id,
                        env = welcome.environment_id.as_str(),
                        upstream_boot_id = welcome.boot_id.as_str(),
                        upstream_connection_id = welcome.connection_id.as_deref(),
                    );
                    let running = Running {
                        build,
                        protocol,
                        version: welcome.version.clone(),
                        stamp: welcome.stamp.clone(),
                    };
                    let close = CancellationToken::new();
                    let finished = CancellationToken::new();
                    let task = tokio::spawn(own_link(
                        self.clone(),
                        machine_id.to_owned(),
                        name.to_owned(),
                        id,
                        client.clone(),
                        owner,
                        close.clone(),
                        finished.clone(),
                    ));
                    let learning = lan::supported().then(|| {
                        self.clone().learn_local_host(
                            machine_id.to_owned(),
                            client.clone(),
                            close.clone(),
                        )
                    });
                    state.parked.remove(machine_id);
                    state.links.insert(
                        machine_id.to_owned(),
                        Link {
                            id,
                            name: name.to_owned(),
                            client,
                            running,
                            close,
                            finished,
                        },
                    );
                    state.tasks.retain(|task| !task.is_finished());
                    state.tasks.push(task);
                    if let Some(learning) = learning {
                        state.tasks.push(tokio::spawn(learning));
                    }
                    None
                }
            }
        };
        if let Some((refused, client, owner)) = refused {
            return Err(self
                .close_bridge_of(machine_id, refused, client, owner)
                .await);
        }
        self.changed();
        Ok(())
    }

    pub(super) fn may_link(
        &self,
        state: &State,
        machine_id: &str,
        by: By<'_>,
    ) -> Result<(), BackendError> {
        if state.removing.contains(machine_id) {
            return Err(gone());
        }
        if state.disconnected.contains(machine_id) {
            return Err(disconnected());
        }
        self.available(state)?;
        match by {
            By::Setup => {
                if state
                    .active
                    .as_ref()
                    .is_some_and(|active| active.cancel.is_cancelled())
                {
                    return Err(cancelled());
                }
            }
            By::Keeper(cancel) => {
                let setup = state
                    .active
                    .as_ref()
                    .is_some_and(|active| active.machine_id.as_deref() == Some(machine_id));
                if cancel.is_cancelled() || setup || state.links.contains_key(machine_id) {
                    return Err(reconnect_cancelled());
                }
            }
        }
        Ok(())
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "one link's parts, each used once"
)]
pub(super) async fn own_link(
    service: RemoteService,
    machine_id: String,
    name: String,
    id: u64,
    client: Client,
    owner: BridgeOwner,
    close: CancellationToken,
    finished: CancellationToken,
) {
    let mut connection = client.state();
    let mut printed = owner.printed();
    let mut warned = false;
    loop {
        if !warned && owner.stderr().contains(BRIDGE_DETACHED_WARNING) {
            warned = true;
            tracing::warn!(
                event = "remote.detached_start",
                subsystem = "remote",
                machine = %machine_id,
                "{name} has no login service, so its bridge started a detached daemon, which \
                 ends with the SSH login where the system kills user processes at logout; run \
                 machines.update for it"
            );
        }
        let ended = matches!(
            *connection.borrow_and_update(),
            ConnectionState::Closed { .. } | ConnectionState::Failed { .. }
        );
        if ended {
            break;
        }
        tokio::select! {
            biased;
            () = close.cancelled() => break,
            changed = connection.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            seen = printed.changed(), if !warned => {
                if seen.is_err() {
                    warned = true;
                }
            }
        }
    }
    tracing::info!(
        event = "remote.link.closed",
        outcome = if close.is_cancelled() {
            "closed"
        } else {
            "dropped"
        },
        link_id = id,
    );
    let forgotten = service.forget_link(&machine_id, id, &finished);
    if forgotten {
        service.publish().await;
    }
    client.close();
    client.closed().await;
    drop(client);
    let stderr = owner.stderr();
    let cleanup = owner.close().await;
    service.closed_link(&machine_id, id, &cleanup);
    if let Err(cleanup) = &cleanup {
        tracing::error!(
            event = "remote.bridge_cleanup",
            subsystem = "remote",
            outcome = "error",
            machine = %machine_id,
            "{name}'s bridge SSH tree couldn't be confirmed gone: {cleanup}; it printed \
             {stderr:?}; no new connection starts beside it until the daemon restarts or the \
             machine is removed"
        );
    } else {
        tracing::info!(
            event = "remote.bridge_closed",
            subsystem = "remote",
            outcome = "ok",
            machine = %machine_id,
            "{name}'s bridge closed"
        );
    }
    finished.cancel();
}

pub(super) async fn describe_on(
    client: &Client,
    cancel: &CancellationToken,
) -> Result<minicode_protocol::backend::BackendDescription, BackendError> {
    let call = tokio::time::timeout(RPC_WITHIN, client.call::<BackendDescribe>(NoParams {}));
    let described = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(cancelled()),
        described = call => described,
    };
    let described = described.map_err(|_| {
        BackendError::new(
            ErrorCode::Timeout,
            format!(
                "the machine's daemon didn't describe itself within remote_rpc_ms={}",
                RPC_WITHIN.as_millis()
            ),
        )
        .with_reason("remote_rpc_timeout")
    })?;
    described.map_err(|error| match error {
        minicode_client::CallError::Server(error) => error,
        other => BackendError::new(
            ErrorCode::Unavailable,
            format!("the machine's daemon didn't describe itself: {other}"),
        )
        .with_reason("machine_offline"),
    })
}

use super::*;

impl RemoteService {
    pub(super) async fn unpark(&self, id: Option<&str>) {
        let woke = {
            let mut state = self.state();
            match id {
                Some(id) => state.parked.remove(id).is_some(),
                None => !std::mem::take(&mut state.parked).is_empty(),
            }
        };
        if woke {
            self.changed();
            self.publish().await;
        }
    }

    pub(super) async fn park(&self, id: &str, problem: MachineProblem) {
        {
            let mut state = self.state();
            let setup = state
                .active
                .as_ref()
                .is_some_and(|active| active.machine_id.as_deref() == Some(id));
            if setup || state.removing.contains(id) {
                return;
            }
            state.parked.insert(id.to_owned(), problem);
        }
        self.publish().await;
    }

    pub(super) fn keep(&self, id: &str) {
        let mut state = self.state();
        if state.closed || state.removing.contains(id) || state.keepers.contains_key(id) {
            return;
        }
        let stop = self.inner.stop.child_token();
        let task = tokio::spawn(self.clone().keeper(id.to_owned(), stop.clone()));
        state.keepers.insert(id.to_owned(), Keeper { stop, task });
    }

    pub(super) async fn keeper(self, id: String, stop: CancellationToken) {
        let mut changed = self.inner.changed.subscribe();
        let mut attached = self.inner.attached.subscribe();
        let connection = SshConnection::default();
        let mut ceiling: Option<Duration> = None;
        loop {
            let attempt = loop {
                match self.turn(&id, &stop) {
                    Turn::Stop => return,
                    Turn::Go(attempt) => break attempt,
                    Turn::Wait => {}
                }
                tokio::select! {
                    biased;
                    () = stop.cancelled() => return,
                    seen = changed.changed() => if seen.is_err() { return },
                }
            };
            attached.borrow_and_update();
            let opened = self.attempt(&id, &connection, &attempt.cancel).await;
            self.state().attempts.remove(&id);
            attempt.finished.cancel();
            self.changed();
            let next = ceiling.map_or(RETRY_FIRST, |ceiling| (ceiling * 2).min(RETRY_MAX));
            let wait = retry_wait(next);
            match opened {
                Ok(()) => {
                    let since = tokio::time::Instant::now();
                    if !self.while_linked(&id, &stop, &mut changed).await {
                        return;
                    }
                    let up = since.elapsed();
                    if up >= STABLE_AFTER {
                        ceiling = None;
                        continue;
                    }
                    self.state().saved_next.insert(id.clone());
                    tracing::info!(
                        event = "remote.reconnect",
                        subsystem = "remote",
                        outcome = "closed",
                        machine = %id,
                        "the machine's bridge closed after {} ms; trying again in {} ms",
                        up.as_millis(),
                        wait.as_millis()
                    );
                }
                Err(error) => {
                    if !self.record_attempt_failure(&id, &error).await {
                        ceiling = None;
                        continue;
                    }
                    tracing::info!(
                        event = "remote.reconnect",
                        subsystem = "remote",
                        outcome = "error",
                        machine = %id,
                        error_kind = %error.cause(),
                        "the machine's bridge didn't open; trying again in {} ms: {}",
                        wait.as_millis(),
                        error.message
                    );
                }
            }
            ceiling = Some(next);
            match retry_pause(&stop, &mut attached, wait).await {
                None => return,
                Some(true) => ceiling = None,
                Some(false) => {}
            }
        }
    }

    pub(super) async fn while_linked(
        &self,
        id: &str,
        stop: &CancellationToken,
        changed: &mut watch::Receiver<()>,
    ) -> bool {
        while self.state().links.contains_key(id) {
            tokio::select! {
                biased;
                () = stop.cancelled() => return false,
                seen = changed.changed() => if seen.is_err() { return false },
            }
        }
        true
    }

    pub(super) fn turn(&self, id: &str, stop: &CancellationToken) -> Turn {
        let mut state = self.state();
        if stop.is_cancelled() || state.closed || state.removing.contains(id) {
            return Turn::Stop;
        }
        let busy = self.available(&state).is_err()
            || state.disconnected.contains(id)
            || state.parked.get(id).is_some_and(update::blocks_keeper)
            || state.links.contains_key(id)
            || state.closing.contains_key(id)
            || state
                .active
                .as_ref()
                .is_some_and(|active| active.machine_id.as_deref() == Some(id));
        if busy {
            return Turn::Wait;
        }
        let attempt = Attempt {
            cancel: stop.child_token(),
            finished: CancellationToken::new(),
        };
        state.attempts.insert(id.to_owned(), attempt.clone());
        Turn::Go(attempt)
    }

    pub(super) async fn attempt_link(
        &self,
        id: &str,
        connection: &SshConnection,
        cancel: &CancellationToken,
    ) -> Result<(), BackendError> {
        let stored = self.inner.machines.stored(id).await?;
        if lan::supported()
            && let Some(host) = self.local_host(&stored).await
            && let Some(settled) = self.local_link(&stored, &host, connection, cancel).await
        {
            return settled;
        }
        let held = self.state().passwords.get(id).cloned();
        let gave = held.is_some();
        let opened = self
            .inner
            .runner
            .spawn_bridge(
                connection,
                &stored.ssh,
                held.clone().map(Answers::Held),
                cancel,
            )
            .await;
        let opened = match opened {
            Ok(opened) => opened,
            Err(error) => {
                if let Some(cleanup) = &error.cleanup {
                    self.blocked(id, 0, cleanup);
                }
                let error = error.to_backend("The bridge");
                self.forget_refused(id, gave, &error);
                return Err(error);
            }
        };
        let welcome = opened.client.welcome();
        let remote = BuildOrder {
            version: welcome.version.clone(),
            committed_at: welcome.stamp.as_ref().map(|stamp| stamp.committed_at),
        };
        self.link_saved(&stored, opened, cancel).await?;
        let _ = self
            .auto_update(id, &stored.ssh, connection, held, Some(&remote), cancel)
            .await;
        Ok(())
    }

    pub(super) async fn link_saved(
        &self,
        stored: &StoredMachine,
        opened: OpenedBridge,
        cancel: &CancellationToken,
    ) -> Result<(), BackendError> {
        let OpenedBridge { client, owner } = opened;
        let welcome = client.welcome().clone();
        if welcome.environment_id != stored.environment_id {
            let error = BackendError::new(
                ErrorCode::Conflict,
                format!(
                    "{} answered as environment {} where {} was saved; set it up again",
                    stored.name, welcome.environment_id, stored.environment_id
                ),
            )
            .with_reason("environment_changed");
            return Err(self.close_bridge_of(&stored.id, error, client, owner).await);
        }
        let linked = self
            .link(
                &stored.id,
                &stored.name,
                client,
                owner,
                welcome.build,
                welcome.protocol,
                By::Keeper(cancel),
            )
            .await;
        self.publish().await;
        linked
    }

    pub(super) async fn update_mode(&self) -> MachineUpdateMode {
        match self
            .inner
            .settings
            .values(vec![SettingKey::MachinesUpdateMode])
            .await
        {
            Ok(values) => values
                .into_iter()
                .find_map(|change| match change {
                    SettingChange::MachinesUpdateMode(mode) => Some(mode),
                    _ => None,
                })
                .unwrap_or_default(),
            Err(error) => {
                tracing::warn!(
                    event = "remote.auto_update",
                    subsystem = "remote",
                    outcome = "error",
                    error_kind = %error.cause(),
                    "cannot read machines.updateMode, so nothing updates on its own: {}",
                    error.message
                );
                MachineUpdateMode::Manual
            }
        }
    }

    pub(super) fn forget_refused(&self, id: &str, gave: bool, error: &BackendError) {
        if gave && error.reason.as_deref() == Some("ssh_auth_refused") {
            self.state().passwords.remove(id);
        }
    }

    pub(super) fn hold(&self, id: &str, accepted: Option<Password>, cancel: &CancellationToken) {
        let mut state = self.state();
        state.passwords.remove(id);
        if let Some(password) = accepted
            && !cancel.is_cancelled()
            && !state.removing.contains(id)
            && !state.disconnected.contains(id)
        {
            state.passwords.insert(id.to_owned(), password);
        }
    }

    pub(super) async fn close_bridge_of(
        &self,
        id: &str,
        error: BackendError,
        client: Client,
        owner: BridgeOwner,
    ) -> BackendError {
        drop(client);
        match owner.close().await {
            Ok(()) => error,
            Err(cleanup) => {
                self.blocked(id, 0, &cleanup);
                with_cleanup(error, &cleanup)
            }
        }
    }

    pub(super) async fn close_setup_bridge(
        &self,
        machine: Option<&str>,
        error: BackendError,
        client: Client,
        owner: BridgeOwner,
    ) -> BackendError {
        match machine {
            Some(id) => self.close_bridge_of(id, error, client, owner).await,
            None => close_bridge(error, client, owner).await,
        }
    }

    pub(super) fn block_unconfirmed(&self, machine: Option<&str>, error: &SshError) {
        if let (Some(id), Some(cleanup)) = (machine, &error.cleanup) {
            self.blocked(id, 0, cleanup);
        }
    }

    pub(super) fn blocked(&self, id: &str, incarnation: u64, why: &str) {
        tracing::error!(
            event = "remote.ssh_cleanup_unconfirmed",
            subsystem = "remote",
            outcome = "error",
            machine = %id,
            "the machine's SSH tree couldn't be confirmed gone: {why}; no new connection starts \
             beside it until the daemon restarts or the machine is removed"
        );
        let finished = CancellationToken::new();
        finished.cancel();
        self.state().closing.insert(
            id.to_owned(),
            Closing {
                incarnation,
                finished,
                failed: Some(why.to_owned()),
            },
        );
        self.changed();
    }

    pub(super) fn cleanup_refusal(&self, id: &str) -> Option<BackendError> {
        let state = self.state();
        let why = state.closing.get(id)?.failed.as_ref()?;
        Some(
            BackendError::new(
                ErrorCode::Unavailable,
                format!(
                    "the machine's previous SSH connection couldn't be confirmed stopped ({why}), \
                     so no new one starts beside it; restart the daemon once it is gone, or \
                     remove the machine"
                ),
            )
            .with_reason("ssh_cleanup_unconfirmed"),
        )
    }

    pub fn connected_links(&self) -> Vec<ConnectedLink> {
        self.state()
            .links
            .iter()
            .map(|(machine_id, link)| ConnectedLink {
                machine_id: machine_id.clone(),
                environment_id: link.client.welcome().environment_id.clone(),
                name: link.name.clone(),
                incarnation: link.id,
                client: link.client.clone(),
            })
            .collect()
    }

    pub async fn link_of(&self, env: &str) -> Result<ConnectedLink, BackendError> {
        if let Some(link) = self.connected_links().into_iter().find(|link| {
            link.environment_id == env && !self.state().disconnected.contains(&link.machine_id)
        }) {
            return Ok(link);
        }
        let saved = self.inner.machines.list().await?;
        match saved.iter().find(|machine| machine.environment_id == env) {
            Some(machine) if machine.disconnected_at.is_some() => Err(BackendError::new(
                ErrorCode::Unavailable,
                format!("{} is disconnected; connect it first", machine.name),
            )
            .with_reason(ENVIRONMENT_OFFLINE)),
            Some(machine) => Err(BackendError::new(
                ErrorCode::Unavailable,
                format!("{} is offline: it has no bridge", machine.name),
            )
            .with_reason(ENVIRONMENT_OFFLINE)),
            None => Err(BackendError::new(
                ErrorCode::NotFound,
                format!("no saved machine serves environment {env}"),
            )
            .with_reason(UNKNOWN_ENVIRONMENT)),
        }
    }

    pub fn link_changes(&self) -> watch::Receiver<()> {
        self.inner.changed.subscribe()
    }

    pub(crate) fn close_link(&self, machine_id: &str, incarnation: u64) {
        let state = self.state();
        if let Some(link) = state.links.get(machine_id)
            && link.id == incarnation
        {
            link.close.cancel();
        }
    }

    pub(super) fn available(&self, state: &State) -> Result<(), BackendError> {
        if state.closed {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                "Remote machines are stopping with the daemon",
            )
            .with_reason("remote_stopping"));
        }
        if self.inner.namespace == Namespace::Dev
            && self.started().is_none_or(|started| {
                started
                    .requests
                    .attached(None)
                    .iter()
                    .all(|client| !client.kind.is_interactive())
            })
        {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                "Remote connections require an attached desktop in dev",
            )
            .with_reason("remote_inactive"));
        }
        Ok(())
    }
}

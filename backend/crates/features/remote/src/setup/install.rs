use super::*;

impl RemoteService {
    pub(crate) async fn setup(
        &self,
        caller: Caller,
        target: SshTarget,
        name: String,
        existing: Option<String>,
        intent: update::InstallIntent<'static>,
    ) -> Result<SshSetupResult, BackendError> {
        let job_id = caller.route.job_id.clone();
        let (reply, replied) = oneshot::channel();
        let woke = {
            let mut state = self.state();
            self.available(&state)?;
            if state.active.is_some() {
                return Err(BackendError::new(
                    ErrorCode::Busy,
                    "Another SSH connection is being set up. Finish or cancel it first.",
                )
                .with_reason("setup_running"));
            }
            if let Some(id) = &existing
                && state.removing.contains(id)
            {
                return Err(gone());
            }
            if let Some(id) = &existing
                && state.disconnected.contains(id)
            {
                return Err(disconnected());
            }
            if let Some(id) = &existing
                && state
                    .closing
                    .get(id)
                    .is_some_and(|closing| closing.failed.is_some())
            {
                drop(state);
                return Err(self.cleanup_refusal(id).unwrap_or_else(gone));
            }
            let (job_state, _) = watch::channel(item(
                &SshSetupState {
                    phase: SetupPhase::Connecting,
                    message: "Connecting to SSH and setting up Minicode Host".to_owned(),
                    machine_id: None,
                    outcome: None,
                    error: None,
                },
                1,
            ));
            state.latest = Some(Job {
                id: job_id.clone(),
                state: job_state,
                version: 1,
            });
            let woke = existing
                .as_ref()
                .is_some_and(|id| state.parked.remove(id).is_some());
            if let Some(id) = &existing {
                state.passwords.remove(id);
                state.updates_tried.retain(|(machine, _), _| machine != id);
            }
            let cancel = self.inner.stop.child_token();
            let finished = CancellationToken::new();
            state.active = Some(ActiveSetup {
                job_id: job_id.clone(),
                machine_id: existing.clone(),
                cancel: cancel.clone(),
                finished: finished.clone(),
                saving: None,
            });
            let attempt = existing
                .as_ref()
                .and_then(|id| state.attempts.get(id))
                .map(|attempt| {
                    attempt.cancel.cancel();
                    attempt.finished.clone()
                });
            let closing = existing
                .as_ref()
                .and_then(|id| state.closing.get(id))
                .map(|closing| closing.finished.clone());
            let service = self.clone();
            let task = tokio::spawn(async move {
                let done = CancellationToken::new();
                let forward = {
                    let caller = caller.cancel.clone();
                    let cancel = cancel.clone();
                    let done = done.clone();
                    async move {
                        tokio::select! {
                            () = caller.cancelled() => cancel.cancel(),
                            () = done.cancelled() => {}
                        }
                    }
                };
                let work = async {
                    let mut result = Ok(());
                    for previous in [attempt, closing].into_iter().flatten() {
                        if result.is_ok() {
                            result = tokio::select! {
                                biased;
                                () = cancel.cancelled() => Err(cancelled()),
                                () = previous.cancelled() => Ok(()),
                            };
                        }
                    }
                    if result.is_ok()
                        && let Some(refusal) = existing
                            .as_deref()
                            .and_then(|id| service.cleanup_refusal(id))
                    {
                        result = Err(refusal);
                    }
                    let result = match result {
                        Ok(()) => {
                            service
                                .run_setup(&caller, target, name, existing, intent, &cancel)
                                .await
                        }
                        Err(error) => Err(error),
                    };
                    done.cancel();
                    result
                };
                let (result, ()) = tokio::join!(work, forward);
                service.finish_job(&job_id, &result);
                service.release_setup(&job_id, &result).await;
                finished.cancel();
                service.changed();
                let _ = reply.send(result);
            });
            state.tasks.retain(|task| !task.is_finished());
            state.tasks.push(task);
            woke
        };
        self.changed();
        if woke {
            self.publish().await;
        }
        replied.await.unwrap_or_else(|_| {
            Err(BackendError::new(
                ErrorCode::Unavailable,
                "the setup ended with the daemon",
            ))
        })
    }

    pub(super) async fn run_setup(
        &self,
        caller: &Caller,
        target: SshTarget,
        name: String,
        existing: Option<String>,
        intent: update::InstallIntent<'_>,
        cancel: &CancellationToken,
    ) -> Result<SshSetupResult, BackendError> {
        let mut route = caller.route.clone();
        route.machine_id.clone_from(&existing);
        let prompts = caller.desktop.then_some(&route);
        let connection = SshConnection::default();
        let runner = &self.inner.runner;

        let updating = Updating {
            intent,
            job: Some(&route.job_id),
            machine: route.machine_id.as_deref(),
            prompts,
            login: prompts.cloned().map(Answers::Client),
        };
        let (probed, pending) = self
            .update_over_ssh(updating, &connection, &target, cancel)
            .await?;

        self.step(
            &route.job_id,
            SetupPhase::Opening,
            "Opening the secure connection…",
        );
        let opened = runner
            .spawn_bridge(
                &connection,
                &target,
                prompts.cloned().map(Answers::Client),
                cancel,
            )
            .await;
        let OpenedBridge { client, owner } = match opened {
            Ok(opened) => opened,
            Err(error) => {
                self.block_unconfirmed(route.machine_id.as_deref(), &error);
                return Err(update::setup_bridge_failure(
                    error.to_backend("The bridge"),
                    pending.as_ref(),
                ));
            }
        };
        let accepted = owner.accepted();
        let welcome = client.welcome().clone();
        let mut chosen = machine_name(&name);
        if chosen.is_empty() {
            chosen = match describe_on(&client, cancel).await {
                Ok(described) => machine_name(&described.host_name),
                Err(error) => {
                    let machine = route.machine_id.as_deref();
                    return Err(self.close_setup_bridge(machine, error, client, owner).await);
                }
            };
        }
        if chosen.is_empty() {
            chosen = machine_name(&target.target);
        }
        let saved = self
            .save(
                NewMachine {
                    existing,
                    name: chosen,
                    ssh: target,
                    environment_id: welcome.environment_id.clone(),
                    target: probed.target,
                },
                cancel,
            )
            .await;
        let saved = match saved {
            Ok(saved) => saved,
            Err(error) => {
                let machine = route.machine_id.as_deref();
                return Err(self.close_setup_bridge(machine, error, client, owner).await);
            }
        };
        self.keep(&saved.id);
        let linked = self
            .link(
                &saved.id,
                &saved.name,
                client,
                owner,
                welcome.build,
                welcome.protocol,
                By::Setup,
            )
            .await;
        self.publish().await;
        linked?;
        self.hold(&saved.id, accepted, cancel);
        let outcome = pending.as_ref().map(|_| SetupOutcome::UpdatePending);
        self.set_job(
            &route.job_id,
            SshSetupState {
                phase: SetupPhase::Done,
                message: if pending.is_some() {
                    "Connected; the update waits until the machine's work ends".to_owned()
                } else {
                    "Connected".to_owned()
                },
                machine_id: Some(saved.id.clone()),
                outcome,
                error: pending,
            },
        );
        Ok(SshSetupResult {
            machine_id: saved.id,
            outcome,
        })
    }

    pub(super) async fn update_over_ssh(
        &self,
        mut updating: Updating<'_>,
        connection: &SshConnection,
        target: &SshTarget,
        cancel: &CancellationToken,
    ) -> Result<(Probed, Option<BackendError>), BackendError> {
        let runner = &self.inner.runner;
        if let Some(job) = updating.job {
            self.step(job, SetupPhase::Connecting, "Checking the remote machine…");
        }
        let control = runner.control_path()?;
        let master = runner
            .start_master(connection, target, &control, updating.login.take(), cancel)
            .await
            .map_err(|error| {
                self.block_unconfirmed(updating.machine, &error);
                error.to_backend("SSH")
            })?;
        let installed = self
            .install_until_ready(&updating, connection, target, master.path(), cancel)
            .await;
        match (installed, master.stop().await) {
            (installed, Ok(())) => installed,
            (installed, Err(cleanup)) => {
                if let Some(id) = updating.machine {
                    self.blocked(id, 0, &cleanup);
                }
                let error = installed.err().unwrap_or_else(|| {
                    BackendError::new(
                        ErrorCode::Unavailable,
                        "the machine is installed, but the setup's SSH connection couldn't be \
                         confirmed stopped",
                    )
                    .with_reason("ssh_unconfirmed")
                });
                let note = format!(
                    "; the setup's shared SSH connection couldn't be confirmed gone: {cleanup}"
                );
                Err(with_note(error, &note))
            }
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "one install's job, machine, target and context, each used once"
    )]
    pub(super) async fn install(
        &self,
        job: Option<&str>,
        machine: Option<&str>,
        prompts: Option<&PromptRoute>,
        connection: &SshConnection,
        target: &SshTarget,
        via: &Path,
        cancel: &CancellationToken,
        intent: update::InstallIntent<'_>,
    ) -> Result<(Probed, Option<BackendError>), BackendError> {
        let runner = &self.inner.runner;
        let probe = runner
            .run(
                connection,
                target,
                Some(via),
                &sh(&probe_script()),
                Input::Empty,
                prompts,
                cancel,
            )
            .await
            .map_err(|error| {
                self.block_unconfirmed(machine, &error);
                error.to_backend("SSH")
            })?;
        if probe.exit.code != Some(0) {
            return Err(remote_error(&probe.stderr).unwrap_or_else(|| {
                BackendError::new(
                    ErrorCode::Unavailable,
                    format!(
                        "SSH could not reach the machine ({}): {}",
                        probe.exit, probe.stderr
                    ),
                )
                .with_reason("ssh_failed")
            }));
        }
        let probed = parse_probe(&probe.stdout)?;
        let local_build = self.inner.payload.build_id()?;
        let reuse =
            probed.launcher && probed.installed_build.as_deref() == Some(local_build.as_str());

        let (script, input, stage) = if reuse {
            if let Some(job) = job {
                self.step(
                    job,
                    SetupPhase::Installing,
                    "Installing the login service of the build already there…",
                );
            }
            (
                update::install_command(true, intent, &probed.target, &local_build, ""),
                Input::Empty,
                None,
            )
        } else {
            if let Some(job) = job {
                self.step(
                    job,
                    SetupPhase::Uploading,
                    "Uploading this desktop's Minicode Host…",
                );
            }
            let payload = Arc::clone(&self.inner.payload);
            let target_name = probed.target.clone();
            let preparing_cancel = cancel.clone();
            let prepared = tokio::task::spawn_blocking(move || {
                payload.prepare(&target_name, &preparing_cancel)
            })
            .await
            .map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("the payload's preparation failed: {error}"),
                )
            })??;
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            let stage = format!(".payload-{}", uuid::Uuid::new_v4());
            let script = update::install_command(
                false,
                intent,
                &prepared.target,
                &prepared.build_id,
                &stage,
            );
            let spool = tokio::fs::File::from_std(prepared.file);
            (script, Input::Spool(spool), Some(stage))
        };
        if let Some(job) = job {
            self.step(
                job,
                SetupPhase::Installing,
                "Installing Minicode Host's login service on the machine…",
            );
        }
        let installed = runner
            .run(
                connection,
                target,
                Some(via),
                &sh(&script),
                input,
                prompts,
                cancel,
            )
            .await;
        let pending = match installed {
            Err(error) => {
                self.block_unconfirmed(machine, &error);
                return Err(install_lost(&error, stage.as_deref()));
            }
            Ok(run) if run.exit.code == Some(0) => None,
            Ok(run) => match update::install_refusal(&run.stderr) {
                Some((remote, update::Refusal::Pending)) => Some(remote),
                Some((remote, _)) => return Err(remote),
                None => {
                    let mut error = BackendError::new(
                        ErrorCode::Unavailable,
                        format!(
                            "setting up the machine failed ({}): {}",
                            run.exit, run.stderr
                        ),
                    )
                    .with_reason("remote_setup_failed");
                    if reached_install(&run.stderr) {
                        error = error.uncertain();
                    }
                    return Err(error);
                }
            },
        };
        Ok((probed, pending))
    }

    pub(super) async fn save(
        &self,
        machine: NewMachine,
        cancel: &CancellationToken,
    ) -> Result<StoredMachine, BackendError> {
        let settled = CancellationToken::new();
        {
            let mut state = self.state();
            self.available(&state)?;
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            if let Some(id) = &machine.existing
                && state.removing.contains(id)
            {
                return Err(gone());
            }
            if let Some(active) = state.active.as_mut() {
                active.saving = Some(settled.clone());
            }
        }
        let saved = self.inner.machines.save(machine).await;
        if let Ok(saved) = &saved {
            let mut state = self.state();
            state.updates_tried.retain(|(id, _), _| id != &saved.id);
            state.parked.remove(&saved.id);
            if let Some(active) = state.active.as_mut() {
                active.machine_id = Some(saved.id.clone());
            }
        }
        settled.cancel();
        saved
    }
}

use super::*;

#[cfg(test)]
#[path = "setup_identity_tests.rs"]
mod identity_tests;

pub(super) fn setup_bridge_failure(
    mut error: BackendError,
    pending: Option<&BackendError>,
) -> BackendError {
    if error.reason.as_deref() == Some("protocol_mismatch")
        && let Some(pending) = pending
    {
        error.message = format!("{}; {}", pending.message, error.message);
    }
    error
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstallIntent<'a> {
    Automatic,
    AutomaticMismatch(&'a str),
    Setup,
    Reconnect,
    Update,
}

#[cfg(test)]
#[derive(Default)]
pub(super) struct AttemptSeam {
    bridges: std::collections::VecDeque<Result<(), BackendError>>,
    installs: std::collections::VecDeque<Result<Option<BackendError>, BackendError>>,
    uploads: usize,
    environments: Vec<Option<String>>,
}

impl RemoteService {
    pub(super) async fn release_setup(
        &self,
        job_id: &str,
        result: &Result<SshSetupResult, BackendError>,
    ) {
        let parked = {
            let mut state = self.state();
            let Some(active) = state.active.take_if(|active| active.job_id == job_id) else {
                return;
            };
            match (active.machine_id, result) {
                (Some(id), Err(error))
                    if error.reason.as_deref() == Some("protocol_mismatch")
                        && !state.removing.contains(&id) =>
                {
                    state.parked.insert(
                        id,
                        MachineProblem {
                            kind: MachineProblemKind::ProtocolMismatch,
                            message: error.message.clone(),
                        },
                    );
                    true
                }
                _ => false,
            }
        };
        if parked {
            self.publish().await;
        }
    }

    pub(super) async fn record_attempt_failure(&self, id: &str, error: &BackendError) -> bool {
        if error.reason.as_deref() != Some("stopped") {
            let stale = self
                .state()
                .parked
                .get(id)
                .is_some_and(|problem| !blocks_keeper(problem));
            if stale {
                self.unpark(Some(id)).await;
            }
        }
        if let Some((problem, retry)) = bridge_problem(error) {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "remote.reconnect",
                subsystem = "remote",
                outcome = "parked",
                machine = %id,
                reason = ?error.reason,
                "the machine's bridge reported a problem: {}",
                error.message
            );
            self.park(id, problem).await;
            return retry;
        }
        true
    }

    pub(super) async fn attempt(
        &self,
        id: &str,
        connection: &SshConnection,
        cancel: &CancellationToken,
    ) -> Result<(), BackendError> {
        #[cfg(test)]
        let injected = self
            .state()
            .seam
            .as_mut()
            .map(|seam| seam.bridges.pop_front().expect("injected bridge result"));
        #[cfg(not(test))]
        let injected: Option<Result<(), BackendError>> = None;
        let result = match injected {
            Some(result) => result,
            None => self.attempt_link(id, connection, cancel).await,
        };
        match result {
            Ok(()) => Ok(()),
            Err(error) => {
                let stored = self.inner.machines.stored(id).await?;
                let held = self.state().passwords.get(id).cloned();
                let error = self
                    .mismatch_update(id, &stored.ssh, connection, held, cancel, error)
                    .await;
                Err(error)
            }
        }
    }

    async fn automatic_install(
        &self,
        updating: Updating<'_>,
        connection: &SshConnection,
        target: &SshTarget,
        cancel: &CancellationToken,
    ) -> Result<Option<BackendError>, BackendError> {
        #[cfg(test)]
        if let Some(seam) = self.state().seam.as_mut() {
            seam.uploads += 1;
            seam.environments.push(match updating.intent {
                InstallIntent::AutomaticMismatch(id) => Some(id.to_owned()),
                _ => None,
            });
            return seam.installs.pop_front().expect("injected install result");
        }
        self.update_over_ssh(updating, connection, target, cancel)
            .await
            .map(|(_, pending)| pending)
    }

    pub(super) async fn auto_update(
        &self,
        id: &str,
        target: &SshTarget,
        connection: &SshConnection,
        held: Option<Password>,
        remote: Option<&BuildOrder>,
        cancel: &CancellationToken,
    ) -> Result<bool, BackendError> {
        let Ok(build) = self.inner.payload.build_id() else {
            return Ok(false);
        };
        let tried = self
            .state()
            .updates_tried
            .contains_key(&(id.to_owned(), build.clone()));
        let mode = self.update_mode().await;
        let due = remote.map_or_else(
            || mismatch_update_due(mode, tried),
            |remote| update_due(mode, &self.inner.payload.order(), remote, tried),
        );
        if !due {
            return Ok(false);
        }
        let stored = if remote.is_none() {
            Some(self.inner.machines.stored(id).await?)
        } else {
            None
        };
        tracing::info!(
            event = "remote.auto_update",
            subsystem = "remote",
            outcome = "started",
            machine = %id,
            "installing this build on the machine"
        );
        let updating = Updating {
            intent: stored.as_ref().map_or(InstallIntent::Automatic, |stored| {
                InstallIntent::AutomaticMismatch(&stored.environment_id)
            }),
            job: None,
            machine: Some(id),
            prompts: None,
            login: held.map(Answers::Held),
        };
        let updated = self
            .automatic_install(updating, connection, target, cancel)
            .await;
        self.settle_update(id, &build, &updated);
        match updated {
            Ok(None) => Ok(true),
            Ok(Some(error)) | Err(error) => Err(error),
        }
    }

    pub(super) fn settle_update(
        &self,
        id: &str,
        build: &str,
        updated: &Result<Option<BackendError>, BackendError>,
    ) {
        match updated {
            Ok(Some(busy)) => {
                tracing::info!(
                    event = "remote.auto_update",
                    subsystem = "remote",
                    outcome = "busy",
                    machine = %id,
                    reason = ?busy.reason,
                    "the machine is busy; a later reconnect tries again: {}",
                    busy.message
                );
                return;
            }
            Err(error)
                if error.code == ErrorCode::Cancelled
                    || refusal_of(error) != Refusal::FailedRemembered =>
            {
                return;
            }
            Ok(None) => tracing::info!(
                event = "remote.auto_update",
                subsystem = "remote",
                outcome = "ok",
                machine = %id,
                "installed this build on the machine"
            ),
            Err(error) => tracing::warn!(
                event = "remote.auto_update",
                subsystem = "remote",
                outcome = "error",
                machine = %id,
                error_kind = %error.cause(),
                reason = ?error.reason,
                "installing this build on the machine failed; it isn't tried again until a \
                 restart or the user's update: {}",
                error.message
            ),
        }
        self.state()
            .updates_tried
            .insert((id.to_owned(), build.to_owned()), None);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
    Pending,
    Retry,
    FailedRemembered,
}

pub(super) fn install_command(
    reuse: bool,
    intent: InstallIntent<'_>,
    target: &str,
    build: &str,
    stage: &str,
) -> String {
    let expected = match intent {
        InstallIntent::AutomaticMismatch(id) => Some(id),
        _ => None,
    };
    if reuse {
        installed_script(build, intent == InstallIntent::Update, expected)
    } else {
        receiver_script(
            target,
            build,
            stage,
            intent == InstallIntent::Update,
            expected,
        )
    }
}

pub(super) fn install_refusal(stderr: &str) -> Option<(BackendError, Refusal)> {
    remote_error(stderr).map(|error| {
        let disposition = refusal_of(&error);
        (error, disposition)
    })
}

pub(super) fn mismatch_update_due(mode: MachineUpdateMode, tried: bool) -> bool {
    mode == MachineUpdateMode::Auto && !tried
}

pub(super) fn bridge_problem(error: &BackendError) -> Option<(MachineProblem, bool)> {
    if error.reason.as_deref() == Some("environment_mismatch") {
        return Some((
            MachineProblem {
                kind: MachineProblemKind::Unknown,
                message: error.message.clone(),
            },
            false,
        ));
    }
    if error.reason.as_deref() == Some("stopped") {
        return Some((
            MachineProblem {
                kind: MachineProblemKind::Unknown,
                message: STOPPED_MESSAGE.into(),
            },
            true,
        ));
    }
    problem_kind(error).map(|kind| {
        (
            MachineProblem {
                kind,
                message: error.message.clone(),
            },
            false,
        )
    })
}

const STOPPED_MESSAGE: &str = "Stopped on that machine. Start it there.";

pub(super) fn blocks_keeper(problem: &MachineProblem) -> bool {
    problem.kind != MachineProblemKind::Unknown || problem.message != STOPPED_MESSAGE
}

fn refusal_of(error: &BackendError) -> Refusal {
    if is_reservation_refusal(error) {
        Refusal::Pending
    } else if matches!(
        error.reason.as_deref(),
        Some("stopped" | "environment_mismatch" | "environment_unknown")
    ) {
        Refusal::FailedRemembered
    } else if error.retryable
        || matches!(
            error.reason.as_deref(),
            Some("daemon_starting" | "service_install_running")
        )
    {
        Refusal::Retry
    } else {
        Refusal::FailedRemembered
    }
}

impl RemoteService {
    pub(super) async fn mismatch_update(
        &self,
        id: &str,
        target: &SshTarget,
        connection: &SshConnection,
        held: Option<Password>,
        cancel: &CancellationToken,
        error: BackendError,
    ) -> BackendError {
        if error.reason.as_deref() != Some("protocol_mismatch")
            || self.state().closing.contains_key(id)
        {
            return error;
        }
        let pair = self
            .inner
            .payload
            .build_id()
            .ok()
            .map(|build| (id.to_owned(), build));
        match self
            .auto_update(id, target, connection, held, None, cancel)
            .await
        {
            Ok(false) => pair
                .as_ref()
                .and_then(|key| self.state().updates_tried.get(key).cloned().flatten())
                .unwrap_or(error),
            Ok(true) => BackendError::new(
                ErrorCode::Unavailable,
                "The machine was updated; reconnecting its bridge",
            )
            .with_reason("daemon_starting"),
            Err(pending) if is_reservation_refusal(&pending) => error,
            Err(refusal) if refusal.reason.as_deref() == Some("environment_unknown") => error,
            Err(mut refusal) if refusal.reason.as_deref() == Some("environment_mismatch") => {
                let Some(found) = refusal
                    .current
                    .as_deref()
                    .and_then(|current| current.get("environmentId"))
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty() && !id.chars().any(char::is_control))
                else {
                    return error;
                };
                let stored = match self.inner.machines.stored(id).await {
                    Ok(stored) => stored,
                    Err(error) => return error,
                };
                refusal.code = ErrorCode::Conflict;
                refusal.retryable = false;
                refusal.message = format!(
                    "{} answered as environment {} where {} was saved; set it up again",
                    stored.name, found, stored.environment_id
                );
                if let Some(pair) = pair {
                    self.state()
                        .updates_tried
                        .insert(pair, Some(refusal.clone()));
                }
                refusal
            }
            Err(error) => error,
        }
    }

    pub(super) async fn install_until_ready(
        &self,
        updating: &Updating<'_>,
        connection: &SshConnection,
        target: &SshTarget,
        via: &Path,
        cancel: &CancellationToken,
    ) -> Result<(Probed, Option<BackendError>), BackendError> {
        let deadline = tokio::time::Instant::now() + super::super::ssh::COMMAND_WITHIN;
        let mut ceiling = RETRY_FIRST;
        loop {
            let result = self
                .install(
                    updating.job,
                    updating.machine,
                    updating.prompts,
                    connection,
                    target,
                    via,
                    cancel,
                    updating.intent,
                )
                .await;
            let Err(error) = &result else { return result };
            if updating.job.is_none() || refusal_of(error) != Refusal::Retry {
                return result;
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(BackendError::new(ErrorCode::Timeout, format!("The remote service stayed busy for ssh_command_ms={}; retry the update. Last refusal: {}", super::super::ssh::COMMAND_WITHIN.as_millis(), error.message)).with_reason("ssh_timeout"));
            }
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(cancelled()),
                () = tokio::time::sleep(retry_wait(ceiling).min(deadline - now)) => {}
            }
            ceiling = (ceiling * 2).min(RETRY_MAX);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Scratch, service_with};
    use super::*;

    fn refusal(reason: &'static str, code: ErrorCode, retryable: bool) -> (BackendError, Refusal) {
        let mut error = BackendError::new(code, format!("remote {reason}")).with_reason(reason);
        error.retryable = retryable;
        let stderr = format!("shell banner\n{}\n", serde_json::to_string(&error).unwrap());
        let classified = install_refusal(&stderr).unwrap();
        assert_eq!(classified.0, error);
        classified
    }

    #[test]
    fn remote_setup_and_reconnect_never_interrupt_or_confirm_unordered_but_update_does() {
        for reuse in [false, true] {
            for (intent, confirmed, guarded) in [
                (InstallIntent::Automatic, false, false),
                (InstallIntent::AutomaticMismatch("env"), false, true),
                (InstallIntent::Setup, false, false),
                (InstallIntent::Reconnect, false, false),
                (InstallIntent::Update, true, false),
            ] {
                let command = install_command(reuse, intent, "darwin-arm64", "build", ".stage");
                assert!(!command.contains("{REMOTE_BASE}"), "{command}");
                assert!(command.contains("--expect-build 'build'"), "{command}");
                assert!(
                    command.contains("--replace-other-generation"),
                    "reuse={reuse}, intent={intent:?}: {command}"
                );
                assert_eq!(
                    command.contains("--interrupt-work"),
                    confirmed,
                    "{intent:?}: {command}"
                );
                assert_eq!(
                    command.contains("--allow-unordered"),
                    confirmed,
                    "{intent:?}: {command}"
                );
                assert!(!command.contains("--clear-stop"), "{command}");
                assert_eq!(
                    command.contains("--expect-environment"),
                    guarded,
                    "{intent:?}: {command}"
                );
                assert_eq!(
                    command.contains("--expect-environment 'env'"),
                    guarded,
                    "{intent:?}: {command}"
                );
                if !reuse {
                    assert_eq!(
                        command.contains("chmod 700 \"$BASE\""),
                        !guarded,
                        "{intent:?}: {command}"
                    );
                    assert_eq!(
                        command.contains("mkdir -p \"$BASE\""),
                        !guarded,
                        "{intent:?}: {command}"
                    );
                    assert!(command.contains("trap 'rm -rf \"$STAGE\"' EXIT"));
                }
            }
        }
    }

    #[test]
    fn remote_install_refusals_keep_work_pending_retry_transients_and_remember_failures() {
        for (reason, code, expected) in [
            ("running_work", ErrorCode::Busy, Refusal::Pending),
            ("already_reserved", ErrorCode::Busy, Refusal::Pending),
            ("reservation_declined", ErrorCode::Busy, Refusal::Pending),
            ("daemon_starting", ErrorCode::Unavailable, Refusal::Retry),
            ("service_install_running", ErrorCode::Busy, Refusal::Retry),
            ("stopped", ErrorCode::Unavailable, Refusal::FailedRemembered),
            (
                "stop_failed",
                ErrorCode::Unavailable,
                Refusal::FailedRemembered,
            ),
            (
                "not_installed",
                ErrorCode::Unavailable,
                Refusal::FailedRemembered,
            ),
            (
                "protocol_mismatch",
                ErrorCode::Unsupported,
                Refusal::FailedRemembered,
            ),
            (
                "older_build",
                ErrorCode::Unavailable,
                Refusal::FailedRemembered,
            ),
            (
                "unordered_build",
                ErrorCode::Unavailable,
                Refusal::FailedRemembered,
            ),
            (
                "reservation_uncertain",
                ErrorCode::Unavailable,
                Refusal::FailedRemembered,
            ),
            (
                "daemon_unreachable",
                ErrorCode::Unavailable,
                Refusal::FailedRemembered,
            ),
            (
                "update_refused",
                ErrorCode::Unavailable,
                Refusal::FailedRemembered,
            ),
            (
                "service_not_started",
                ErrorCode::Unavailable,
                Refusal::FailedRemembered,
            ),
            (
                "daemon_stop_failed",
                ErrorCode::Unavailable,
                Refusal::FailedRemembered,
            ),
        ] {
            assert_eq!(refusal(reason, code, false).1, expected, "{reason}");
        }
        assert_eq!(
            refusal("temporary", ErrorCode::Unavailable, true).1,
            Refusal::Retry
        );
        assert_eq!(
            refusal("stopped", ErrorCode::Unavailable, true).1,
            Refusal::FailedRemembered
        );
    }

    #[test]
    fn remote_mismatch_installs_only_in_auto_mode_before_this_build_was_tried() {
        assert!(mismatch_update_due(MachineUpdateMode::Auto, false));
        assert!(!mismatch_update_due(MachineUpdateMode::Auto, true));
        for mode in [MachineUpdateMode::Manual, MachineUpdateMode::Unknown] {
            assert!(!mismatch_update_due(mode, false));
            assert!(!mismatch_update_due(mode, true));
        }
    }

    #[test]
    fn remote_stopped_bridge_reports_start_there_and_uses_normal_backoff() {
        let error = BackendError::new(ErrorCode::Unavailable, "backend stopped message")
            .with_reason("stopped");
        let (problem, retry) = bridge_problem(&error).unwrap();
        assert_eq!(problem.kind, MachineProblemKind::Unknown);
        assert_eq!(problem.message, "Stopped on that machine. Start it there.");
        assert!(retry);
        assert!(!blocks_keeper(&problem));
        for (reason, kind) in [
            ("ssh_auth_refused", MachineProblemKind::AuthRefused),
            ("ssh_host_key_refused", MachineProblemKind::HostKeyRefused),
            ("protocol_mismatch", MachineProblemKind::ProtocolMismatch),
        ] {
            let error = BackendError::new(ErrorCode::Unavailable, "preserved").with_reason(reason);
            let (problem, retry) = bridge_problem(&error).unwrap();
            assert_eq!(problem.kind, kind);
            assert_eq!(problem.message, "preserved");
            assert!(!retry);
            assert!(blocks_keeper(&problem));
        }
        assert!(bridge_problem(&BackendError::new(ErrorCode::Unavailable, "network")).is_none());
        for reason in ["daemon_starting", "service_install_running"] {
            assert!(
                bridge_problem(
                    &BackendError::new(ErrorCode::Unavailable, "retry").with_reason(reason)
                )
                .is_none()
            );
        }
    }

    #[tokio::test]
    async fn remote_transient_install_refusals_retry_but_stopped_and_failed_builds_do_not_loop() {
        let root = Scratch::new();
        let (service, store) = service_with(&root, false).await;
        let tried = || {
            service
                .state()
                .updates_tried
                .contains_key(&("m1".into(), "build".into()))
        };
        for reason in ["daemon_starting", "service_install_running", "running_work"] {
            let code = if reason == "running_work" || reason == "service_install_running" {
                ErrorCode::Busy
            } else {
                ErrorCode::Unavailable
            };
            let (error, _) = refusal(reason, code, false);
            service.settle_update("m1", "build", &Err(error));
            assert!(!tried(), "{reason} must remain retryable");
        }
        for reason in [
            "stopped",
            "stop_failed",
            "not_installed",
            "protocol_mismatch",
            "service_not_started",
        ] {
            service.state().updates_tried.clear();
            let code = if reason == "protocol_mismatch" {
                ErrorCode::Unsupported
            } else {
                ErrorCode::Unavailable
            };
            let (error, _) = refusal(reason, code, false);
            service.settle_update("m1", "build", &Err(error));
            assert!(tried(), "{reason} must not loop installs");
            assert!(!mismatch_update_due(MachineUpdateMode::Auto, tried()));
        }
        let stopped = BackendError::new(ErrorCode::Unavailable, "stop").with_reason("stopped");
        service
            .state()
            .parked
            .insert("m1".into(), bridge_problem(&stopped).unwrap().0);
        assert!(matches!(
            service.turn("m1", &CancellationToken::new()),
            Turn::Go(_)
        ));
        let attempt = service.state().attempts.remove("m1").unwrap();
        attempt.finished.cancel();
        service.stop().await;
        store.close().await.unwrap();
    }

    #[test]
    fn remote_explicit_pending_mismatch_keeps_the_work_refusal_for_saved_and_new_setups() {
        let pending = BackendError::new(
            ErrorCode::Busy,
            "the remote daemon runs 1 piece of work; nothing was installed",
        )
        .with_reason("running_work");
        let bridge = mismatch();
        let error = setup_bridge_failure(bridge.clone(), Some(&pending));
        assert_eq!(error.reason, bridge.reason);
        assert!(error.message.contains(&pending.message), "{error:?}");
        assert!(error.message.contains(&bridge.message));
        assert_eq!(setup_bridge_failure(bridge.clone(), None), bridge);
        let auth =
            BackendError::new(ErrorCode::Unavailable, "sign in").with_reason("ssh_auth_refused");
        assert_eq!(setup_bridge_failure(auth.clone(), Some(&pending)), auth);
    }

    #[tokio::test]
    async fn remote_saved_explicit_mismatch_parks_atomically_when_the_job_releases_it() {
        let root = Scratch::new();
        let (service, store) = service_with(&root, false).await;
        for saved in [false, true] {
            for reason in ["protocol_mismatch", "ssh_auth_refused"] {
                service.state().parked.clear();
                service.state().active = Some(ActiveSetup {
                    job_id: "job".into(),
                    machine_id: saved.then(|| "m1".into()),
                    cancel: CancellationToken::new(),
                    finished: CancellationToken::new(),
                    saving: None,
                });
                let error = BackendError::new(ErrorCode::Unavailable, "machine's work is running")
                    .with_reason(reason);
                let result = Err(error.clone());
                service.release_setup("job", &result).await;
                assert!(service.state().active.is_none());
                if saved && reason == "protocol_mismatch" {
                    let problem = service.state().parked["m1"].clone();
                    assert_eq!(problem.kind, MachineProblemKind::ProtocolMismatch);
                    assert_eq!(problem.message, error.message);
                    assert!(matches!(
                        service.turn("m1", &CancellationToken::new()),
                        Turn::Wait
                    ));
                } else {
                    assert!(service.state().parked.is_empty());
                }
            }
        }
        service.stop().await;
        store.close().await.unwrap();
    }

    pub(super) struct TestPayload;

    impl PayloadSource for TestPayload {
        fn build_id(&self) -> Result<String, BackendError> {
            Ok("build".into())
        }
        fn order(&self) -> BuildOrder {
            BuildOrder {
                version: Some("0.1.0".into()),
                committed_at: Some(2),
            }
        }
        fn prepare(
            &self,
            _: &str,
            _: &CancellationToken,
        ) -> Result<crate::upload::PreparedArchive, BackendError> {
            panic!("the injected installer does not prepare a real payload")
        }
    }

    pub(super) fn mismatch() -> BackendError {
        BackendError::new(ErrorCode::Unsupported, "Update required")
            .with_reason("protocol_mismatch")
    }

    #[tokio::test]
    async fn remote_busy_mismatch_parks_without_reupload_until_attach_and_idle_install_links() {
        for pending in ["running_work", "already_reserved", "reservation_declined"] {
            let root = Scratch::new();
            let (mut service, store) = service_with(&root, false).await;
            Arc::get_mut(&mut service.inner).unwrap().payload = Arc::new(TestPayload);
            service
                .inner
                .settings
                .set(SettingChange::MachinesUpdateMode(MachineUpdateMode::Auto))
                .await
                .unwrap();
            service.state().seam = Some(AttemptSeam {
                bridges: [Err(mismatch()), Err(mismatch()), Ok(())].into(),
                installs: [
                    Ok(Some(
                        BackendError::new(ErrorCode::Busy, "busy").with_reason(pending),
                    )),
                    Ok(None),
                ]
                .into(),
                uploads: 0,
                ..Default::default()
            });
            let cancel = CancellationToken::new();
            let connection = SshConnection::default();
            let error = service
                .attempt("m1", &connection, &cancel)
                .await
                .unwrap_err();
            assert_eq!(
                error.reason.as_deref(),
                Some("protocol_mismatch"),
                "{pending}: {error:?}"
            );
            assert!(!service.record_attempt_failure("m1", &error).await);
            assert_eq!(
                service.state().parked["m1"].kind,
                MachineProblemKind::ProtocolMismatch
            );
            assert!(matches!(service.turn("m1", &cancel), Turn::Wait));
            assert_eq!(service.state().seam.as_ref().unwrap().uploads, 1);
            assert!(service.state().updates_tried.is_empty());
            service.unpark(None).await;
            let error = service
                .attempt("m1", &connection, &cancel)
                .await
                .unwrap_err();
            assert_eq!(error.reason.as_deref(), Some("daemon_starting"));
            assert!(service.record_attempt_failure("m1", &error).await);
            service.attempt("m1", &connection, &cancel).await.unwrap();
            assert_eq!(service.state().seam.as_ref().unwrap().uploads, 2);
            assert!(
                service
                    .state()
                    .updates_tried
                    .contains_key(&("m1".into(), "build".into()))
            );
            service.stop().await;
            store.close().await.unwrap();
        }
    }

    #[tokio::test]
    async fn remote_manual_mismatch_parks_without_uploading() {
        let root = Scratch::new();
        let (mut service, store) = service_with(&root, false).await;
        Arc::get_mut(&mut service.inner).unwrap().payload = Arc::new(TestPayload);
        service.state().seam = Some(AttemptSeam {
            bridges: [Err(mismatch())].into(),
            ..Default::default()
        });
        let cancel = CancellationToken::new();
        let error = service
            .attempt("m1", &SshConnection::default(), &cancel)
            .await
            .unwrap_err();
        assert!(!service.record_attempt_failure("m1", &error).await);
        assert!(matches!(service.turn("m1", &cancel), Turn::Wait));
        assert_eq!(service.state().seam.as_ref().unwrap().uploads, 0);
        service.stop().await;
        store.close().await.unwrap();
    }

    #[tokio::test]
    async fn remote_a_new_attempt_failure_clears_the_stale_stopped_message() {
        let root = Scratch::new();
        let (service, store) = service_with(&root, false).await;
        for reason in ["ssh_failed", "ssh_auth_refused", "protocol_mismatch"] {
            let stopped = BackendError::new(ErrorCode::Unavailable, "stop").with_reason("stopped");
            service.record_attempt_failure("m1", &stopped).await;
            assert_eq!(service.state().parked["m1"].message, STOPPED_MESSAGE);
            let error =
                BackendError::new(ErrorCode::Unavailable, "different failure").with_reason(reason);
            service.record_attempt_failure("m1", &error).await;
            assert!(
                service
                    .state()
                    .parked
                    .get("m1")
                    .is_none_or(|problem| problem.message != STOPPED_MESSAGE)
            );
        }
        service.stop().await;
        store.close().await.unwrap();
    }
}

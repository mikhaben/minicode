use super::*;

#[derive(Default)]
struct Consumers {
    abandoned: std::sync::atomic::AtomicUsize,
    ready: bool,
    prepared: std::sync::atomic::AtomicUsize,
}
impl minicode_harness::admission::RotationSessions for Consumers {
    fn changes(&self) -> watch::Receiver<()> {
        watch::channel(()).1
    }
    fn pending(
        &self,
    ) -> futures::future::BoxFuture<'_, Result<Vec<RotationRequest>, BackendError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn prepare(
        &self,
        _: RotationRequest,
    ) -> futures::future::BoxFuture<
        '_,
        Result<minicode_harness::admission::RotationPreparation, BackendError>,
    > {
        Box::pin(async {
            self.prepared
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(minicode_harness::admission::RotationPreparation {
                ready: self.ready,
                ..Default::default()
            })
        })
    }
    fn finish(
        &self,
        _: RotationRequest,
        outcome: RotationOutcome,
    ) -> futures::future::BoxFuture<
        '_,
        Result<minicode_harness::admission::RotationPreparation, BackendError>,
    > {
        Box::pin(async move {
            assert_ne!(outcome, RotationOutcome::Switched);
            self.abandoned
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(minicode_harness::admission::RotationPreparation {
                ready: true,
                ..Default::default()
            })
        })
    }
    fn refusals(
        &self,
        _: minicode_protocol::accounts::AccountProvider,
        _: String,
        _: String,
    ) -> futures::future::BoxFuture<'_, Result<Vec<String>, BackendError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn explain(
        &self,
        _: minicode_protocol::accounts::AccountProvider,
        _: Vec<(String, String)>,
    ) -> futures::future::BoxFuture<'_, Result<(), BackendError>> {
        Box::pin(async { Ok(()) })
    }
    fn rotation_off(
        &self,
        _: minicode_protocol::accounts::AccountProvider,
    ) -> futures::future::BoxFuture<'_, Result<(), BackendError>> {
        Box::pin(async { Ok(()) })
    }
}

struct Scripted {
    changes: watch::Sender<()>,
    saved: std::sync::Mutex<Vec<RotationRequest>>,
    ready: std::sync::atomic::AtomicBool,
    prepared: std::sync::atomic::AtomicUsize,
    outcomes: std::sync::Mutex<Vec<RotationOutcome>>,
    answers:
        std::sync::Mutex<std::collections::VecDeque<Result<RotationPreparation, BackendError>>>,
    on_prepare: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>,
    prepare_blockers: std::sync::Mutex<Vec<RotationBlocker>>,
    refused: std::sync::atomic::AtomicBool,
}

impl Scripted {
    fn new(ready: bool) -> Arc<Self> {
        Arc::new(Self {
            changes: watch::channel(()).0,
            saved: std::sync::Mutex::default(),
            ready: std::sync::atomic::AtomicBool::new(ready),
            prepared: std::sync::atomic::AtomicUsize::new(0),
            outcomes: std::sync::Mutex::default(),
            answers: std::sync::Mutex::default(),
            on_prepare: std::sync::Mutex::default(),
            prepare_blockers: std::sync::Mutex::default(),
            refused: std::sync::atomic::AtomicBool::new(false),
        })
    }
    fn refuse_a_session(&self) {
        self.refused
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    fn outcomes(&self) -> Vec<RotationOutcome> {
        self.outcomes.lock().unwrap().clone()
    }
    fn prepared(&self) -> usize {
        self.prepared.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl RotationSessions for Scripted {
    fn changes(&self) -> watch::Receiver<()> {
        self.changes.subscribe()
    }
    fn pending(
        &self,
    ) -> futures::future::BoxFuture<'_, Result<Vec<RotationRequest>, BackendError>> {
        let saved = self.saved.lock().unwrap().clone();
        Box::pin(async move { Ok(saved) })
    }
    fn prepare(
        &self,
        _: RotationRequest,
    ) -> futures::future::BoxFuture<'_, Result<RotationPreparation, BackendError>> {
        self.prepared
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let hook = self.on_prepare.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
        let ready = self.ready.load(std::sync::atomic::Ordering::SeqCst);
        let blockers = self.prepare_blockers.lock().unwrap().clone();
        Box::pin(async move {
            Ok(RotationPreparation {
                ready,
                blockers,
                ..Default::default()
            })
        })
    }
    fn finish(
        &self,
        _: RotationRequest,
        outcome: RotationOutcome,
    ) -> futures::future::BoxFuture<'_, Result<RotationPreparation, BackendError>> {
        self.outcomes.lock().unwrap().push(outcome);
        let answer = self.answers.lock().unwrap().pop_front();
        Box::pin(async move {
            answer.unwrap_or_else(|| {
                Ok(RotationPreparation {
                    ready: true,
                    ..Default::default()
                })
            })
        })
    }

    fn refusals(
        &self,
        _: minicode_protocol::accounts::AccountProvider,
        _: String,
        _: String,
    ) -> futures::future::BoxFuture<'_, Result<Vec<String>, BackendError>> {
        let refused = self.refused.load(std::sync::atomic::Ordering::SeqCst)
            && !self.outcomes().contains(&RotationOutcome::Switched);
        Box::pin(async move {
            Ok(if refused {
                vec!["refused-session".to_owned()]
            } else {
                Vec::new()
            })
        })
    }
    fn explain(
        &self,
        _: minicode_protocol::accounts::AccountProvider,
        _: Vec<(String, String)>,
    ) -> futures::future::BoxFuture<'_, Result<(), BackendError>> {
        Box::pin(async { Ok(()) })
    }
    fn rotation_off(
        &self,
        _: minicode_protocol::accounts::AccountProvider,
    ) -> futures::future::BoxFuture<'_, Result<(), BackendError>> {
        Box::pin(async { Ok(()) })
    }
}

fn not_ready() -> Result<RotationPreparation, BackendError> {
    Ok(RotationPreparation::default())
}

type Passes = (
    HashMap<(Provider, String), Pending>,
    HashMap<UsageSource, watch::Receiver<minicode_runtime::TopicItem>>,
    Vec<UsageSource>,
    Duration,
);

fn passes() -> Passes {
    (HashMap::new(), HashMap::new(), Vec::new(), RECHECK)
}

async fn pass(service: &RotationService, state: &mut Passes) -> Result<(), BackendError> {
    pass_recovering(service, state, false).await
}

async fn pass_recovering(
    service: &RotationService,
    state: &mut Passes,
    recover: bool,
) -> Result<(), BackendError> {
    let config = service.settings.snapshot().await.unwrap();
    service
        .pass(
            Provider::Codex,
            &config,
            &mut state.0,
            &mut state.1,
            &mut state.2,
            &mut state.3,
            recover,
        )
        .await
}

fn state(ops: &AccountOperations) -> (AccountRotationState, Option<String>) {
    let memory = ops.rotation.lock().unwrap();
    let view = &memory.views[&Provider::Codex];
    (view.state, view.error.clone())
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn auth_file(ops: &AccountOperations) -> std::path::PathBuf {
    ops.pool().env.home.join(".codex/auth.json")
}

fn login_expiring(expires: i64) -> crate::records::Credential {
    use base64::Engine;
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::json!({"exp": expires / 1000}).to_string());
    crate::records::Credential::CodexAuth {
        auth_json: serde_json::json!({"tokens":{"account_id":"A","access_token": format!("e30.{payload}.sig"),"refresh_token":"refresh-A","id_token":"synthetic-id-token"}}).to_string(),
    }
}

async fn set_login(ops: &AccountOperations, credential: &crate::records::Credential) {
    ops.pool()
        .slot(Provider::Codex, "default")
        .await
        .unwrap()
        .write(credential, None)
        .await
        .unwrap();
}

async fn fresh_readings(store: &minicode_platform::store::Store, now: i64) {
    let mut target = usage("B", 20.0, 10);
    target.fetched_at = Some(now);
    target.windows[0].resets_at = Some(now + 3_600_000);
    let mut current = target.clone();
    current.identity_key = Some("A".into());
    current.windows[0].used_percent = 100.0;
    let (target, current) = (
        serde_json::to_string(&target).unwrap(),
        serde_json::to_string(&current).unwrap(),
    );
    store.write(move |tx| {
        tx.execute("INSERT OR REPLACE INTO account_usage (source,result,fetched_at) VALUES ('place:codex:default',?1,?2)", rusqlite::params![current,now])?;
        tx.execute("UPDATE account_usage SET result=?1,fetched_at=?2 WHERE source='pool:codex:77777777-7777-4777-8777-777777777777'", rusqlite::params![target,now])?;
        Ok(())
    }).await.unwrap();
}

async fn stale_current_reading(store: &minicode_platform::store::Store, now: i64) {
    let mut stale = usage("A", 100.0, 10);
    stale.fetched_at = Some(now - FRESH_MS - 1);
    stale.windows[0].resets_at = Some(now + 3_600_000);
    let json = serde_json::to_string(&stale).unwrap();
    store
        .write(move |tx| {
            tx.execute(
                "UPDATE account_usage SET result=?1 WHERE source='place:codex:default'",
                [json],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

async fn stale_target_reading(store: &minicode_platform::store::Store, now: i64) {
    let mut stale = usage("B", 20.0, 10);
    stale.fetched_at = Some(now - FRESH_MS - 1);
    stale.windows[0].resets_at = Some(now + 3_600_000);
    let json = serde_json::to_string(&stale).unwrap();
    store
        .write(move |tx| {
            tx.execute(
                "UPDATE account_usage SET result=?1 WHERE source='pool:codex:77777777-7777-4777-8777-777777777777'",
                [json],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

async fn job_until(consumers: &Scripted, what: &str, done: impl Fn() -> bool) {
    let work = async {
        while !done() {
            consumers.changes.send_replace(());
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(crate::tests::WAIT, work)
        .await
        .unwrap_or_else(|_| panic!("{what}: not reached"));
}

#[test]
fn rotation_a_snapshot_failure_after_prepare_returns_turns_on_the_old_account() {
    if !crate::tests::rooted(
        "rotation::tests::service::rotation_a_snapshot_failure_after_prepare_returns_turns_on_the_old_account",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(false);
        let (service, ops, manager, _) = crate::tests::rotation::coordinator_services(
            consumers.clone(),
            minicode_kernel::Clock::system(),
        )
        .await;
        let auth = auth_file(&ops);
        let good = std::fs::read(&auth).unwrap();
        let broken = auth.clone();
        *consumers.on_prepare.lock().unwrap() = Some(Box::new(move || {
            std::fs::write(&broken, "invalid JSON").unwrap();
        }));
        let usage = service.usage.clone();
        let stop = CancellationToken::new();
        let job = tokio::spawn(service.run(stop.clone()));
        job_until(&consumers, "the failed pass shows", || {
            consumers.prepared() == 1 && state(&ops).1.is_some()
        })
        .await;
        assert_eq!(state(&ops).0, AccountRotationState::Waiting);
        assert!(consumers.outcomes().is_empty(), "the binding is unreadable");
        std::fs::write(&auth, &good).unwrap();
        job_until(&consumers, "the turns go back", || {
            !consumers.outcomes().is_empty()
        })
        .await;
        assert_eq!(consumers.outcomes()[0], RotationOutcome::NotSwitched);
        assert!(std::fs::read_to_string(&auth).unwrap().contains("access-A"));
        job_until(&consumers, "the view clears", || {
            state(&ops) == (AccountRotationState::Observing, None)
        })
        .await;
        assert_eq!(consumers.prepared(), 1, "no new attempt inside the delay");
        stop.cancel();
        job.await.unwrap();
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn rotation_a_usage_refusal_after_preflight_returns_turns_on_the_old_account() {
    if !crate::tests::rooted(
        "rotation::tests::service::rotation_a_usage_refusal_after_preflight_returns_turns_on_the_old_account",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(false);
        let (service, ops, manager, store) = crate::tests::rotation::coordinator_services(
            consumers.clone(),
            minicode_kernel::Clock::system(),
        )
        .await;
        let mut state_ = passes();
        pass(&service, &mut state_).await.unwrap();
        pass(&service, &mut state_).await.unwrap();
        assert_eq!(consumers.prepared(), 1, "the preflight passed");
        stale_target_reading(&store, ops.pool().now()).await;
        consumers
            .ready
            .store(true, std::sync::atomic::Ordering::SeqCst);
        pass(&service, &mut state_).await.unwrap();
        assert_eq!(consumers.outcomes(), [RotationOutcome::NotSwitched]);
        assert!(state_.0.is_empty());
        assert_eq!(state(&ops), (AccountRotationState::Observing, None));
        assert!(
            std::fs::read_to_string(auth_file(&ops))
                .unwrap()
                .contains("access-A")
        );
        service.usage.stop().await;
        manager.stop().await;
    });
}

async fn readings_with_current(
    store: &minicode_platform::store::Store,
    now: i64,
    current_state: impl FnOnce(&mut UsageReport),
) {
    fresh_readings(store, now).await;
    let mut current = usage("A", 70.0, 10);
    current.fetched_at = Some(now);
    current.windows[0].resets_at = Some(now + 3_600_000);
    current_state(&mut current);
    let current = serde_json::to_string(&current).unwrap();
    store
        .write(move |tx| {
            tx.execute(
                "UPDATE account_usage SET result=?1 WHERE source='place:codex:default'",
                [current],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

fn switches_away_from_the_current_login(
    name: &str,
    current_state: impl FnOnce(&mut UsageReport) + Send + 'static,
) {
    if !crate::tests::rooted(name) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(true);
        let clock = minicode_kernel::ManualClock::new(1_800_000_000_000);
        let (service, ops, manager, store) =
            crate::tests::rotation::coordinator_services(consumers.clone(), clock.clock()).await;
        let now = ops.pool().now();
        readings_with_current(&store, now, current_state).await;
        set_login(&ops, &login_expiring(now + 86_400_000)).await;
        let mut state_ = passes();
        pass(&service, &mut state_).await.unwrap();
        consumers.refuse_a_session();
        for _ in 0..3 {
            pass(&service, &mut state_).await.unwrap();
        }
        assert_eq!(
            consumers.outcomes().last(),
            Some(&RotationOutcome::Switched),
            "{:?}",
            state(&ops)
        );
        assert!(
            std::fs::read_to_string(auth_file(&ops))
                .unwrap()
                .contains("access-B")
        );
        service.usage.stop().await;
        manager.stop().await;
    });
}

fn failed_with(
    reason: minicode_protocol::accounts::UsageFailureReason,
    keep_windows: bool,
) -> impl FnOnce(&mut UsageReport) + Send + 'static {
    move |report| {
        if !keep_windows {
            report.windows.clear();
        }
        report.failure = Some(minicode_protocol::accounts::UsageFailure {
            reason,
            message: "Synthetic account state".into(),
        });
    }
}

#[test]
fn rotation_leaves_a_current_login_whose_credits_ran_out() {
    switches_away_from_the_current_login(
        "rotation::tests::service::rotation_leaves_a_current_login_whose_credits_ran_out",
        failed_with(
            minicode_protocol::accounts::UsageFailureReason::CreditsExhausted,
            false,
        ),
    );
}

#[test]
fn rotation_leaves_a_current_login_the_provider_says_is_at_its_usage_limit() {
    switches_away_from_the_current_login(
        "rotation::tests::service::rotation_leaves_a_current_login_the_provider_says_is_at_its_usage_limit",
        failed_with(
            minicode_protocol::accounts::UsageFailureReason::UsageLimited,
            true,
        ),
    );
}

#[test]
fn rotation_a_login_near_expiry_stops_nothing_and_switches_after_the_window() {
    if !crate::tests::rooted(
        "rotation::tests::service::rotation_a_login_near_expiry_stops_nothing_and_switches_after_the_window",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(true);
        let clock = minicode_kernel::ManualClock::new(1_800_000_000_000);
        let (service, ops, manager, store) =
            crate::tests::rotation::coordinator_services(consumers.clone(), clock.clock()).await;
        let now = ops.pool().now();
        fresh_readings(&store, now).await;
        set_login(&ops, &login_expiring(now + 5 * 60_000)).await;
        let mut state_ = passes();
        pass(&service, &mut state_).await.unwrap();
        pass(&service, &mut state_).await.unwrap();
        assert_eq!(consumers.prepared(), 0, "nothing is interrupted");
        let view = {
            let memory = ops.rotation.lock().unwrap();
            memory.views[&Provider::Codex].clone()
        };
        assert_eq!(view.state, AccountRotationState::Waiting);
        assert!(view.next_resume_at.is_some_and(|at| at > now), "{view:?}");
        assert!(
            !consumers.outcomes().contains(&RotationOutcome::Switched),
            "no switch yet"
        );

        let after = now + 15 * 60_000;
        clock.set_ms(after);
        fresh_readings(&store, after).await;
        set_login(&ops, &login_expiring(after + 86_400_000)).await;
        for _ in 0..3 {
            pass(&service, &mut state_).await.unwrap();
        }
        assert_eq!(consumers.prepared(), 1);
        assert_eq!(
            consumers.outcomes().last(),
            Some(&RotationOutcome::Switched)
        );
        assert!(
            std::fs::read_to_string(auth_file(&ops))
                .unwrap()
                .contains("access-B")
        );
        service.usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn rotation_the_guard_under_the_lock_still_refuses_and_returns_turns() {
    if !crate::tests::rooted(
        "rotation::tests::service::rotation_the_guard_under_the_lock_still_refuses_and_returns_turns",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(true);
        let (service, ops, manager, _) = crate::tests::rotation::coordinator_services(
            consumers.clone(),
            minicode_kernel::Clock::system(),
        )
        .await;
        let near = login_expiring(ops.pool().now() + 5 * 60_000);
        let crate::records::Credential::CodexAuth { auth_json } = &near else {
            unreachable!()
        };
        let (auth, json) = (auth_file(&ops), auth_json.clone());
        *consumers.on_prepare.lock().unwrap() = Some(Box::new(move || {
            std::fs::write(&auth, json).unwrap();
        }));
        let mut state_ = passes();
        pass(&service, &mut state_).await.unwrap();
        pass(&service, &mut state_).await.unwrap();
        assert_eq!(consumers.prepared(), 1, "the preflight passed");
        assert_eq!(consumers.outcomes(), [RotationOutcome::NotSwitched]);
        assert!(
            !std::fs::read_to_string(auth_file(&ops))
                .unwrap()
                .contains("access-B")
        );
        assert!(state_.0.is_empty());
        ops.changed(Provider::Codex);
        pass(&service, &mut state_).await.unwrap();
        pass(&service, &mut state_).await.unwrap();
        assert_eq!(consumers.prepared(), 1, "retried inside the delay");
        service.usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn rotation_a_switched_wait_retries_its_resume_and_never_says_no_switch() {
    if !crate::tests::rooted(
        "rotation::tests::service::rotation_a_switched_wait_retries_its_resume_and_never_says_no_switch",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(true);
        consumers.answers.lock().unwrap().extend([
            Err(BackendError::new(ErrorCode::Unavailable, "core busy")),
            not_ready(),
        ]);
        let (service, _ops, manager, _) = crate::tests::rotation::coordinator_services(
            consumers.clone(),
            minicode_kernel::Clock::system(),
        )
        .await;
        let usage = service.usage.clone();
        let settings = service.settings.clone();
        let stop = CancellationToken::new();
        let job = tokio::spawn(service.run(stop.clone()));
        job_until(&consumers, "the failed finish was retried", || {
            consumers.outcomes().len() >= 2
        })
        .await;
        settings
            .edit_rotation(AccountRotationSetParams::Provider {
                provider: minicode_protocol::accounts::AccountProvider::Codex,
                enabled: false,
            })
            .await
            .unwrap();
        job_until(&consumers, "the wait finished", || {
            consumers.outcomes().len() >= 3
        })
        .await;
        assert!(
            consumers
                .outcomes()
                .iter()
                .all(|outcome| *outcome == RotationOutcome::Switched),
            "{:?}",
            consumers.outcomes()
        );
        stop.cancel();
        job.await.unwrap();
        usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn rotation_a_control_change_supersedes_a_waiting_rotation() {
    if !crate::tests::rooted(
        "rotation::tests::service::rotation_a_control_change_supersedes_a_waiting_rotation",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(false);
        let (service, ops, manager, _) = crate::tests::rotation::coordinator_services(
            consumers.clone(),
            minicode_kernel::Clock::system(),
        )
        .await;
        let mut state_ = passes();
        pass(&service, &mut state_).await.unwrap();
        assert_eq!(consumers.prepared(), 0, "nothing stopped yet");
        *ops.rotation
            .lock()
            .unwrap()
            .policy_generations
            .entry(Provider::Codex)
            .or_default() += 1;
        pass(&service, &mut state_).await.unwrap();
        assert_eq!(consumers.outcomes(), [RotationOutcome::Superseded]);
        service.usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn rotation_a_view_change_starts_no_model_list_read() {
    if !crate::tests::rooted(
        "rotation::tests::service::rotation_a_view_change_starts_no_model_list_read",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(false);
        let (service, ops, manager, _) = crate::tests::rotation::coordinator_services(
            consumers.clone(),
            minicode_kernel::Clock::system(),
        )
        .await;
        let mut logins = ops.events().subscribe();
        let mut views = ops.rotation_views().subscribe();
        let mut state_ = passes();
        pass(&service, &mut state_).await.unwrap();
        assert_eq!(state_.0.len(), 1, "the pass selected a target");
        assert_eq!(views.try_recv().unwrap(), Provider::Codex);
        assert!(
            matches!(
                logins.try_recv(),
                Err(tokio::sync::broadcast::error::TryRecvError::Empty)
            ),
            "no login changed"
        );
        service.usage.stop().await;
        manager.stop().await;
    });
}

mod off;

async fn blocked_target(store: &minicode_platform::store::Store, now: i64) {
    let mut target = usage("B", 20.0, 10);
    target.fetched_at = Some(now);
    target.windows.clear();
    target.failure = Some(minicode_protocol::accounts::UsageFailure {
        reason: minicode_protocol::accounts::UsageFailureReason::CreditsExhausted,
        message: "Synthetic account state".into(),
    });
    let target = serde_json::to_string(&target).unwrap();
    store.write(move |tx| {
        tx.execute("UPDATE account_usage SET result=?1 WHERE source='pool:codex:77777777-7777-4777-8777-777777777777'", [target])?;
        Ok(())
    }).await.unwrap();
}

#[test]
fn rotation_never_rereads_a_refused_blocked_login_that_has_nowhere_to_go() {
    if !crate::tests::rooted(
        "rotation::tests::service::rotation_never_rereads_a_refused_blocked_login_that_has_nowhere_to_go",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(true);
        let clock = minicode_kernel::ManualClock::new(1_800_000_000_000);
        let (service, ops, manager, store) =
            crate::tests::rotation::coordinator_services(consumers.clone(), clock.clock()).await;
        let now = ops.pool().now();
        readings_with_current(
            &store,
            now,
            failed_with(
                minicode_protocol::accounts::UsageFailureReason::CreditsExhausted,
                false,
            ),
        )
        .await;
        blocked_target(&store, now).await;
        set_login(&ops, &login_expiring(now + 86_400_000)).await;
        let source = UsageSource::Place {
            provider: minicode_protocol::accounts::AccountProvider::Codex,
            place_id: "default".into(),
        };
        let mut state_ = passes();
        pass(&service, &mut state_).await.unwrap();
        let before = service.usage.stored_report(&source).await.unwrap();
        assert!(before.is_some(), "the first pass watches the current login");
        consumers.refuse_a_session();
        let mut wakes = service.usage.ticks();
        wakes.mark_unchanged();
        for _ in 0..3 {
            pass(&service, &mut state_).await.unwrap();
        }
        assert_eq!(
            service.usage.stored_report(&source).await.unwrap(),
            before,
            "the refused report already says why; it is not read again"
        );
        assert!(
            !wakes.has_changed().unwrap(),
            "no read, so nothing wakes the loop again"
        );
        assert!(
            !consumers.outcomes().contains(&RotationOutcome::Switched),
            "{:?}",
            state(&ops)
        );
        service.usage.stop().await;
        manager.stop().await;
    });
}

#[test]
fn rotation_stays_on_a_blocked_login_until_a_session_is_refused() {
    if !crate::tests::rooted(
        "rotation::tests::service::rotation_stays_on_a_blocked_login_until_a_session_is_refused",
    ) {
        return;
    }
    runtime().block_on(async {
        let consumers = Scripted::new(true);
        let clock = minicode_kernel::ManualClock::new(1_800_000_000_000);
        let (service, ops, manager, store) =
            crate::tests::rotation::coordinator_services(consumers.clone(), clock.clock()).await;
        let now = ops.pool().now();
        readings_with_current(
            &store,
            now,
            failed_with(
                minicode_protocol::accounts::UsageFailureReason::NoSubscription,
                false,
            ),
        )
        .await;
        set_login(&ops, &login_expiring(now + 86_400_000)).await;
        let mut state_ = passes();
        for _ in 0..3 {
            pass(&service, &mut state_).await.unwrap();
        }
        assert!(
            !consumers.outcomes().contains(&RotationOutcome::Switched),
            "{:?}",
            state(&ops)
        );
        assert!(
            !std::fs::read_to_string(auth_file(&ops))
                .unwrap()
                .contains("access-B"),
            "a plan that lacks the product moves nothing until a turn is refused"
        );
        service.usage.stop().await;
        manager.stop().await;
    });
}

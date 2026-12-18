use super::*;
use crate::operations::{AccountOperations, OperationsDeps, ProbeToken, Running, TokenProbe};
use crate::rotation::GuardedActivation;
use minicode_harness::admission::RotationRequest;
use minicode_protocol::accounts::{
    AccountProvider, AccountRotationSetParams, LimitWindow, LimitWindowKind, UsageReport,
    UsageSource,
};
use minicode_runtime::{
    WorkFence,
    settings::{KnownIds, SettingsService},
};
mod consumer_wait;
mod reliability;
struct NoExternal;
#[async_trait::async_trait]
impl ProbeToken for NoExternal {
    async fn probe(&self, _: Provider, _: &str) -> Result<TokenProbe, AccountsError> {
        panic!("rotation must not probe a new token")
    }
}
#[async_trait::async_trait]
impl crate::env::OpencodeKeys for NoExternal {
    async fn open(
        &self,
    ) -> Result<Box<dyn crate::env::OpencodeKeyStore>, minicode_kernel::error::BackendError> {
        panic!("Codex rotation must not open OpenCode")
    }
}

pub(crate) fn login(account: &str) -> crate::records::Credential {
    crate::records::Credential::CodexAuth { auth_json: serde_json::json!({"auth_mode":"chatgpt","tokens":{"account_id":account,"access_token":format!("access-{account}"),"refresh_token":format!("refresh-{account}"),"id_token":"synthetic-id-token"}}).to_string() }
}

async fn services() -> (
    Fixture,
    AccountOperations,
    SettingsService,
    CredentialManager,
    UsageReport,
    crate::usage::UsageService,
) {
    services_on(Arc::new(NoHttp), Clock::system()).await
}

pub(crate) async fn services_on(
    http: Arc<dyn HttpClient>,
    clock: Clock,
) -> (
    Fixture,
    AccountOperations,
    SettingsService,
    CredentialManager,
    UsageReport,
    crate::usage::UsageService,
) {
    services_with_codex(
        http,
        clock,
        Arc::from(minicode_integrations::codex::harness()),
    )
    .await
}

pub(super) async fn services_with_codex(
    http: Arc<dyn HttpClient>,
    clock: Clock,
    codex: Arc<dyn minicode_harness::api::Harness>,
) -> (
    Fixture,
    AccountOperations,
    SettingsService,
    CredentialManager,
    UsageReport,
    crate::usage::UsageService,
) {
    use crate::{cli::AccountCli, gate::AccountGate};
    use minicode_harness::binaries::HarnessBinaries;
    use minicode_platform::process::LoginEnvironment;
    let f = fixture_on(
        vec![codex, Arc::from(minicode_integrations::pi::harness())],
        http,
        None,
        clock,
    );
    f.db.write(|tx| {
        tx.execute_batch(minicode_runtime::backend::SCHEMA)?;
        tx.execute_batch(minicode_runtime::settings::SCHEMA)?;
        Ok(())
    })
    .await
    .unwrap();
    std::fs::write(
        f.native().join("auth.json"),
        match login("A") {
            crate::records::Credential::CodexAuth { auth_json } => auth_json,
            _ => unreachable!(),
        },
    )
    .unwrap();
    let target = crate::records::new_record(
        "77777777-7777-4777-8777-777777777777".into(),
        Provider::Codex,
        &login("B"),
        f.pool.now(),
    )
    .unwrap();
    f.pool
        .save_parked(&target, Some(&login("B")))
        .await
        .unwrap();
    let settings = SettingsService::new(
        f.db.clone(),
        f.env.clock.clone(),
        KnownIds {
            harnesses: [HarnessId::new("codex")].into(),
        },
    );
    settings
        .set(
            minicode_protocol::settings::SettingChange::ProvidersBinaryPaths(
                [(
                    HarnessId::new("codex"),
                    f.home
                        .join("not-installed-codex")
                        .to_string_lossy()
                        .into_owned(),
                )]
                .into(),
            ),
        )
        .await
        .unwrap();
    settings
        .edit_rotation(AccountRotationSetParams::Provider {
            provider: AccountProvider::Codex,
            enabled: true,
        })
        .await
        .unwrap();
    let reconciler = Reconciler::new(f.pool.clone());
    let (manager, lock, _allowed) = f.manager(&reconciler).await;
    let fence = WorkFence::open(f.db.clone()).await.unwrap();
    let refresher = crate::oauth::Refresher::new(crate::oauth::RefreshDeps {
        pool: f.pool.clone(),
        lock: lock.clone(),
        manager: manager.clone(),
        reconciler: reconciler.clone(),
        fence: fence.clone(),
        events: crate::AccountEvents::new(),
        notices: Arc::new(|_| async {}.boxed()),
    });
    let ops = AccountOperations::new(OperationsDeps {
        settings: settings.clone(),
        opencode: Arc::new(NoExternal),
        pool: f.pool.clone(),
        reconciler,
        lock: lock.clone(),
        manager: manager.clone(),
        fence: fence.clone(),
        events: crate::AccountEvents::new(),
        notices: Arc::new(|_| async {}.boxed()),
        probe: Arc::new(NoExternal),
        refresh: Arc::new(refresher.clone()),
    });
    let binaries = HarnessBinaries::new(
        settings.clone(),
        Arc::new(LoginEnvironment::new(None, true)),
        minicode_kernel::GuardConfig {
            guard_exe: f.home.join("no-guard"),
            admission: None,
        },
        None,
        f.env.harnesses.iter(),
    );
    let cli = AccountCli::new(
        AccountGate::new(f.leases.clone(), f.pool.clone(), manager.clone()),
        binaries,
    );
    let usage = crate::usage::UsageService::new(cli, refresher, f.db.clone());
    ops.bind_usage(usage.clone());
    let report = UsageReport {
        windows: vec![LimitWindow {
            observed_at: None,
            kind: LimitWindowKind::Weekly,
            model: None,
            label: "Weekly".into(),
            used_percent: 20.0,
            window_minutes: 10080,
            resets_at: Some(f.pool.now() + 3_600_000),
        }],
        resets: Vec::new(),
        failure: None,
        fetched_at: Some(f.pool.now()),
        retry_at: None,
        identity_key: Some(target.identity_key),
    };
    let json = serde_json::to_string(&report).unwrap();
    f.db.write(move |tx| { tx.execute("INSERT INTO account_usage (source, result, fetched_at) VALUES ('pool:codex:77777777-7777-4777-8777-777777777777', ?1, ?2)", rusqlite::params![json, report.fetched_at])?; Ok(()) }).await.unwrap();
    let mut current_report = report.clone();
    current_report.identity_key = Some("A".into());
    current_report.windows[0].used_percent = 100.0;
    let json = serde_json::to_string(&current_report).unwrap();
    f.db.write(move |tx| { tx.execute("INSERT INTO account_usage (source, result, fetched_at) VALUES ('place:codex:default', ?1, ?2)", rusqlite::params![json, current_report.fetched_at])?; Ok(()) }).await.unwrap();
    (f, ops, settings, manager, report, usage)
}

async fn guard(
    ops: &AccountOperations,
    settings: SettingsService,
    report: UsageReport,
) -> GuardedActivation {
    let snapshot = ops.snapshot(Provider::Codex).await.unwrap();
    let current = snapshot
        .accounts
        .iter()
        .find(|account| !account.place_ids.is_empty())
        .unwrap();
    let target = snapshot
        .accounts
        .iter()
        .find(|account| account.id == "77777777-7777-4777-8777-777777777777")
        .unwrap();
    let memory = ops.rotation.lock().unwrap();
    GuardedActivation {
        request: RotationRequest {
            operation_id: "guard-test".into(),
            provider: AccountProvider::Codex,
            place_id: "default".into(),
            from_account_id: current.id.clone(),
            to_account_id: target.id.clone(),
            session_ids: Vec::new(),
        },
        generation: memory.generation(Provider::Codex),
        policy_generation: memory.policy_generation(Provider::Codex),
        from_identity: current.identity_key.clone(),
        target_identity: target.identity_key.clone(),
        usage: report,
        groups: None,
        current_source: UsageSource::Place {
            provider: AccountProvider::Codex,
            place_id: "default".into(),
        },
        settings,
    }
}

#[test]
fn a_target_moved_during_drain_is_not_stolen_and_policy_changes_refuse_mutation() {
    if !rooted(
        "tests::rotation::a_target_moved_during_drain_is_not_stolen_and_policy_changes_refuse_mutation",
    ) {
        return;
    }
    runtime().block_on(async {
        let (f, ops, settings, manager, report, _usage) = services().await;
        let expected = guard(&ops, settings.clone(), report.clone()).await;
        let original = std::fs::read(f.native().join("auth.json")).unwrap();
        settings
            .edit_rotation(AccountRotationSetParams::Account {
                provider: AccountProvider::Codex,
                account_id: "77777777-7777-4777-8777-777777777777".into(),
                included: false,
            })
            .await
            .unwrap();
        let refused = ops
            .activate_rotation(Provider::Codex, expected)
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("stale"));
        assert_eq!(
            std::fs::read(f.native().join("auth.json")).unwrap(),
            original
        );
        settings
            .edit_rotation(AccountRotationSetParams::Account {
                provider: AccountProvider::Codex,
                account_id: "77777777-7777-4777-8777-777777777777".into(),
                included: true,
            })
            .await
            .unwrap();
        let expected = guard(&ops, settings, report).await;
        f.pool
            .store
            .clear_secret(
                Provider::Codex,
                "77777777-7777-4777-8777-777777777777",
                crate::store::SecretSlot::Credential,
            )
            .await
            .unwrap();
        assert!(
            ops.activate_rotation(Provider::Codex, expected)
                .await
                .is_err()
        );
        assert_eq!(
            std::fs::read(f.native().join("auth.json")).unwrap(),
            original
        );
        assert_eq!(f.journal_rows().await, 0);
        manager.stop().await;
    });
}

#[test]
fn guarded_activation_changes_the_slot_only_with_current_positive_usage() {
    if !rooted(
        "tests::rotation::guarded_activation_changes_the_slot_only_with_current_positive_usage",
    ) {
        return;
    }
    runtime().block_on(async {
        let (f, ops, settings, manager, report, _usage) = services().await;
        let expected = guard(&ops, settings, report).await;
        ops.activate_rotation(Provider::Codex, expected)
            .await
            .unwrap();
        let actual = std::fs::read_to_string(f.native().join("auth.json")).unwrap();
        assert!(actual.contains("access-B"));
        assert!(!actual.contains("access-A"));
        assert_eq!(
            f.journal_rows().await,
            0,
            "rotation replied before the journal/spawn fence finished"
        );
        assert!(
            f.pool
                .parked(Provider::Codex, "77777777-7777-4777-8777-777777777777")
                .await
                .unwrap()
                .is_none()
        );
        manager.stop().await;
    });
}

#[test]
fn simultaneous_control_edits_preserve_sibling_provider_and_account_values() {
    if !rooted(
        "tests::rotation::simultaneous_control_edits_preserve_sibling_provider_and_account_values",
    ) {
        return;
    }
    runtime().block_on(async {
        let (f, _ops, settings, manager, _, _usage) = services().await;
        let a = settings.edit_rotation(AccountRotationSetParams::Provider {
            provider: AccountProvider::Claude,
            enabled: true,
        });
        let b = settings.edit_rotation(AccountRotationSetParams::Provider {
            provider: AccountProvider::Opencode,
            enabled: true,
        });
        let c = settings.edit_rotation(AccountRotationSetParams::Account {
            provider: AccountProvider::Codex,
            account_id: "one".into(),
            included: false,
        });
        let d = settings.edit_rotation(AccountRotationSetParams::Account {
            provider: AccountProvider::Codex,
            account_id: "two".into(),
            included: false,
        });
        let (a, b, c, d) = tokio::join!(a, b, c, d);
        a.unwrap();
        b.unwrap();
        c.unwrap();
        d.unwrap();
        let state = settings.snapshot().await.unwrap();
        assert!(
            state.accounts_auto_rotate.claude
                && state.accounts_auto_rotate.codex
                && state.accounts_auto_rotate.opencode
        );
        assert_eq!(state.accounts_rotation_excluded, ["one", "two"]);
        let _ = f;
        manager.stop().await;
    });
}

#[test]
fn keep_running_refuses_an_activation_that_rewrites_the_login() {
    if !rooted("tests::rotation::keep_running_refuses_an_activation_that_rewrites_the_login") {
        return;
    }
    runtime().block_on(async {
        let (f, ops, _settings, manager, _report, _usage) = services().await;
        let before = std::fs::read(f.native().join("auth.json")).unwrap();
        let mut running = f.lease(&f.native()).unwrap().unwrap();
        started(&mut running);
        let refused = ops
            .activate(
                Provider::Codex,
                "77777777-7777-4777-8777-777777777777".into(),
                "default".into(),
                Running::Keep,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(
                refused,
                AccountsError::Refused {
                    reason: "keep_running_unsupported",
                    ..
                }
            ),
            "{refused:?}"
        );
        let native = f.native().canonicalize().unwrap();
        assert!(
            f.leases
                .occupants()
                .iter()
                .any(|occupant| occupant.folder == native),
            "the refused change stopped the running process"
        );
        assert_eq!(std::fs::read(f.native().join("auth.json")).unwrap(), before);
        Box::new(running).exited();
        manager.stop().await;
    });
}

#[test]
fn manual_away_and_back_supersedes_the_automatic_operation_generation() {
    if !rooted(
        "tests::rotation::manual_away_and_back_supersedes_the_automatic_operation_generation",
    ) {
        return;
    }
    runtime().block_on(async {
        let (f, ops, settings, manager, report, _usage) = services().await;
        let expected = guard(&ops, settings, report).await;
        let old = expected.request.from_account_id.clone();
        ops.activate(
            Provider::Codex,
            "77777777-7777-4777-8777-777777777777".into(),
            "default".into(),
            Running::Refuse,
        )
        .await
        .unwrap();
        ops.activate(Provider::Codex, old, "default".into(), Running::Refuse)
            .await
            .unwrap();
        let before = std::fs::read(f.native().join("auth.json")).unwrap();
        assert!(
            ops.activate_rotation(Provider::Codex, expected)
                .await
                .is_err()
        );
        assert_eq!(std::fs::read(f.native().join("auth.json")).unwrap(), before);
        manager.stop().await;
    });
}

#[test]
fn stale_target_usage_after_a_drain_refuses_before_any_credential_write() {
    if !rooted(
        "tests::rotation::stale_target_usage_after_a_drain_refuses_before_any_credential_write",
    ) {
        return;
    }
    runtime().block_on(async {
        let (f, ops, settings, manager, mut report, _usage) = services().await;
        let expected = guard(&ops, settings, report.clone()).await;
        report.fetched_at = Some(f.pool.now() - crate::rotation::FRESH_MS - 1);
        let json = serde_json::to_string(&report).unwrap();
        f.db.write(move |tx| {
            tx.execute(
                "UPDATE account_usage SET result = ?1 WHERE source = 'pool:codex:77777777-7777-4777-8777-777777777777'",
                [json],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let before = std::fs::read(f.native().join("auth.json")).unwrap();
        assert!(
            ops.activate_rotation(Provider::Codex, expected)
                .await
                .unwrap_err()
                .to_string()
                .contains("fresh")
        );
        assert_eq!(std::fs::read(f.native().join("auth.json")).unwrap(), before);
        assert_eq!(f.journal_rows().await, 0);
        manager.stop().await;
    });
}

struct ReportedConsumers {
    ready: std::sync::atomic::AtomicBool,
    prepared: tokio::sync::Notify,
    finished: tokio::sync::Notify,
    changes: watch::Sender<()>,
}
impl minicode_harness::admission::RotationSessions for ReportedConsumers {
    fn changes(&self) -> watch::Receiver<()> {
        self.changes.subscribe()
    }
    fn pending(
        &self,
    ) -> futures::future::BoxFuture<
        '_,
        Result<Vec<RotationRequest>, minicode_kernel::error::BackendError>,
    > {
        async { Ok(Vec::new()) }.boxed()
    }
    fn prepare(
        &self,
        _: RotationRequest,
    ) -> futures::future::BoxFuture<
        '_,
        Result<
            minicode_harness::admission::RotationPreparation,
            minicode_kernel::error::BackendError,
        >,
    > {
        async {
            self.prepared.notify_one();
            let ready = self.ready.load(std::sync::atomic::Ordering::SeqCst);
            Ok(minicode_harness::admission::RotationPreparation {
                ready,
                blockers: if ready {
                    Vec::new()
                } else {
                    vec![minicode_protocol::accounts::RotationBlocker {
                        session_id: "child".into(),
                        reason: "subagent_running".into(),
                    }]
                },
                next_resume_at: None,
            })
        }
        .boxed()
    }
    fn finish(
        &self,
        _: RotationRequest,
        outcome: minicode_harness::admission::RotationOutcome,
    ) -> futures::future::BoxFuture<
        '_,
        Result<
            minicode_harness::admission::RotationPreparation,
            minicode_kernel::error::BackendError,
        >,
    > {
        async move {
            if outcome == minicode_harness::admission::RotationOutcome::Switched {
                self.finished.notify_one();
            }
            Ok(minicode_harness::admission::RotationPreparation {
                ready: true,
                ..Default::default()
            })
        }
        .boxed()
    }
    fn refusals(
        &self,
        _: minicode_protocol::accounts::AccountProvider,
        _: String,
        _: String,
    ) -> futures::future::BoxFuture<'_, Result<Vec<String>, minicode_kernel::error::BackendError>>
    {
        async { Ok(Vec::new()) }.boxed()
    }
    fn explain(
        &self,
        _: minicode_protocol::accounts::AccountProvider,
        _: Vec<(String, String)>,
    ) -> futures::future::BoxFuture<'_, Result<(), minicode_kernel::error::BackendError>> {
        async { Ok(()) }.boxed()
    }
    fn rotation_off(
        &self,
        _: minicode_protocol::accounts::AccountProvider,
    ) -> futures::future::BoxFuture<'_, Result<(), minicode_kernel::error::BackendError>> {
        async { Ok(()) }.boxed()
    }
}

#[test]
fn headless_coordinator_waits_for_reported_consumers_then_switches_through_account_operations() {
    if !rooted(
        "tests::rotation::headless_coordinator_waits_for_reported_consumers_then_switches_through_account_operations",
    ) {
        return;
    }
    runtime().block_on(async {
        let (f, ops, settings, manager, _, usage) = services().await;
        let consumers = Arc::new(ReportedConsumers {
            ready: std::sync::atomic::AtomicBool::new(false),
            prepared: tokio::sync::Notify::new(),
            finished: tokio::sync::Notify::new(),
            changes: watch::channel(()).0,
        });
        let service =
            crate::rotation::RotationService::new(ops, usage.clone(), settings, consumers.clone());
        let stop = tokio_util::sync::CancellationToken::new();
        let task = tokio::spawn(service.run(stop.clone()));
        tokio::time::timeout(WAIT, consumers.prepared.notified())
            .await
            .unwrap();
        assert!(
            std::fs::read_to_string(f.native().join("auth.json"))
                .unwrap()
                .contains("access-A")
        );
        assert_eq!(
            f.journal_rows().await,
            0,
            "credential operation began before reported child completion"
        );
        consumers
            .ready
            .store(true, std::sync::atomic::Ordering::SeqCst);
        consumers.changes.send_replace(());
        tokio::time::timeout(WAIT, consumers.finished.notified())
            .await
            .unwrap();
        assert!(
            std::fs::read_to_string(f.native().join("auth.json"))
                .unwrap()
                .contains("access-B")
        );
        stop.cancel();
        task.await.unwrap();
        usage.stop().await;
        manager.stop().await;
    });
}

pub(crate) async fn coordinator_services(
    sessions: Arc<dyn minicode_harness::admission::RotationSessions>,
    clock: Clock,
) -> (
    crate::rotation::RotationService,
    AccountOperations,
    CredentialManager,
    Store,
) {
    let (f, ops, settings, manager, _, usage) = services_on(Arc::new(NoHttp), clock).await;
    let service = crate::rotation::RotationService::new(ops.clone(), usage, settings, sessions);
    (service, ops, manager, f.db)
}

use minicode_client::CallError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::automations::{RemindersSet, RemindersSetParams};

use crate::support::daemon::{Daemon, DaemonOptions};

#[tokio::test]
async fn a_due_time_past_the_time_librarys_range_is_refused_naming_the_limit() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let max: i64 = 253_402_207_200_999;
    assert_eq!(jiff::Timestamp::MAX.as_millisecond(), max);
    let asked = RemindersSetParams {
        app: None,
        session_id: "00000000-0000-7000-8000-000000000000".to_owned(),
        due_at: max + 1,
    };
    let error = match client.call::<RemindersSet>(asked).await {
        Err(CallError::Server(error)) => error,
        other => panic!("expected the limit refusal, got {other:?}"),
    };
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(
        error.message,
        format!(
            "Choose a reminder time the daemon can represent: reminder_due_at_ms={max}, asked for {}",
            max + 1
        )
    );
}

struct NoTerminals;
impl minicode_runtime::paths::TerminalsInPath for NoTerminals {
    fn terminals_in_path<'a>(
        &'a self,
        _: &'a std::path::Path,
    ) -> futures::future::BoxFuture<'a, Vec<String>> {
        use futures::FutureExt;
        async { Vec::new() }.boxed()
    }
}

#[tokio::test]
async fn startup_reconciles_consumed_reminders_without_clearing_replacements() {
    use minicode_automations::{
        AutomationsModule,
        service::{AutomationDeps, AutomationOutcomes, AutomationsService},
    };
    use minicode_kernel::Clock;
    use minicode_platform::process::{LoginEnvironment, git::GitRunner};
    use minicode_runtime::backend::{blobs::Blobs, presentation::Presentation};
    use minicode_runtime::{
        ClientRequests, DesktopPresence, Module, ModuleContext, Registry, Running, start_modules,
    };
    use minicode_testkit::ScriptedHarness;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;
    let engine = crate::sessions::Engine::start(ScriptedHarness::new(Vec::new())).await;
    for id in ["old", "replacement"] {
        let session = engine.fixture.session(id, Vec::new());
        engine
            .fixture
            .save(
                &session,
                None,
                crate::sessions::fields(),
                minicode_sessions::store::SaveEvent::Changed,
            )
            .await;
    }
    engine.fixture.store.write(|tx| {
        tx.execute_batch(minicode_notifications::NotificationsModule::SCHEMA)?;
        tx.execute_batch(AutomationsModule::SCHEMA)?;
        tx.execute_batch("INSERT INTO session_reminders(session_id,due_at,fired_at) VALUES ('old',1000,1000),('replacement',2000,2000);
            INSERT INTO notifications(id,kind,title,created_at,open_consumed_at) VALUES ('reminder:old:1000','reminder','old',1000,1100),('reminder:replacement:1000','reminder','old',1000,1100);")?;
        Ok(())
    }).await.unwrap();
    let env = engine.fixture.sandbox.env();
    let git = GitRunner::with_user_umask(
        Arc::new(LoginEnvironment::new(None, true).with_inherited(env)),
        crate::support::guard(),
        0o022,
    )
    .unwrap();
    let notifications = minicode_notifications::service::NotificationService::new(
        engine.fixture.store.clone(),
        Clock::system(),
        engine.fixture.settings(),
        minicode_harness::api::HarnessRegistry::new([]),
    );
    let service =
        AutomationsService::new(
            AutomationDeps {
                store: engine.fixture.store.clone(),
                clock: Clock::system(),
                zone: Arc::new(jiff::tz::TimeZone::UTC),
                sessions: engine.module.api(),
                organization: engine.organization.clone(),
                workspace: minicode_git::automation::AutomationWorkspace::new(
                    engine.worktree_service(git, None, Arc::new(NoTerminals)),
                ),
                notifications,
                settings: engine.fixture.settings(),
                remote: None,
                presentation: Presentation::new(),
                forges: minicode_forges::Forges::new(Vec::new(), CancellationToken::new()),
                known: crate::support::known_ids(),
                storage: minicode_runtime::storage::Storage::unmeasured(),
            },
            &AutomationOutcomes::new(),
        );
    let module = AutomationsModule::new(service);
    let mut registry = Registry::new();
    module.clone().bind(&mut registry);
    let ctx = ModuleContext {
        store: engine.fixture.store.clone(),
        fence: engine.fence.clone(),
        clock: Clock::system(),
        data_dir: engine.fixture.sandbox.root().to_owned(),
        namespace: minicode_protocol::Namespace::Dev,
        desktops: DesktopPresence::watch(&engine.clients),
        requests: ClientRequests::new(engine.clients.clone(), Clock::system()),
        blobs: Blobs::new(
            engine.fixture.store.clone(),
            engine.fixture.sandbox.root(),
            Clock::system(),
        ),
    };
    let workers = start_modules(
        vec![module as Arc<dyn Running>],
        registry.take_jobs(),
        ctx,
        engine.clients.on_attach(),
    )
    .await
    .unwrap();
    workers.stop().await;
    assert_eq!(
        engine
            .fixture
            .rows("SELECT session_id,due_at FROM session_reminders ORDER BY session_id")
            .await,
        vec![vec![Some("replacement".into()), Some("2000".into())]]
    );
    engine.stop().await;
}

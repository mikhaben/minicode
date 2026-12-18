use std::path::{Path, PathBuf};

use futures::FutureExt;
use minicode_client::RawRequest;
use minicode_harness::api::{Admission, HarnessSignal, TurnOutcome};
use minicode_kernel::Clock;
use minicode_kernel::CommandId;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::Method;
use minicode_protocol::sessions::{HostProject, ProjectsOpen, ProjectsOpenParams, SessionsCreate};
use minicode_sessions::module::SessionsModule;
use minicode_testkit::scenario::{FakeLogRecord, LOG_CWD_ENV};
use minicode_testkit::{Call, ScriptStep, ScriptedHarness};
use serde_json::{Value, json};

use super::refused as refusal;
use super::{Engine, Fixture, Host, Wiring};
use crate::client::SchemaCheck;
use crate::flow::{self, Flow};
use crate::support::pause::{self, reached, release};
use crate::workspace::fixtures::Repository;

const PROBE: &str = "MINICODE_WORKTREE_CREATE_PROBE";
const BEFORE_RESOLVE: &str = "sessions.create.before_resolve";

struct Checkouts {
    repo: Repository,
    root: PathBuf,
    linked: PathBuf,
    linked_as_given: PathBuf,
}

impl Checkouts {
    async fn new() -> Checkouts {
        let repo = Repository::new().await;
        repo.write("file", "initial\n");
        repo.commit_all("initial").await;
        let linked_as_given = repo.sandbox.root().join("linked");
        repo.git(&[
            "worktree",
            "add",
            "-qb",
            "feature",
            linked_as_given.to_str().unwrap(),
        ])
        .await;
        Checkouts {
            root: std::fs::canonicalize(&repo.root).unwrap(),
            linked: std::fs::canonicalize(&linked_as_given).unwrap(),
            linked_as_given,
            repo,
        }
    }

    fn wiring(&self) -> Wiring {
        Wiring {
            git: Some(self.repo.runner.clone()),
            ..Wiring::default()
        }
    }

    async fn project(&self, module: &SessionsModule) -> HostProject {
        module.core().open_project(text(&self.root)).await.unwrap()
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn create(project: &HostProject, worktree: Option<&str>) -> Value {
    let mut params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    if let Some(worktree) = worktree {
        params["worktreeCwd"] = json!(worktree);
    }
    params
}

fn unavailable() -> (ErrorCode, Option<String>) {
    (
        ErrorCode::BadRequest,
        Some("worktree_unavailable".to_owned()),
    )
}

async fn count(engine: &Engine, table: &str) -> usize {
    engine
        .fixture
        .rows(&format!("SELECT * FROM {table}"))
        .await
        .len()
}

#[tokio::test]
async fn a_session_works_in_its_selected_worktree() {
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }),
    ]);
    let checkouts = Checkouts::new().await;
    let engine = Engine::wired(
        Fixture::new().await,
        harness,
        Clock::system(),
        checkouts.wiring(),
    )
    .await;
    let project = checkouts.project(&engine.module).await;

    let selected = text(&checkouts.linked_as_given);
    let session = engine
        .command(
            SessionsCreate::NAME,
            "selected",
            create(&project, Some(&selected)),
        )
        .await
        .unwrap()
        .session_id;
    let value = engine.fixture.find(&session).await.unwrap();
    assert_eq!(value.session.cwd, text(&checkouts.linked));
    assert_eq!(value.project_id, project.id);
    engine.send(&session, "work", "Work").await.unwrap();
    let calls = engine
        .calls_until("the harness opens", |calls| {
            calls.iter().any(|call| matches!(call, Call::Open(_)))
        })
        .await;
    let opened: Vec<&Path> = calls
        .iter()
        .filter_map(|call| match call {
            Call::Open(request) => Some(request.cwd.as_path()),
            _ => None,
        })
        .collect();
    assert_eq!(opened, [checkouts.linked.as_path()]);

    for (id, worktree) in [("empty", ""), ("own", project.cwd.as_str())] {
        let session = engine
            .command(SessionsCreate::NAME, id, create(&project, Some(worktree)))
            .await
            .unwrap()
            .session_id;
        let value = engine.fixture.find(&session).await.unwrap();
        assert_eq!(value.session.cwd, project.cwd, "{id}");
    }
    let project = engine.core().project(&project.id).await.unwrap();
    assert_eq!(project.cwd, text(&checkouts.root));
}

#[tokio::test]
async fn a_selection_that_is_no_available_worktree_of_the_project_is_refused() {
    let checkouts = Checkouts::new().await;
    let engine = Engine::wired(
        Fixture::new().await,
        ScriptedHarness::new(Vec::new()),
        Clock::system(),
        checkouts.wiring(),
    )
    .await;
    let project = checkouts.project(&engine.module).await;
    let sandbox = std::fs::canonicalize(checkouts.repo.sandbox.root()).unwrap();
    let other = sandbox.join("other");
    std::fs::create_dir(&other).unwrap();
    checkouts.repo.git_in(&other, &["init", "-q"]).await;
    let plain = sandbox.join("plain");
    std::fs::create_dir(&plain).unwrap();
    let gone = sandbox.join("gone");
    checkouts
        .repo
        .git(&["worktree", "add", "-qb", "gone", gone.to_str().unwrap()])
        .await;
    std::fs::remove_dir_all(&gone).unwrap();

    for selected in [
        text(&other),
        text(&plain),
        text(&sandbox.join("missing")),
        text(&gone),
        "linked".to_owned(),
    ] {
        let refused = engine
            .command(
                SessionsCreate::NAME,
                "refused",
                create(&project, Some(&selected)),
            )
            .await;
        assert_eq!(refusal(refused), unavailable(), "{selected}");
    }
    let unrelated = engine
        .command(
            SessionsCreate::NAME,
            "unrelated",
            create(&engine.fixture.project, Some(&text(&checkouts.linked))),
        )
        .await
        .expect_err("a project outside any repository selected a worktree");
    assert_ne!(unrelated.reason.as_deref(), Some("worktree_unavailable"));
    assert!(
        unrelated.message.contains("not a git repository"),
        "{}",
        unrelated.message
    );
    assert_eq!(count(&engine, "sessions").await, 0);
    assert_eq!(count(&engine, "receipts").await, 0);
}

#[tokio::test]
async fn a_retry_replays_after_a_restart_once_the_worktree_is_gone() {
    let checkouts = Checkouts::new().await;
    let engine = Engine::wired(
        Fixture::new().await,
        ScriptedHarness::new(Vec::new()),
        Clock::system(),
        checkouts.wiring(),
    )
    .await;
    let project = checkouts.project(&engine.module).await;
    let params = create(&project, Some(&text(&checkouts.linked)));
    let first = engine
        .command(SessionsCreate::NAME, "retried", params.clone())
        .await
        .unwrap();

    let fixture = engine.stop().await;
    let linked = text(&checkouts.linked);
    checkouts
        .repo
        .git(&["worktree", "remove", "--force", linked.as_str()])
        .await;
    assert!(!checkouts.linked.exists());
    let engine = Engine::wired(
        fixture,
        ScriptedHarness::new(Vec::new()),
        Clock::system(),
        checkouts.wiring(),
    )
    .await;

    let again = engine
        .command(SessionsCreate::NAME, "retried", params.clone())
        .await
        .unwrap();
    assert_eq!(again, first);
    assert_eq!(count(&engine, "sessions").await, 1);
    let fresh = engine.command(SessionsCreate::NAME, "fresh", params).await;
    assert_eq!(refusal(fresh), unavailable());
}

#[tokio::test]
async fn concurrent_duplicates_create_one_session() {
    let checkouts = Checkouts::new().await;
    let engine = Engine::wired(
        Fixture::new().await,
        ScriptedHarness::new(Vec::new()),
        Clock::system(),
        checkouts.wiring(),
    )
    .await;
    let project = checkouts.project(&engine.module).await;
    let params = create(&project, Some(&text(&checkouts.linked)));
    let (first, second) = tokio::join!(
        engine.command(SessionsCreate::NAME, "twice", params.clone()),
        engine.command(SessionsCreate::NAME, "twice", params.clone()),
    );
    assert_eq!(first.unwrap(), second.unwrap());
    assert_eq!(count(&engine, "sessions").await, 1);

    let host = Host::wired(ScriptedHarness::new(Vec::new()), checkouts.wiring()).await;
    let project = checkouts.project(&host.module).await;
    let params = create(&project, Some(&text(&checkouts.linked)));
    let check = SchemaCheck::default();
    let (a, b) = (
        host.client("a", &check).await,
        host.client("b", &check).await,
    );
    let request = || RawRequest {
        method: SessionsCreate::NAME.to_owned(),
        params: params.clone(),
        command_id: Some(CommandId("raced".to_owned())),
        env: None,
    };
    let (first, second) = tokio::join!(a.request(request()), b.request(request()));
    assert_eq!(first.unwrap(), second.unwrap());
    let rows = host.fixture.rows("SELECT id FROM sessions").await;
    assert_eq!(rows.len(), 1);
    check.assert_clean();
}

#[tokio::test]
async fn a_selected_create_does_not_hold_the_connection_while_git_resolves() {
    if std::env::var_os(PROBE).is_none() {
        return pause::run_alone(
            module_path!(),
            PROBE,
            "a_selected_create_does_not_hold_the_connection_while_git_resolves",
            BEFORE_RESOLVE,
        );
    }
    let checkouts = Checkouts::new().await;
    let host = Host::wired(ScriptedHarness::new(Vec::new()), checkouts.wiring()).await;
    let project = checkouts.project(&host.module).await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let request = |id: &str, worktree: Option<&str>| RawRequest {
        method: SessionsCreate::NAME.to_owned(),
        params: create(&project, worktree),
        command_id: Some(CommandId(id.to_owned())),
        env: None,
    };
    let selected = text(&checkouts.linked);
    let mut first = client.request(request("slow", Some(&selected))).boxed();
    assert!(futures::poll!(&mut first).is_pending());
    reached(BEFORE_RESOLVE).await;
    let mut again = client.request(request("slow", Some(&selected))).boxed();
    assert!(futures::poll!(&mut again).is_pending());

    let plain = client.request(request("fast", None)).await.unwrap();
    assert!(plain["sessionId"].is_string(), "{plain}");
    assert!(
        futures::poll!(&mut first).is_pending(),
        "the selected create ended before its release"
    );
    assert!(
        futures::poll!(&mut again).is_pending(),
        "the repeat ended before the release"
    );

    release(BEFORE_RESOLVE);
    let (first, again) = (first.await.unwrap(), again.await.unwrap());
    assert_eq!(first, again);
    let session = first["sessionId"].as_str().unwrap();
    let value = host.fixture.find(session).await.unwrap();
    assert_eq!(value.session.cwd, selected);
    assert_eq!(host.fixture.rows("SELECT id FROM sessions").await.len(), 2);
    check.assert_clean();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_session_starts_its_harness_process_in_the_selected_worktree() {
    let checkouts = Checkouts::new().await;
    let git_env = checkouts.repo.daemon_env();
    let mut env: Vec<(&str, &str)> = git_env
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    env.push((LOG_CWD_ENV, "1"));
    let flow = Flow::with_env(&[], &env);
    let client = flow.daemon.connect().await;
    let project = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            app: None,
            cwd: text(&checkouts.root),
        })
        .await
        .unwrap();
    let selected = text(&checkouts.linked);
    let session =
        flow::command::<SessionsCreate>(&client, "selected", create(&project, Some(&selected)))
            .await
            .unwrap()
            .session_id;
    flow::send(&client, "work", &session, "Work").await.unwrap();
    let session_start = |log: &[FakeLogRecord]| {
        log.iter().find_map(|record| match record {
            FakeLogRecord::Started {
                text_run: false,
                catalog: false,
                cwd,
                ..
            } => Some(cwd.clone()),
            _ => None,
        })
    };
    let log = flow
        .fake
        .wait("the session's harness starts", |log| {
            session_start(log).is_some()
        })
        .await;
    assert_eq!(session_start(&log).flatten(), Some(selected));
}

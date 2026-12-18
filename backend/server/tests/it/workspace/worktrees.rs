use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use minicode_git::automation::AutomationWorkspace;
use minicode_git::worktree_git::rename_host_worktree_branch;
use minicode_git::worktrees::WorktreeService;
use minicode_harness::api::{Admission, HarnessSignal, TurnOutcome};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::Method;
use minicode_protocol::sessions::{HostProject, SessionStatus, SessionsCancel, SessionsCreate};
use minicode_protocol::worktrees::{
    CreatedWorktree, WorktreeList, WorktreesCreate, WorktreesCreateParams, WorktreesList,
    WorktreesListParams, WorktreesProject, WorktreesProjectParams,
};
use minicode_testkit::{ScriptStep, ScriptedHarness};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::fixtures::{Repository, Terminals};
use crate::sessions::Engine;
use crate::support::daemon::{Daemon, DaemonOptions};
use crate::support::pause::{self, reached, release};
use crate::support::{reason, refusal};

mod diagnostics;

struct Trees {
    repo: Repository,
    engine: Engine,
    service: WorktreeService,
    root: PathBuf,
    home: PathBuf,
    project: HostProject,
}

impl Trees {
    async fn new() -> Trees {
        Trees::with(ScriptedHarness::new(Vec::new()), true).await
    }

    async fn with(harness: ScriptedHarness, with_home: bool) -> Trees {
        let repo = Repository::new().await;
        repo.write("file", "initial\n");
        repo.commit_all("initial").await;
        let engine = Engine::start(harness).await;
        let root = std::fs::canonicalize(&repo.root).unwrap();
        let home = std::fs::canonicalize(repo.sandbox.home()).unwrap();
        let project = engine.core().open_project(text(&root)).await.unwrap();
        let service = engine.worktree_service(
            repo.runner.clone(),
            with_home.then(|| home.clone()),
            Arc::new(Terminals::default()),
        );
        Trees {
            repo,
            engine,
            service,
            root,
            home,
            project,
        }
    }

    async fn create_with(
        &self,
        branch: &str,
        base: &str,
        existing: bool,
    ) -> Result<CreatedWorktree, BackendError> {
        self.service
            .create(
                params(&self.project, branch, base, existing),
                &CancellationToken::new(),
            )
            .await
    }

    async fn create(&self, branch: &str) -> CreatedWorktree {
        self.create_with(branch, "HEAD", false).await.unwrap()
    }

    async fn list(&self) -> WorktreeList {
        self.service
            .list(&self.project.id, &CancellationToken::new())
            .await
            .unwrap()
    }

    async fn branches(&self, pattern: &str) -> String {
        self.repo.git(&["branch", "--list", pattern]).await
    }

    fn root_folder(&self) -> PathBuf {
        self.home
            .join(".minicode")
            .join("worktrees")
            .join(encoded(&text(&self.root)))
    }
}

fn params(
    project: &HostProject,
    branch: &str,
    base: &str,
    existing: bool,
) -> WorktreesCreateParams {
    WorktreesCreateParams {
        project_id: project.id.clone(),
        branch: branch.to_owned(),
        base: Some(base.to_owned()),
        existing: Some(existing),
        ..Default::default()
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn encoded(path: &str) -> String {
    path.bytes()
        .map(|byte| match byte {
            b'/' => "-".to_owned(),
            b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'_' | b'.' => char::from(byte).to_string(),
            other => format!("~{other:02X}"),
        })
        .collect()
}

fn paths(list: &WorktreeList) -> Vec<&str> {
    list.worktrees
        .iter()
        .map(|tree| tree.path.as_str())
        .collect()
}

#[tokio::test]
async fn creates_only_in_the_encoded_root_and_lists_every_registered_tree() {
    let trees = Trees::new().await;
    let old = trees.home.join(".monocode/worktrees/old/wt-old");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    let outside = std::fs::canonicalize(trees.repo.sandbox.root())
        .unwrap()
        .join("outside");
    for (branch, path) in [("old", &old), ("outside", &outside)] {
        trees
            .repo
            .git(&["worktree", "add", "-qb", branch, path.to_str().unwrap()])
            .await;
    }
    let tree = trees.create("feature/task").await;
    assert_eq!(
        tree.worktree.path,
        text(&trees.root_folder().join("feature-task"))
    );
    assert_eq!(tree.worktree.branch.as_deref(), Some("feature/task"));
    assert_eq!(
        tree.default_root.as_deref(),
        Some(text(&trees.root_folder()).as_str())
    );

    let linked = trees
        .engine
        .core()
        .open_project(tree.worktree.path.clone())
        .await
        .unwrap();
    let listed = trees
        .service
        .list(&linked.id, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        listed.project_path.as_deref(),
        Some(text(&trees.root).as_str())
    );
    for path in [
        &trees.root,
        &old,
        &outside,
        &PathBuf::from(&tree.worktree.path),
    ] {
        assert!(paths(&listed).contains(&text(path).as_str()), "{path:?}");
    }
    let main = &listed.worktrees[0];
    assert!(main.is_main && main.path == text(&trees.root));
    assert_eq!((main.dirty, main.unpushed), (Some(false), Some(1)));
}

#[tokio::test]
async fn reuses_an_existing_branch_resolves_a_tag_and_refuses_invalid_refs() {
    let trees = Trees::new().await;
    trees.repo.git(&["branch", "existing"]).await;
    trees.repo.git(&["tag", "base-tag"]).await;
    let again = trees
        .create_with("existing", "HEAD", false)
        .await
        .unwrap_err();
    assert_eq!(refusal(again), reason(ErrorCode::Conflict, "branch_exists"));
    let existing = trees.create_with("existing", "HEAD", true).await.unwrap();
    assert_eq!(existing.worktree.branch.as_deref(), Some("existing"));
    let tagged = trees
        .create_with("tagged", "base-tag", false)
        .await
        .unwrap();
    assert_eq!(
        tagged.worktree.head,
        trees.repo.git(&["rev-parse", "HEAD"]).await.trim()
    );

    let bad = trees.create_with("bad", "--help", false).await.unwrap_err();
    assert_eq!(
        refusal(bad),
        reason(ErrorCode::BadRequest, "worktree_base_invalid")
    );
    assert_eq!(trees.branches("bad").await, "");
    let main = trees.create_with("main", "HEAD", false).await.unwrap_err();
    assert_eq!(
        refusal(main),
        reason(ErrorCode::Conflict, "branch_has_worktree")
    );
    for branch in ["", " -x", "@x", "a..b"] {
        let invalid = trees.create_with(branch, "HEAD", false).await.unwrap_err();
        assert_eq!(
            refusal(invalid),
            reason(ErrorCode::BadRequest, "branch_name_invalid"),
            "{branch:?}"
        );
    }
}

#[tokio::test]
async fn never_reuses_an_existing_folder_and_names_the_volume_limits() {
    let trees = Trees::new().await;
    let root = trees.list().await.default_root.unwrap();
    let target = Path::new(&root).join("existing");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("mine"), "keep").unwrap();
    let exists = trees
        .create_with("existing", "HEAD", false)
        .await
        .unwrap_err();
    assert_eq!(
        refusal(exists),
        reason(ErrorCode::Conflict, "worktree_path_exists")
    );
    assert_eq!(
        std::fs::read_to_string(target.join("mine")).unwrap(),
        "keep"
    );

    let long = "a".repeat(400);
    let overlong = trees.create_with(&long, "HEAD", false).await.unwrap_err();
    assert_eq!(
        overlong.code,
        ErrorCode::LimitExceeded,
        "{}",
        overlong.message
    );
    assert_eq!(overlong.reason.as_deref(), Some("worktree_path_too_long"));
    for part in [
        "attempted_bytes=",
        "longest_component_bytes=400",
        "name_max=",
        "Shorten",
    ] {
        assert!(overlong.message.contains(part), "{}", overlong.message);
    }
    assert!(
        !overlong.message.contains("name_max=not reported"),
        "the sandbox's volume reports NAME_MAX: {}",
        overlong.message
    );
    assert_eq!(trees.branches("existing").await, "");
    assert_eq!(trees.branches(&long).await, "");
    assert_eq!(trees.list().await.worktrees.len(), 1);
}

#[tokio::test]
async fn lists_worktrees_without_rewriting_their_index() {
    let trees = Trees::new().await;
    let tree = PathBuf::from(trees.create("feature").await.worktree.path);
    let index = trees
        .repo
        .git_in(
            &tree,
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        )
        .await;
    let index = PathBuf::from(index.trim());
    let past = SystemTime::now() - Duration::from_secs(60);
    std::fs::File::options()
        .write(true)
        .open(tree.join("file"))
        .unwrap()
        .set_modified(past)
        .unwrap();
    let before = std::fs::read(&index).unwrap();
    let listed = trees.list().await;
    let entry = listed
        .worktrees
        .iter()
        .find(|entry| entry.path == text(&tree))
        .unwrap();
    assert_eq!(entry.dirty, Some(false));
    assert_eq!(std::fs::read(&index).unwrap(), before);
}

#[tokio::test]
async fn keeps_newline_paths_and_locked_prunable_and_missing_trees() {
    let trees = Trees::new().await;
    let base = std::fs::canonicalize(trees.repo.sandbox.root()).unwrap();
    let path = base.join("quote\"\nline");
    let shown = text(&path);
    trees
        .repo
        .git(&["worktree", "add", "-qb", "odd", shown.as_str()])
        .await;
    trees.repo.git(&["worktree", "lock", shown.as_str()]).await;
    let odd = |list: WorktreeList| {
        list.worktrees
            .into_iter()
            .find(|tree| tree.branch.as_deref() == Some("odd"))
            .unwrap()
    };
    let locked = odd(trees.list().await);
    assert_eq!(locked.path, shown);
    assert!(locked.locked && !locked.missing && !locked.prunable);

    trees
        .repo
        .git(&["worktree", "unlock", shown.as_str()])
        .await;
    std::fs::remove_dir_all(&path).unwrap();
    let gone = odd(trees.list().await);
    assert_eq!(gone.path, shown);
    assert!(gone.prunable && gone.missing);
    assert_eq!((gone.dirty, gone.unpushed), (None, None));
}

#[tokio::test]
async fn a_rename_from_a_stale_expected_branch_is_refused() {
    let trees = Trees::new().await;
    let path = PathBuf::from(trees.create("mc/12345678").await.worktree.path);
    let rename = |expected: &str, branch: &str| {
        let (expected, branch) = (expected.to_owned(), branch.to_owned());
        let (runner, root, path) = (&trees.repo.runner, &trees.root, &path);
        async move {
            rename_host_worktree_branch(
                runner,
                root,
                path,
                &expected,
                &branch,
                &CancellationToken::new(),
                || async { Ok(Box::new(()) as Box<dyn Send>) },
            )
            .await
            .map_err(BackendError::from)
        }
    };
    trees
        .repo
        .git_in(&path, &["branch", "-m", "mc/12345678", "mc/users0wn"])
        .await;
    assert_eq!(
        refusal(rename("mc/12345678", "named").await.unwrap_err()),
        reason(ErrorCode::Conflict, "worktree_branch_changed")
    );
    assert_eq!(trees.branches("named").await, "");
    assert!(trees.branches("mc/users0wn").await.contains("mc/users0wn"));
    assert_eq!(
        refusal(rename("main", "named").await.unwrap_err()),
        reason(ErrorCode::BadRequest, "worktree_branch_not_automatic")
    );

    let renamed = rename("mc/users0wn", "named").await.unwrap();
    assert_eq!(
        (renamed.branch.as_deref(), renamed.path.as_path()),
        (Some("named"), path.as_path())
    );
    assert_eq!(trees.branches("mc/users0wn").await, "");
}

#[tokio::test]
async fn lists_without_a_home_and_refuses_to_create_there() {
    let trees = Trees::with(ScriptedHarness::new(Vec::new()), false).await;
    let listed = trees.list().await;
    assert_eq!(
        (
            listed.default_root.as_deref(),
            listed.project_path.as_deref()
        ),
        (None, None)
    );
    assert_eq!(paths(&listed), [text(&trees.root).as_str()]);
    assert!(listed.worktrees[0].is_main);
    let refused = trees
        .create_with("feature", "HEAD", false)
        .await
        .unwrap_err();
    assert_eq!(
        refusal(refused),
        reason(ErrorCode::Unavailable, "home_missing")
    );
    assert_eq!(trees.branches("feature").await, "");
}

#[tokio::test]
async fn a_linked_checkout_acts_for_the_main_project_and_resolves_its_base_there() {
    let trees = Trees::new().await;
    let tree = PathBuf::from(trees.create("feature").await.worktree.path);
    std::fs::write(tree.join("file"), "linked\n").unwrap();
    trees
        .repo
        .git_in(&tree, &["commit", "-qam", "linked"])
        .await;
    let projects = trees.engine.core().projects().await.unwrap().len();
    let opened = trees
        .service
        .project(&text(&tree), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(opened.project_id, trees.project.id);
    assert_eq!(
        trees.engine.core().projects().await.unwrap().len(),
        projects
    );

    let mut input = params(&trees.project, "from-linked", "HEAD", false);
    input.cwd = Some(text(&tree));
    let created = trees
        .service
        .create(input, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(created.worktree.branch.as_deref(), Some("from-linked"));
    assert_eq!(
        created.worktree.head,
        trees
            .repo
            .git_in(&tree, &["rev-parse", "HEAD"])
            .await
            .trim()
    );
    assert_eq!(
        refusal(
            trees
                .service
                .project("relative/path", &CancellationToken::new())
                .await
                .unwrap_err()
        ),
        reason(ErrorCode::BadRequest, "path_not_absolute")
    );
}

fn revoked() -> BackendError {
    BackendError::new(ErrorCode::Forbidden, "grant revoked")
}

#[tokio::test]
async fn a_revoked_grant_stops_before_each_mutation_and_cleans_up() {
    let trees = Trees::new().await;
    let root = trees.root_folder();
    let path = root.join("guarded");

    let error = guarded(&trees, &|| Err(revoked())).await;
    assert_eq!(error.code, ErrorCode::Forbidden);
    assert!(!root.exists());
    untouched(&trees).await;

    let after_root = || {
        if root.exists() {
            Err(revoked())
        } else {
            Ok(())
        }
    };
    let error = guarded(&trees, &after_root).await;
    assert_eq!(error.code, ErrorCode::Forbidden);
    assert!(!root.exists(), "the root this creation made stays");
    untouched(&trees).await;

    let before_add = || {
        if path.exists() {
            Err(revoked())
        } else {
            Ok(())
        }
    };
    let error = guarded(&trees, &before_add).await;
    assert_eq!(error.code, ErrorCode::Forbidden);
    assert!(!path.exists(), "the worktree's folder stays");
    untouched(&trees).await;
}

async fn guarded(
    trees: &Trees,
    still_allowed: &(dyn Fn() -> Result<(), BackendError> + Sync),
) -> BackendError {
    trees
        .service
        .create_allowed(
            params(&trees.project, "guarded", "HEAD", false),
            still_allowed,
            &CancellationToken::new(),
        )
        .await
        .unwrap_err()
}

async fn untouched(trees: &Trees) {
    assert_eq!(trees.branches("guarded").await, "");
    assert_eq!(trees.list().await.worktrees.len(), 1);
}

#[tokio::test]
async fn cancellation_stops_before_the_add() {
    let trees = Trees::new().await;
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let error = trees
        .service
        .create(params(&trees.project, "early", "HEAD", false), &cancelled)
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Cancelled);
    assert!(!trees.root_folder().exists());
    assert_eq!(trees.branches("early").await, "");
}

const BEFORE_ADD: &str = "worktrees.create.before_add";

const PROBE: &str = "MINICODE_WORKTREES_PROBE";

#[tokio::test]
async fn a_cancel_during_the_add_never_interrupts_it() {
    if std::env::var_os(PROBE).is_none() {
        return pause::run_alone(
            module_path!(),
            PROBE,
            "a_cancel_during_the_add_never_interrupts_it",
            BEFORE_ADD,
        );
    }
    let trees = Trees::new().await;
    let path = trees.root_folder().join("late");
    let cancel = CancellationToken::new();
    let creating = tokio::spawn({
        let (service, cancel) = (trees.service.clone(), cancel.clone());
        let params = params(&trees.project, "late", "HEAD", false);
        async move { service.create(params, &cancel).await }
    });
    reached(BEFORE_ADD).await;
    cancel.cancel();
    release(BEFORE_ADD);
    let error = creating.await.unwrap().unwrap_err();
    assert!(
        error.message.contains("worktree created at") && error.message.contains("branch late"),
        "{}",
        error.message
    );
    assert_eq!(trees.branches("late").await.trim(), "+ late");
    let listed = trees.list().await;
    assert!(paths(&listed).contains(&text(&path).as_str()), "{listed:?}");
}

#[tokio::test]
async fn an_automation_opens_the_project_and_creates_on_an_automatic_branch() {
    let trees = Trees::new().await;
    let automation = AutomationWorkspace::new(trees.service.clone());
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let refused = automation
        .create_worktree(&text(&trees.root), "HEAD", &cancelled)
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::Cancelled);
    assert!(!trees.root_folder().exists());

    let (path, branch) = automation
        .create_worktree(&text(&trees.root), "HEAD", &CancellationToken::new())
        .await
        .unwrap();
    let branch = branch.unwrap();
    let hex = branch.strip_prefix("mc/").unwrap();
    assert!(
        hex.len() == 8
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
        "{branch}"
    );
    assert_eq!(path.parent().unwrap(), trees.root_folder());
    assert!(path.is_dir());
}

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

#[tokio::test]
async fn a_failed_automation_launch_removes_its_new_worktree() {
    use minicode_automations::{
        AutomationsModule,
        service::{AutomationDeps, AutomationOutcomes, AutomationsService},
    };
    use minicode_kernel::{ClientId, Clock, CommandId};
    use minicode_protocol::automations::{
        AutomationRun, AutomationRunStatus, AutomationsRunNow, AutomationsRunsList,
        AutomationsUpsert,
    };
    use minicode_protocol::{AppId, ClientKind, Namespace};
    use minicode_runtime::backend::{blobs::Blobs, presentation::Presentation};
    use minicode_runtime::{
        Admitted, CallContext, ClientInfo, ClientRequests, DesktopPresence, Handler, Module,
        ModuleContext, Registry, Via,
    };

    let trees = Trees::new().await;
    let engine = &trees.engine;
    engine
        .fixture
        .store
        .write(|tx| {
            tx.execute_batch(minicode_notifications::NotificationsModule::SCHEMA)?;
            tx.execute_batch(AutomationsModule::SCHEMA)?;
            Ok(())
        })
        .await
        .unwrap();
    let clock = Clock::system();
    let notifications = minicode_notifications::service::NotificationService::new(
        engine.fixture.store.clone(),
        clock.clone(),
        engine.fixture.settings(),
        minicode_harness::api::HarnessRegistry::new([]),
    );
    let service = AutomationsService::new(
        AutomationDeps {
            store: engine.fixture.store.clone(),
            clock: clock.clone(),
            zone: Arc::new(jiff::tz::TimeZone::UTC),
            sessions: engine.module.api(),
            organization: engine.organization.clone(),
            workspace: AutomationWorkspace::new(trees.service.clone()),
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
    minicode_runtime::Running::bind(module.clone(), &mut registry);
    module
        .clone()
        .start(ModuleContext {
            store: engine.fixture.store.clone(),
            fence: engine.fence.clone(),
            clock: clock.clone(),
            data_dir: engine.fixture.sandbox.root().to_owned(),
            namespace: Namespace::Prod,
            desktops: DesktopPresence::watch(&engine.clients),
            requests: ClientRequests::new(engine.clients.clone(), clock.clone()),
            blobs: Blobs::new(
                engine.fixture.store.clone(),
                engine.fixture.sandbox.root(),
                clock,
            ),
        })
        .await
        .unwrap();
    let ctx = CallContext {
        client: ClientInfo {
            id: ClientId("automation-test".into()),
            kind: ClientKind::Desktop,
            name: "automation-test".into(),
            app: Some(AppId::MINICODE),
            features: Vec::new(),
            connected_at: 0,
            focused_at: None,
            window: None,
            via: Via::Socket,
            device: None,
        },
        connection: 0,
        env: None,
        grant: None,
        command_id: Some(CommandId("failed-automation-launch".into())),
        cancel: CancellationToken::new(),
    };
    let Handler::Plain(upsert) = &registry
        .method_entry(AutomationsUpsert::NAME)
        .unwrap()
        .handler
    else {
        panic!("upsert must be a plain method");
    };
    let mut params = json!({ "automation": {
        "id": "cleanup", "name": "Cleanup", "prompt": "Check", "harness": "codex",
        "model": "codex:test", "cwd": text(&trees.root), "workspaceMode": "worktree",
        "runtimeMode": "supervised", "scheduleKind": "hourly", "minute": 0,
        "time": "09:00", "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": false
    }});
    let missing = upsert(ctx.clone(), params.clone()).await.unwrap_err();
    assert_eq!(missing.code, ErrorCode::BadRequest);
    assert!(missing.message.contains("triggers"), "{missing}");
    params["automation"]["triggers"] = json!([]);
    let empty = upsert(ctx.clone(), params.clone()).await.unwrap_err();
    assert_eq!(empty.reason.as_deref(), Some("invalid_trigger"));
    assert!(empty.message.contains("triggers"), "{empty}");
    params["automation"]["triggers"] = json!([{
        "id": "hourly", "kind": "time", "scheduleKind": "hourly", "minute": 0,
        "time": "09:00", "dayOfWeek": 1
    }]);
    upsert(ctx.clone(), params).await.unwrap();
    assert!(!trees.root_folder().exists());
    assert!(trees.branches("mc/*").await.is_empty());
    let Handler::Command(run_now) = &registry
        .method_entry(AutomationsRunNow::NAME)
        .unwrap()
        .handler
    else {
        panic!("runNow must be a command");
    };
    let admitted = run_now(ctx.clone(), json!({ "id": "cleanup" }))
        .await
        .unwrap();
    let result = match admitted {
        Admitted::Effect(effect) => effect.await,
        Admitted::Done(result) => Ok(result),
    };
    let error = result.unwrap_err();
    assert_eq!(error.code, ErrorCode::BadRequest);
    assert_eq!(error.message, "the harness is not one this daemon runs");

    let Handler::Plain(runs) = &registry
        .method_entry(AutomationsRunsList::NAME)
        .unwrap()
        .handler
    else {
        panic!("runs.list must be a plain method");
    };
    let saved: Vec<AutomationRun> =
        serde_json::from_value(runs(ctx, json!({ "id": "cleanup" })).await.unwrap()).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].status, AutomationRunStatus::Failed);
    assert_eq!(saved[0].error.as_deref(), Some(error.message.as_str()));
    assert_eq!(saved[0].session_id, None);
    assert!(trees.root_folder().is_dir());
    assert_eq!(std::fs::read_dir(trees.root_folder()).unwrap().count(), 0);
    let registered = trees.list().await;
    assert_eq!(paths(&registered), [text(&trees.root).as_str()]);
    let branches = trees.branches("mc/*").await;
    assert_eq!(branches.lines().count(), 1);
    assert!(branches.starts_with("  mc/"), "{branches}");
    module.stop().await;
    trees.engine.stop().await;
}

fn held_turn() -> Vec<ScriptStep> {
    vec![
        submit(),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]
}

#[tokio::test]
async fn a_worktree_sessions_turn_holds_its_own_checkout_and_not_the_main_one() {
    let trees = Trees::with(ScriptedHarness::new(held_turn()), true).await;
    let tree = trees.create("feature").await.worktree;
    let sibling = trees
        .engine
        .core()
        .open_project(tree.path.clone())
        .await
        .unwrap();
    let create = json!({ "projectId": sibling.id, "harness": "claude", "model": "claude:sonnet-5",
        "runtimeMode": "supervised" });
    let session = trees
        .engine
        .command(SessionsCreate::NAME, "create", create.clone())
        .await
        .unwrap()
        .session_id;
    trees.engine.send(&session, "work", "Work").await.unwrap();
    let running = trees
        .engine
        .until(&session, "the turn runs", |value| {
            value.status == SessionStatus::Running
        })
        .await;

    let git = trees
        .repo
        .service()
        .with_checkout_fence(Arc::new(trees.service.clone()));
    trees.repo.git(&["branch", "other"]).await;
    trees.repo.git(&["branch", "elsewhere"]).await;
    assert_eq!(
        git.checkout(&trees.root, "other", None).await.unwrap(),
        "other"
    );
    assert_eq!(
        git.create_branch(&trees.root, "fresh").await.unwrap(),
        "fresh"
    );
    let current = trees.repo.git(&["branch", "--show-current"]).await;
    assert_eq!(current.trim(), "fresh");

    let worktree = PathBuf::from(&tree.path);
    let refused = BackendError::from(
        git.checkout(&worktree, "elsewhere", None)
            .await
            .unwrap_err(),
    );
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Busy, Some("sessions_running"))
    );
    assert_eq!(running.session.title, "claude · Work");
    assert_eq!(refused.message, running_in_checkout("Work"));
    let created = git.create_branch(&worktree, "newer").await.unwrap_err();
    assert_eq!(
        refusal(created),
        reason(ErrorCode::Busy, "sessions_running")
    );
    let in_tree = trees
        .repo
        .git(&["-C", &tree.path, "branch", "--show-current"])
        .await;
    assert_eq!(in_tree.trim(), "feature");
    assert_eq!(trees.branches("newer").await, "");

    let cancel = json!({ "sessionId": session, "runId": running.run_id.unwrap() });
    trees
        .engine
        .command(SessionsCancel::NAME, "stop", cancel)
        .await
        .unwrap();
    trees
        .engine
        .until(&session, "the turn ends", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let replay = trees
        .engine
        .command(SessionsCreate::NAME, "create", create)
        .await
        .unwrap();
    assert_eq!(replay.session_id, session);
    assert_eq!(
        git.checkout(&worktree, "elsewhere", None).await.unwrap(),
        "elsewhere"
    );
}

fn running_in_checkout(title: &str) -> String {
    format!("“{title}” is running a turn in this checkout; stop it or wait for it first")
}

#[tokio::test]
async fn a_failed_repository_listing_still_holds_off_a_branch_switch() {
    let trees = Trees::with(ScriptedHarness::new(held_turn()), true).await;
    let create = json!({ "projectId": trees.project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    let session = trees
        .engine
        .command(SessionsCreate::NAME, "create", create)
        .await
        .unwrap()
        .session_id;
    trees.engine.send(&session, "work", "Work").await.unwrap();
    let running = trees
        .engine
        .until(&session, "the turn runs", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    trees.repo.git(&["branch", "other"]).await;

    let working = trees
        .repo
        .service()
        .with_checkout_fence(Arc::new(trees.service.clone()));
    let refused = working
        .checkout(&trees.root, "other", None)
        .await
        .unwrap_err();
    let refused = BackendError::from(refused);
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Busy, Some("sessions_running"))
    );
    assert_eq!(running.session.title, "claude · Work");
    assert_eq!(refused.message, running_in_checkout("Work"));

    let no_repository = trees.repo.sandbox.root().join("no-repository");
    let failing = trees.engine.worktree_service(
        trees
            .repo
            .runner_with(&[("GIT_DIR", no_repository.into_os_string())]),
        Some(trees.home.clone()),
        Arc::new(Terminals::default()),
    );
    let fenced = trees.repo.service().with_checkout_fence(Arc::new(failing));
    let outcome = fenced.checkout(&trees.root, "other", None).await;
    let current = trees.repo.git(&["branch", "--show-current"]).await;
    assert_eq!(
        current.trim(),
        "main",
        "the branch switched under a running session: {outcome:?}"
    );
    assert!(outcome.is_err(), "{outcome:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn worktree_methods_answer_through_the_daemon() {
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let daemon = Daemon::start(DaemonOptions {
        env: repo.daemon_env(),
    });
    let client = daemon.connect().await;
    let root = text(&std::fs::canonicalize(&repo.root).unwrap());
    let project = client
        .call::<WorktreesProject>(WorktreesProjectParams { cwd: root.clone() })
        .await
        .unwrap();
    let created = client
        .call::<WorktreesCreate>(WorktreesCreateParams {
            project_id: project.project_id.clone(),
            branch: "mc/abcdef12".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(created.project_path.as_deref(), Some(root.as_str()));
    let listed = client
        .call::<WorktreesList>(WorktreesListParams {
            project_id: project.project_id,
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(
        paths(&listed),
        [root.as_str(), created.worktree.path.as_str()]
    );
}

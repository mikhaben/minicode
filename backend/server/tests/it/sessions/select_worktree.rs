use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use minicode_client::RawRequest;
use minicode_harness::api::{
    Admission, HarnessEvent, HarnessSignal, TextRunSignal, TextRunSpec, TurnOutcome,
};
use minicode_kernel::Clock;
use minicode_kernel::CommandId;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    Block, CommandReceipt, ContextUsage, HostProject, HostSession, QueuedMessage, SessionStatus,
    SessionsCreate, SessionsSelectWorktree, WorkspaceMode,
};
use minicode_runtime::ReserveOutcome;
use minicode_runtime::paths::PathLifecycle;
use minicode_sessions::store::SaveEvent;
use minicode_testkit::{ScriptStep, ScriptedHarness, TextStep};
use serde_json::{Value, json};

use super::refused as refusal;
use super::{Engine, Fixture, Host, Wiring, fields, next, user};
use crate::client::SchemaCheck;
use crate::support::pause::{self, reached, release};
use crate::workspace::fixtures::Repository;

const PROBE: &str = "MINICODE_SELECT_WORKTREE_PROBE";
const AFTER_LIST: &str = "sessions.select_worktree.after_list";
const BEFORE_RENAME: &str = "sessions.branch.before_rename";
const BRANCH_DONE: &str = "sessions.branch.done";

struct Selection {
    repo: Repository,
    engine: Engine,
    project: HostProject,
    root: PathBuf,
    linked: PathBuf,
    paths: Arc<PathLifecycle>,
    session: String,
}

impl Selection {
    async fn new() -> Selection {
        Selection::with(ScriptedHarness::new(Vec::new()), "work").await
    }

    async fn with(harness: ScriptedHarness, branch: &str) -> Selection {
        let repo = Repository::new().await;
        repo.write("file", "initial\n");
        repo.commit_all("initial").await;
        let linked = repo.sandbox.root().join("copy");
        repo.git(&["worktree", "add", "-qb", branch, linked.to_str().unwrap()])
            .await;
        let paths = Arc::new(PathLifecycle::new());
        let wiring = Wiring {
            git: Some(repo.runner.clone()),
            paths: Some(Arc::clone(&paths)),
            ..Wiring::default()
        };
        let engine = Engine::wired(Fixture::new().await, harness, Clock::system(), wiring).await;
        let root = std::fs::canonicalize(&repo.root).unwrap();
        let project = engine.core().open_project(text(&root)).await.unwrap();
        let create = json!({ "projectId": project.id, "harness": "claude",
            "model": "claude:sonnet-5", "runtimeMode": "supervised" });
        let session = engine
            .command(SessionsCreate::NAME, "create", create)
            .await
            .unwrap()
            .session_id;
        Selection {
            linked: std::fs::canonicalize(&linked).unwrap(),
            repo,
            engine,
            project,
            root,
            paths,
            session,
        }
    }

    async fn select(&self, id: &str, params: Value) -> Result<CommandReceipt, BackendError> {
        let mut params = params;
        params["sessionId"] = json!(self.session);
        self.engine
            .command(SessionsSelectWorktree::NAME, id, params)
            .await
    }

    async fn find(&self, id: &str) -> HostSession {
        self.engine.fixture.find(id).await.unwrap()
    }

    async fn patch(&self, edit: impl FnOnce(&mut HostSession)) -> HostSession {
        let current = self.find(&self.session).await;
        let changed = next(&current, edit);
        self.engine
            .fixture
            .save(&changed, Some(&current), fields(), SaveEvent::Changed)
            .await;
        changed
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn started() -> Block {
    user("u", "Work")
}

fn draft() -> Block {
    let mut block = user("draft", "Unsent work");
    if let Block::User(user) = &mut block {
        user.draft = true;
    }
    block
}

#[tokio::test]
async fn a_blank_session_moves_in_place_and_a_repeat_replays_without_git() {
    let selection = Selection::new().await;
    let params = json!({ "worktreePath": text(&selection.linked) });
    let receipt = selection.select("select", params.clone()).await.unwrap();
    assert_eq!(receipt.session_id, selection.session);
    let value = selection.find(&selection.session).await;
    assert_eq!(value.session.cwd, text(&selection.linked));
    assert_eq!(value.session.branch.as_deref(), Some("work"));

    let linked = text(&selection.linked);
    selection
        .repo
        .git(&["worktree", "remove", "--force", linked.as_str()])
        .await;
    assert_eq!(selection.select("select", params).await.unwrap(), receipt);
    let changed = selection
        .select("select", json!({ "worktreePath": "/other" }))
        .await;
    assert_eq!(
        refusal(changed),
        (
            ErrorCode::Conflict,
            Some("command_signature_mismatch".to_owned())
        )
    );
}

#[tokio::test]
async fn a_started_conversation_stays_and_a_new_one_takes_the_worktree() {
    let selection = Selection::new().await;
    let before = selection
        .patch(|value| {
            value.session.blocks = vec![Arc::new(started())];
            value.session.provider_session_id = Some("thread".to_owned());
        })
        .await;
    let params = json!({ "worktreePath": text(&selection.linked) });
    let receipt = selection.select("select", params).await.unwrap();
    assert_ne!(receipt.session_id, selection.session);
    assert_eq!(selection.find(&selection.session).await, before);
    let fresh = selection.find(&receipt.session_id).await;
    assert_eq!(fresh.session.cwd, text(&selection.linked));
    assert!(fresh.session.blocks.is_empty());
    assert_eq!(fresh.session.model, before.session.model);
    assert_eq!(fresh.session.provider_session_id, None);
    assert_eq!(fresh.project_id, selection.project.id);
}

#[tokio::test]
async fn a_branch_change_opens_a_fresh_conversation_in_the_current_copy() {
    let selection = Selection::new().await;
    let linked = text(&selection.linked);
    let before = selection
        .patch(|value| {
            value.session.cwd.clone_from(&linked);
            value.session.worktree_cwd = Some(linked.clone());
            value.session.blocks = vec![Arc::new(started())];
            value.session.provider_session_id = Some("thread".to_owned());
        })
        .await;
    let receipt = selection
        .select("branch", json!({ "mode": "current" }))
        .await
        .unwrap();
    assert_ne!(receipt.session_id, selection.session);
    assert_eq!(selection.find(&selection.session).await, before);
    let fresh = selection.find(&receipt.session_id).await;
    assert_eq!(fresh.session.cwd, linked);
    assert!(fresh.session.blocks.is_empty());
    assert_eq!(fresh.session.provider_session_id, None);
}

#[tokio::test]
async fn a_removed_copy_is_replaced_in_place_keeping_the_transcript() {
    let selection = Selection::new().await;
    selection
        .patch(|value| {
            let session = &mut value.session;
            session.worktree_removed = true;
            session.worktree_cwd = Some("/removed".to_owned());
            session.blocks = vec![Arc::new(user("u", "Preserve"))];
            session.provider_session_id = Some("stale".to_owned());
            session.context = Some(ContextUsage {
                used: 42,
                window: None,
            });
        })
        .await;
    let params = json!({ "worktreePath": text(&selection.linked) });
    let receipt = selection.select("replace", params).await.unwrap();
    assert_eq!(receipt.session_id, selection.session);
    let session = selection.find(&selection.session).await.session;
    assert!(matches!(&*session.blocks[0], Block::User(user) if user.text == "Preserve"));
    assert_eq!(session.cwd, text(&selection.linked));
    assert!(!session.worktree_removed);
    assert_eq!((session.provider_session_id, session.context), (None, None));
}

#[tokio::test]
async fn an_unstarted_conversation_records_its_mode_and_a_started_one_refuses() {
    let selection = Selection::new().await;
    selection
        .select("mode", json!({ "mode": "worktree", "base": "main" }))
        .await
        .unwrap();
    let value = selection.find(&selection.session).await;
    assert_eq!(
        (
            value.session.workspace_mode,
            value.session.worktree_base.as_deref()
        ),
        (Some(WorkspaceMode::Worktree), Some("main"))
    );
    assert_eq!(
        refusal(
            selection
                .select("foreign", json!({ "worktreePath": "/other" }))
                .await
        ),
        (
            ErrorCode::BadRequest,
            Some("worktree_unavailable".to_owned())
        )
    );
    let both = json!({ "mode": "current", "worktreePath": text(&selection.linked) });
    assert_eq!(
        refusal(selection.select("ambiguous", both).await),
        (
            ErrorCode::BadRequest,
            Some("select_worktree_invalid".to_owned())
        )
    );

    selection
        .patch(|value| value.session.blocks = vec![Arc::new(draft())])
        .await;
    let receipt = selection
        .select("base", json!({ "mode": "worktree", "base": "dev" }))
        .await
        .unwrap();
    assert_eq!(receipt.session_id, selection.session);
    let value = selection.find(&selection.session).await;
    assert_eq!(value.session.blocks, vec![Arc::new(draft())]);
    assert_eq!(value.session.worktree_base.as_deref(), Some("dev"));

    let before = selection
        .patch(|value| {
            value.session.blocks = vec![Arc::new(started())];
            value.session.workspace_mode = None;
            value.session.worktree_base = None;
        })
        .await;
    let late = selection
        .select("late-mode", json!({ "mode": "worktree", "base": "dev" }))
        .await;
    assert_eq!(
        refusal(late),
        (
            ErrorCode::BadRequest,
            Some("workspace_mode_fixed".to_owned())
        )
    );
    assert_eq!(selection.find(&selection.session).await, before);
}

#[tokio::test]
async fn first_send_preparation_keeps_the_draft_and_its_automatic_branch() {
    let turn = vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }),
    ];
    let branch = "mc/12345678";
    let selection = Selection::with(ScriptedHarness::new(turn), branch).await;
    let mismatch = json!({ "worktreePath": text(&selection.linked),
        "autoWorktreeBranch": "mc/abcdefgh" });
    assert_eq!(
        refusal(selection.select("mismatch", mismatch).await),
        (
            ErrorCode::BadRequest,
            Some("auto_worktree_branch_mismatch".to_owned())
        )
    );
    assert_eq!(
        selection.find(&selection.session).await.session.cwd,
        text(&selection.root)
    );

    selection
        .patch(|value| {
            value.session.workspace_mode = Some(WorkspaceMode::Worktree);
            value.session.worktree_base = Some("main".to_owned());
            value.session.blocks = vec![Arc::new(draft())];
        })
        .await;
    let prepare = json!({ "worktreePath": text(&selection.linked), "autoWorktreeBranch": branch });
    let receipt = selection.select("prepare", prepare.clone()).await.unwrap();
    assert_eq!(receipt.session_id, selection.session);
    let value = selection.find(&selection.session).await;
    assert_eq!(value.auto_worktree_branch.as_deref(), Some(branch));
    assert_eq!(value.session.cwd, text(&selection.linked));
    assert_eq!(value.session.blocks, vec![Arc::new(draft())]);

    let send = json!({ "sessionId": selection.session, "text": "Unsent work",
        "draftBlockId": "draft" });
    selection
        .engine
        .command("sessions.send", "send-draft", send)
        .await
        .unwrap();
    selection
        .engine
        .until(&selection.session, "the turn ends", |value| {
            value.status == SessionStatus::Idle && value.run_id.is_some()
        })
        .await;
    let late = selection.select("late-prepare", prepare).await;
    assert_eq!(
        refusal(late),
        (
            ErrorCode::BadRequest,
            Some("auto_worktree_branch_mismatch".to_owned())
        )
    );
}

#[tokio::test]
async fn selection_waits_for_a_busy_or_queued_session() {
    for reason in ["busy", "queue"] {
        let selection = Selection::new().await;
        match reason {
            "busy" => {
                selection
                    .patch(|value| {
                        value.status = SessionStatus::Running;
                        value.session.busy = true;
                    })
                    .await;
            }
            _ => {
                selection
                    .patch(|value| {
                        value.session.queued_messages = vec![QueuedMessage {
                            id: "q".to_owned(),
                            text: "Later".to_owned(),
                            ..QueuedMessage::default()
                        }];
                    })
                    .await;
            }
        }
        let params = json!({ "worktreePath": text(&selection.linked) });
        assert_eq!(
            refusal(selection.select("select", params).await),
            (ErrorCode::Busy, Some("session_busy".to_owned())),
            "{reason}"
        );
        assert_eq!(
            selection.find(&selection.session).await.session.cwd,
            text(&selection.root),
            "{reason}"
        );
    }
}

#[tokio::test]
async fn a_retry_replays_after_a_restart_once_the_worktree_is_gone() {
    let selection = Selection::new().await;
    let held = selection.paths.reserve_removal(&selection.linked).unwrap();
    let params = json!({ "worktreePath": text(&selection.linked) });
    assert_eq!(
        refusal(selection.select("held", params.clone()).await).0,
        ErrorCode::Busy
    );
    drop(held);
    let first = selection.select("select", params.clone()).await.unwrap();

    let Selection {
        engine,
        repo,
        linked,
        session,
        ..
    } = selection;
    let fixture = engine.stop().await;
    let shown = text(&linked);
    repo.git(&["worktree", "remove", "--force", shown.as_str()])
        .await;
    let wiring = Wiring {
        git: Some(repo.runner.clone()),
        ..Wiring::default()
    };
    let engine = Engine::wired(
        fixture,
        ScriptedHarness::new(Vec::new()),
        Clock::system(),
        wiring,
    )
    .await;
    let mut retry = params;
    retry["sessionId"] = json!(session);
    let again = engine
        .command(SessionsSelectWorktree::NAME, "select", retry.clone())
        .await
        .unwrap();
    assert_eq!(again, first);
    assert_eq!(
        engine.fixture.rows("SELECT id FROM sessions").await.len(),
        1
    );
    let fresh = engine
        .command(SessionsSelectWorktree::NAME, "fresh", retry)
        .await;
    assert_eq!(
        refusal(fresh),
        (
            ErrorCode::BadRequest,
            Some("worktree_unavailable".to_owned())
        )
    );
}

const BUILD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[tokio::test]
async fn a_selection_that_makes_a_session_waits_for_a_reserved_update() {
    let selection = Selection::new().await;
    let before = selection
        .select("before", json!({ "mode": "worktree" }))
        .await
        .unwrap();
    assert_eq!(
        selection.engine.fence.reserve(BUILD).await.unwrap(),
        ReserveOutcome::Reserved
    );
    assert_eq!(
        selection
            .select("before", json!({ "mode": "worktree" }))
            .await
            .unwrap(),
        before
    );
    let in_place = selection
        .select("in-place", json!({ "mode": "current" }))
        .await
        .unwrap();
    assert_eq!(in_place.session_id, selection.session);

    selection
        .patch(|value| value.session.blocks = vec![Arc::new(started())])
        .await;
    let params = json!({ "worktreePath": text(&selection.linked) });
    assert_eq!(
        refusal(selection.select("fresh", params.clone()).await),
        (ErrorCode::Busy, Some("update_reserved".to_owned()))
    );
    assert_eq!(
        selection
            .engine
            .fixture
            .rows("SELECT id FROM sessions")
            .await
            .len(),
        1
    );
    assert!(
        selection
            .engine
            .fixture
            .rows("SELECT command_id FROM receipts WHERE command_id = 'fresh'")
            .await
            .is_empty()
    );

    selection.engine.fence.release().await.unwrap();
    let fresh = selection.select("fresh", params).await.unwrap();
    assert_ne!(fresh.session_id, selection.session);
}

fn naming(answer: &str) -> ScriptedHarness {
    let turn = vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }),
    ];
    let spec = TextRunSpec {
        timeout: Duration::from_secs(45),
        threads: true,
        default_model: Some("claude-haiku-4-5".to_owned()),
        borrowable: true,
        model_pick: None,
    };
    let script = vec![
        TextStep::Emit(TextRunSignal::Event(HarnessEvent::MessageDelta {
            text: answer.into(),
        })),
        TextStep::Return(Ok(answer.to_owned())),
    ];
    ScriptedHarness::new(turn).with_text_runs(spec, script)
}

async fn named_session(selection: &Selection, temporary: &str) -> String {
    let create = json!({ "projectId": selection.project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised",
        "worktreeCwd": text(&selection.linked), "autoWorktreeBranch": temporary });
    let session = selection
        .engine
        .command(SessionsCreate::NAME, "named", create)
        .await
        .unwrap()
        .session_id;
    let value = selection.find(&session).await;
    assert_eq!(value.auto_worktree_branch.as_deref(), Some(temporary));
    assert_eq!(value.session.branch.as_deref(), Some(temporary));
    selection
        .engine
        .send(&session, "first", "Name this branch")
        .await
        .unwrap();
    session
}

#[tokio::test]
async fn the_first_message_names_an_automatic_worktree_branch() {
    let answer = r#"{"title":"Name this branch","branch":"pi naming"}"#;
    let temporary = "mc/abcdefgh";
    let selection = Selection::with(naming(answer), temporary).await;
    let session = named_session(&selection, temporary).await;
    let named = selection
        .engine
        .until(&session, "the branch is named", |value| {
            value.session.branch.as_deref() == Some("mc/pi-naming")
        })
        .await;
    assert_eq!(named.auto_worktree_branch, None);
    assert!(
        selection
            .repo
            .git(&["branch", "--list", "mc/pi-naming"])
            .await
            .contains("mc/pi-naming")
    );
    assert_eq!(
        selection.repo.git(&["branch", "--list", temporary]).await,
        ""
    );
}

enum Meanwhile {
    BranchRenamed,
    Removing,
}

#[tokio::test]
async fn first_message_naming_uses_each_machine_policy_in_git_and_the_session() {
    use minicode_protocol::settings::{BranchNamingMode, SettingChange};
    for (mode, prefix, answer, expected) in [
        (
            BranchNamingMode::Static,
            "team/mc",
            "Add Search",
            "team/mc/add-search",
        ),
        (BranchNamingMode::Static, "", "Add Search", "add-search"),
        (
            BranchNamingMode::Semantic,
            "ignored",
            "feat/Add Search",
            "feat/add-search",
        ),
        (
            BranchNamingMode::Custom,
            "ignored",
            "TEAM/ENG-42-Add.Search",
            "TEAM/ENG-42-Add.Search",
        ),
    ] {
        let temporary = "mc/abcdefgh";
        let reply = serde_json::to_string(&json!({ "title": "Name", "branch": answer })).unwrap();
        let selection = Selection::with(naming(&reply), temporary).await;
        let settings = selection.engine.fixture.settings();
        settings
            .set(SettingChange::WorktreesBranchNamingMode(mode))
            .await
            .unwrap();
        settings
            .set(SettingChange::WorktreesBranchPrefix(prefix.into()))
            .await
            .unwrap();
        settings
            .set(SettingChange::WorktreesBranchInstructions(
                "Preserve ticket spelling".into(),
            ))
            .await
            .unwrap();
        let session = named_session(&selection, temporary).await;
        let named = selection
            .engine
            .until(&session, "configured name reaches the session", |value| {
                value.session.branch.as_deref() == Some(expected)
            })
            .await;
        assert_eq!(named.auto_worktree_branch, None);
        assert_eq!(
            selection
                .repo
                .git_in(&selection.linked, &["branch", "--show-current"])
                .await
                .trim(),
            expected
        );
        assert_eq!(
            selection.repo.git(&["branch", "--list", temporary]).await,
            ""
        );
        selection.engine.stop().await;
    }
}

async fn naming_meanwhile(meanwhile: Meanwhile) {
    let answer = r#"{"title":"Name this branch","branch":"generated"}"#;
    let temporary = "mc/abcdefgh";
    let selection = Selection::with(naming(answer), temporary).await;
    let session = named_session(&selection, temporary).await;
    reached(BEFORE_RENAME).await;
    let held = match meanwhile {
        Meanwhile::BranchRenamed => {
            selection
                .repo
                .git_in(&selection.linked, &["branch", "-m", temporary, "mine"])
                .await;
            None
        }
        Meanwhile::Removing => Some(selection.paths.reserve_removal(&selection.linked).unwrap()),
    };
    release(BEFORE_RENAME);
    reached(BRANCH_DONE).await;
    let value = selection.find(&session).await;
    assert_eq!(value.auto_worktree_branch.as_deref(), Some(temporary));
    assert_eq!(value.session.branch.as_deref(), Some(temporary));
    assert_eq!(
        selection
            .repo
            .git(&["branch", "--list", "mc/generated"])
            .await,
        ""
    );
    drop(held);
    release(BRANCH_DONE);
}

#[tokio::test]
async fn a_branch_renamed_meanwhile_keeps_its_name() {
    if std::env::var_os(PROBE).is_none() {
        return pause::run_alone(
            module_path!(),
            PROBE,
            "a_branch_renamed_meanwhile_keeps_its_name",
            &format!("{BEFORE_RENAME},{BRANCH_DONE}"),
        );
    }
    naming_meanwhile(Meanwhile::BranchRenamed).await;
}

#[tokio::test]
async fn a_removal_meanwhile_keeps_the_temporary_name() {
    if std::env::var_os(PROBE).is_none() {
        return pause::run_alone(
            module_path!(),
            PROBE,
            "a_removal_meanwhile_keeps_the_temporary_name",
            &format!("{BEFORE_RENAME},{BRANCH_DONE}"),
        );
    }
    naming_meanwhile(Meanwhile::Removing).await;
}

#[tokio::test]
async fn a_stop_lets_a_rename_git_already_made_reach_the_session() {
    if std::env::var_os(PROBE).is_none() {
        return pause::run_alone(
            module_path!(),
            PROBE,
            "a_stop_lets_a_rename_git_already_made_reach_the_session",
            BRANCH_DONE,
        );
    }
    let answer = r#"{"title":"Name this branch","branch":"generated"}"#;
    let temporary = "mc/abcdefgh";
    let selection = Selection::with(naming(answer), temporary).await;
    let session = named_session(&selection, temporary).await;
    reached(BRANCH_DONE).await;
    let Selection { engine, repo, .. } = selection;
    assert!(
        repo.git(&["branch", "--list", "mc/generated"])
            .await
            .contains("mc/generated")
    );
    let mut stopping = Box::pin(engine.stop());
    let ended_first = tokio::time::timeout(Duration::from_secs(2), &mut stopping)
        .await
        .is_ok();
    release(BRANCH_DONE);
    assert!(
        !ended_first,
        "the stop ended the naming after Git renamed the branch"
    );
    let value = stopping.await.find(&session).await.unwrap();
    assert_eq!(value.session.branch.as_deref(), Some("mc/generated"));
    assert_eq!(value.auto_worktree_branch, None);
}

#[tokio::test]
async fn a_stop_before_the_rename_ends_the_naming_and_keeps_the_temporary_name() {
    if std::env::var_os(PROBE).is_none() {
        return pause::run_alone(
            module_path!(),
            PROBE,
            "a_stop_before_the_rename_ends_the_naming_and_keeps_the_temporary_name",
            BEFORE_RENAME,
        );
    }
    let answer = r#"{"title":"Name this branch","branch":"generated"}"#;
    let temporary = "mc/abcdefgh";
    let selection = Selection::with(naming(answer), temporary).await;
    let session = named_session(&selection, temporary).await;
    reached(BEFORE_RENAME).await;
    let Selection { engine, repo, .. } = selection;
    let fixture = engine.stop().await;
    release(BEFORE_RENAME);
    let value = fixture.find(&session).await.unwrap();
    assert_eq!(value.session.branch.as_deref(), Some(temporary));
    assert_eq!(value.auto_worktree_branch.as_deref(), Some(temporary));
    assert_eq!(repo.git(&["branch", "--list", "mc/generated"]).await, "");
}

#[tokio::test]
async fn git_listing_does_not_hold_the_lane() {
    if std::env::var_os(PROBE).is_none() {
        return pause::run_alone(
            module_path!(),
            PROBE,
            "git_listing_does_not_hold_the_lane",
            AFTER_LIST,
        );
    }
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let linked = repo.sandbox.root().join("copy");
    repo.git(&["worktree", "add", "-qb", "work", linked.to_str().unwrap()])
        .await;
    let wiring = Wiring {
        git: Some(repo.runner.clone()),
        ..Wiring::default()
    };
    let host = Host::wired(ScriptedHarness::new(Vec::new()), wiring).await;
    let root = std::fs::canonicalize(&repo.root).unwrap();
    let project = host.module.core().open_project(text(&root)).await.unwrap();
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let create = |id: &str| RawRequest {
        method: SessionsCreate::NAME.to_owned(),
        params: json!({ "projectId": project.id, "harness": "claude",
            "model": "claude:sonnet-5", "runtimeMode": "supervised" }),
        command_id: Some(CommandId(id.to_owned())),
        env: None,
    };
    let session = client.request(create("create")).await.unwrap()["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let select = || RawRequest {
        method: SessionsSelectWorktree::NAME.to_owned(),
        params: json!({ "sessionId": session, "worktreePath": text(&linked) }),
        command_id: Some(CommandId("slow".to_owned())),
        env: None,
    };
    let mut first = client.request(select()).boxed();
    assert!(futures::poll!(&mut first).is_pending());
    reached(AFTER_LIST).await;
    let mut again = client.request(select()).boxed();
    assert!(futures::poll!(&mut again).is_pending());

    let fast = client.request(create("fast")).await.unwrap();
    assert!(fast["sessionId"].is_string(), "{fast}");
    assert!(
        futures::poll!(&mut first).is_pending(),
        "the selection ended before its release"
    );
    assert!(
        futures::poll!(&mut again).is_pending(),
        "the repeat ended before the release"
    );

    release(AFTER_LIST);
    let (first, again) = (first.await.unwrap(), again.await.unwrap());
    assert_eq!(first, again);
    assert_eq!(first["sessionId"], json!(session));
    let value = host.fixture.find(&session).await.unwrap();
    assert_eq!(
        value.session.cwd,
        text(&std::fs::canonicalize(&linked).unwrap())
    );
    check.assert_clean();
}

#[tokio::test]
async fn a_send_admitted_meanwhile_makes_the_selection_wait() {
    if std::env::var_os(PROBE).is_none() {
        return pause::run_alone(
            module_path!(),
            PROBE,
            "a_send_admitted_meanwhile_makes_the_selection_wait",
            AFTER_LIST,
        );
    }
    let turn = vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ];
    let selection = Arc::new(Selection::with(ScriptedHarness::new(turn), "work").await);
    let selecting = tokio::spawn({
        let selection = Arc::clone(&selection);
        async move {
            let params = json!({ "worktreePath": text(&selection.linked) });
            selection.select("select", params).await
        }
    });
    reached(AFTER_LIST).await;
    selection
        .engine
        .send(&selection.session, "work", "Work")
        .await
        .unwrap();
    release(AFTER_LIST);
    assert_eq!(
        refusal(selecting.await.unwrap()),
        (ErrorCode::Busy, Some("session_busy".to_owned()))
    );
    let value = selection.find(&selection.session).await;
    assert_eq!(value.status, SessionStatus::Running);
    assert_eq!(value.session.cwd, text(&selection.root));
}

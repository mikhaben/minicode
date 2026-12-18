use crate::checkpoints::Gated;
use minicode_harness::api::{CallEnd, EditReceipt, GateCall, PatchRule, Written};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use minicode_git::checkpoints::service::CheckpointService;
use minicode_git::git::GitService;
use minicode_harness::api::{Admission, ControlOutcome, HarnessEvent, HarnessSignal};
use minicode_kernel::Clock;
use minicode_kernel::error::BackendError;
use minicode_protocol::Method;
use minicode_protocol::checkpoints::{CheckpointFile, CheckpointStatus, FileSource, UndoBlock};
use minicode_protocol::sessions::{
    Block, HostSession, SessionStatus, SessionsCancel, SessionsCompact, SessionsCreate, TurnState,
    UserBlock, Wake, WakeReason,
};
use minicode_sessions::ports::CheckpointChanged;
use minicode_sessions::ports::CheckpointHooks;
use minicode_sessions::store::SaveEvent;
use minicode_sessions::store::SessionStore;
use minicode_testkit::{Call, Gate, ScriptStep, ScriptedHarness};
use serde_json::json;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

use super::completed;
use super::{Engine, Fixture, fields, next};
use crate::workspace::fixtures::Repository;

#[derive(Default)]
struct Holds {
    ensure: bool,
    prepare: bool,
    capture: bool,
    settle: bool,
    feed: bool,
}

fn token(released: bool) -> CancellationToken {
    let token = CancellationToken::new();
    if released {
        token.cancel();
    }
    token
}

struct Watched {
    service: CheckpointService,
    _git: Repository,
    order: Mutex<Vec<String>>,
    ensure_entered: CancellationToken,
    ensure_release: CancellationToken,
    prepare_entered: CancellationToken,
    prepared: CancellationToken,
    prepare_release: CancellationToken,
    capture_release: CancellationToken,
    settle_entered: CancellationToken,
    settle_release: CancellationToken,
    status_gate: Mutex<Option<(CancellationToken, CancellationToken)>>,
    feed: Option<broadcast::Sender<CheckpointChanged>>,
}

impl Watched {
    async fn new(fixture: &Fixture, holds: Holds) -> Arc<Watched> {
        let git = Repository::new().await;
        let runner = git.runner.clone();
        let home = fixture.sandbox.home().to_owned();
        let data = fixture.sandbox.root().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let service = CheckpointService::new(&data, GitService::new(runner, home.clone()), home);
        Arc::new(Watched {
            service,
            _git: git,
            order: Mutex::default(),
            ensure_entered: CancellationToken::new(),
            ensure_release: token(!holds.ensure),
            prepare_entered: CancellationToken::new(),
            prepared: CancellationToken::new(),
            prepare_release: token(!holds.prepare),
            capture_release: token(!holds.capture),
            settle_entered: CancellationToken::new(),
            settle_release: token(!holds.settle),
            status_gate: Mutex::default(),
            feed: holds.feed.then(|| broadcast::channel(1).0),
        })
    }

    fn note(&self, hook: &str, paths: &[String]) {
        let mut order = self.order.lock().unwrap();
        if paths.is_empty() {
            order.push(hook.to_owned());
        }
        for path in paths {
            let name = Path::new(path).file_name().unwrap().to_string_lossy();
            order.push(format!("{hook}:{name}"));
        }
    }

    fn order(&self) -> Vec<String> {
        self.order.lock().unwrap().clone()
    }

    fn gate_status(&self) -> (CancellationToken, CancellationToken) {
        let gate = (CancellationToken::new(), CancellationToken::new());
        *self.status_gate.lock().unwrap() = Some(gate.clone());
        gate
    }
}

#[async_trait]
impl CheckpointHooks for Watched {
    async fn ensure(&self, session_id: &str, cwd: &Path) -> Result<Option<String>, BackendError> {
        self.note("ensure", &[]);
        self.ensure_entered.cancel();
        self.ensure_release.cancelled().await;
        CheckpointHooks::ensure(&self.service, session_id, cwd).await
    }

    async fn gate_before(
        &self,
        session_id: &str,
        cwd: &Path,
        call: GateCall,
    ) -> Result<(), BackendError> {
        self.note("prepare", &call.paths);
        self.prepare_entered.cancel();
        self.prepare_release.cancelled().await;
        let prepared = CheckpointHooks::gate_before(&self.service, session_id, cwd, call).await;
        self.prepared.cancel();
        prepared
    }

    async fn gate_granted(
        &self,
        session_id: &str,
        cwd: &Path,
        call_id: &str,
    ) -> Result<(), BackendError> {
        CheckpointHooks::gate_granted(&self.service, session_id, cwd, call_id).await
    }

    async fn gate_after(
        &self,
        session_id: &str,
        cwd: &Path,
        call_id: &str,
        receipts: Vec<EditReceipt>,
    ) -> Result<(), BackendError> {
        let paths: Vec<String> = receipts
            .iter()
            .map(|receipt| receipt.path.clone())
            .collect();
        self.note("capture", &paths);
        self.capture_release.cancelled().await;
        CheckpointHooks::gate_after(&self.service, session_id, cwd, call_id, receipts).await
    }

    async fn gate_closed(
        &self,
        session_id: &str,
        cwd: &Path,
        call_id: &str,
        end: CallEnd,
    ) -> Result<(), BackendError> {
        CheckpointHooks::gate_closed(&self.service, session_id, cwd, call_id, end).await
    }

    async fn gate_receipts(
        &self,
        session_id: &str,
        cwd: &Path,
        receipts: Vec<EditReceipt>,
    ) -> Result<(), BackendError> {
        CheckpointHooks::gate_receipts(&self.service, session_id, cwd, receipts).await
    }

    async fn settle(
        &self,
        session_id: &str,
        cwd: &Path,
        edited: Vec<String>,
    ) -> Result<Option<String>, BackendError> {
        self.settle_entered.cancel();
        self.settle_release.cancelled().await;
        CheckpointHooks::settle(&self.service, session_id, cwd, edited).await
    }

    async fn status(&self, session_id: &str, cwd: &str) -> Result<CheckpointStatus, BackendError> {
        let gate = self.status_gate.lock().unwrap().clone();
        if let Some((entered, release)) = gate {
            entered.cancel();
            release.cancelled().await;
        }
        CheckpointHooks::status(&self.service, session_id, cwd).await
    }

    fn changes(&self) -> broadcast::Receiver<CheckpointChanged> {
        match &self.feed {
            Some(feed) => feed.subscribe(),
            None => CheckpointHooks::changes(&self.service),
        }
    }

    async fn ids(&self) -> Result<Vec<String>, BackendError> {
        CheckpointHooks::ids(&self.service).await
    }

    async fn forget(&self, session_id: &str) -> Result<(), BackendError> {
        CheckpointHooks::forget(&self.service, session_id).await
    }
}

async fn start(fixture: Fixture, harness: &ScriptedHarness, watched: &Arc<Watched>) -> Engine {
    let hooks: Arc<dyn CheckpointHooks> = Arc::clone(watched) as Arc<dyn CheckpointHooks>;
    Engine::boot_with(fixture, harness.clone(), Clock::system(), Some(hooks)).await
}

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn marker(text: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::Error {
        message: text.to_owned(),
        continues: true,
        auth_required: false,
        unavailable: None,
    }))
}

fn gate_before(call: &str, path: &Path) -> ScriptStep {
    ScriptStep::EditBefore(GateCall {
        call_id: call.to_owned(),
        paths: vec![path.display().to_string()],
    })
}

fn gate_after(call: &str, path: &Path, content: &str) -> ScriptStep {
    ScriptStep::EditAfter {
        call_id: call.to_owned(),
        receipts: vec![EditReceipt {
            path: path.display().to_string(),
            original: None,
            written: Written::Text {
                content: content.to_owned(),
                rule: PatchRule::Exact,
            },
        }],
    }
}

fn edit_completed(call: &str, path: &Path) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ToolUpdated {
        call_id: call.to_owned(),
        title: Some("Edit".to_owned()),
        kind: Some("edit".to_owned()),
        status: Some("completed".to_owned()),
        detail: None,
        preview: None,
        paths: vec![path.display().to_string()],
        agent_model: None,
    }))
}

fn project_dir(fixture: &Fixture) -> PathBuf {
    PathBuf::from(&fixture.project.cwd)
}

fn settled_after(revision: u64) -> impl Fn(&HostSession) -> bool {
    move |value| value.status == SessionStatus::Idle && value.revision > revision
}

fn reviewed(value: &HostSession) -> Vec<CheckpointFile> {
    value
        .checkpoint
        .as_ref()
        .map(|status| status.files.clone())
        .unwrap_or_default()
}

fn submits(calls: &[Call]) -> usize {
    calls
        .iter()
        .filter(|call| matches!(call, Call::Submit { .. }))
        .count()
}

fn transcript(value: &HostSession) -> String {
    serde_json::to_string(&value.session.blocks).unwrap()
}

async fn session_at(engine: &Engine, cwd: &Path, command_id: &str) -> String {
    let cwd = cwd.to_owned();
    let project = SessionStore::write(&engine.fixture.store, move |tx| {
        SessionStore::add_project(tx, &cwd, "other")
    })
    .await
    .unwrap();
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    engine
        .command(SessionsCreate::NAME, command_id, params)
        .await
        .unwrap()
        .session_id
}

#[tokio::test]
async fn edit_gates_hold_the_harness_in_call_order() {
    let fixture = Fixture::new().await;
    let holds = Holds {
        prepare: true,
        ..Holds::default()
    };
    let watched = Watched::new(&fixture, holds).await;
    let dir = project_dir(&fixture);
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        gate_before("edit-a", &a),
        gate_after("edit-a", &a, "A\n"),
        gate_before("edit-b", &b),
        gate_after("edit-b", &b, "B\n"),
        marker("edits reported"),
        completed(),
    ]);
    let engine = start(fixture, &harness, &watched).await;
    let id = engine.create("create").await;
    let receipt = engine.send(&id, "send", "Edit both").await.unwrap();
    watched.prepare_entered.cancelled().await;
    assert_eq!(watched.order(), ["ensure", "prepare:a.txt"]);
    let held = engine.fixture.find(&id).await.unwrap();
    assert!(!transcript(&held).contains("edits reported"));
    watched.prepare_release.cancel();
    engine
        .until(&id, "the turn settles", settled_after(receipt.revision))
        .await;
    assert_eq!(
        watched.order(),
        [
            "ensure",
            "prepare:a.txt",
            "capture:a.txt",
            "prepare:b.txt",
            "capture:b.txt"
        ]
    );
    engine.stop().await;
}

#[tokio::test]
async fn settle_waits_for_queued_checkpoint_writes() {
    let fixture = Fixture::new().await;
    let holds = Holds {
        capture: true,
        settle: true,
        ..Holds::default()
    };
    let watched = Watched::new(&fixture, holds).await;
    let path = project_dir(&fixture).join("a.txt");
    std::fs::write(&path, "Before\n").unwrap();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        gate_before("edit", &path),
        gate_after("edit", &path, "After\n"),
        marker("edit reported"),
        completed(),
    ]);
    let engine = start(fixture, &harness, &watched).await;
    let id = engine.create("create").await;
    let receipt = engine.send(&id, "edit-file", "Edit").await.unwrap();
    watched.prepared.cancelled().await;
    std::fs::write(&path, "After\n").unwrap();
    watched.capture_release.cancel();
    watched.settle_entered.cancelled().await;
    let held = engine.fixture.find(&id).await.unwrap();
    assert!(transcript(&held).contains("edit reported"));
    assert_eq!(
        held.status,
        SessionStatus::Running,
        "settled before its checkpoint settlement"
    );
    watched.settle_release.cancel();
    let settled = engine
        .until(&id, "the turn settles", settled_after(receipt.revision))
        .await;
    assert_eq!(
        watched.order(),
        ["ensure", "prepare:a.txt", "capture:a.txt"]
    );
    let files = reviewed(&settled);
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(
        (
            files[0].relative.as_str(),
            files[0].exact,
            files[0].undoable
        ),
        ("a.txt", true, true)
    );
    let cwd = engine.fixture.project.cwd.clone();
    watched.service.undo(&id, &cwd, None, None).await.unwrap();
    engine
        .until(&id, "the undo reaches the session", |value| {
            value
                .checkpoint
                .as_ref()
                .is_some_and(|status| status.files.is_empty())
        })
        .await;
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "Before\n");
    engine.stop().await;
}

#[tokio::test]
async fn ensure_skipped_for_compaction_and_home_cwd() {
    let fixture = Fixture::new().await;
    let watched = Watched::new(&fixture, Holds::default()).await;
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
            completed(),
            submit(),
            completed(),
        ])
        .then(vec![submit(), completed()]);
    let engine = start(fixture, &harness, &watched).await;
    let id = engine.create("create").await;
    let compact = engine
        .command(SessionsCompact::NAME, "compact", json!({ "sessionId": id }))
        .await
        .unwrap();
    engine
        .until(
            &id,
            "the compaction settles",
            settled_after(compact.revision),
        )
        .await;
    let sent = engine.send(&id, "send", "Edit").await.unwrap();
    engine
        .until(&id, "the turn settles", settled_after(sent.revision))
        .await;
    assert_eq!(watched.order(), ["ensure"]);

    let at_home = session_at(&engine, Path::new("~"), "create-home").await;
    let sent = engine.send(&at_home, "send-home", "Edit").await.unwrap();
    engine
        .until(
            &at_home,
            "the home turn settles",
            settled_after(sent.revision),
        )
        .await;
    assert_eq!(watched.order(), ["ensure"]);
    assert_eq!(submits(&harness.calls()), 2);
    engine.stop().await;
}

#[tokio::test]
async fn a_turn_cancelled_during_ensure_never_starts() {
    let fixture = Fixture::new().await;
    let holds = Holds {
        ensure: true,
        ..Holds::default()
    };
    let watched = Watched::new(&fixture, holds).await;
    let harness = ScriptedHarness::new(Vec::new());
    let engine = start(fixture, &harness, &watched).await;
    let id = engine.create("create").await;
    let receipt = engine.send(&id, "send", "Edit").await.unwrap();
    watched.ensure_entered.cancelled().await;
    let running = engine.fixture.find(&id).await.unwrap();
    let params = json!({ "sessionId": id, "runId": running.run_id.unwrap() });
    engine
        .command(SessionsCancel::NAME, "stop", params)
        .await
        .unwrap();
    watched.ensure_release.cancel();
    engine
        .until(
            &id,
            "the cancelled turn settles",
            settled_after(receipt.revision),
        )
        .await;
    let calls = harness.calls();
    assert_eq!(submits(&calls), 0, "{calls:#?}");
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, Call::Interrupt { .. })),
        "{calls:#?}"
    );
    engine.stop().await;
}

fn woke() -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::TurnStarted {
        wake: Wake {
            reason: WakeReason::Background,
            summary: None,
        },
    })
}

fn said(text: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::MessageDelta {
        text: text.to_owned(),
    }))
}

fn background(task: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::BackgroundUpdated {
        tasks: vec![task.to_owned()],
        agents: 0,
    }))
}

fn turns(value: &HostSession) -> Vec<(bool, String, String)> {
    let mut turns: Vec<(bool, String, String)> = Vec::new();
    for block in &value.session.blocks {
        match &**block {
            Block::User(user) if !user.draft => {
                turns.push((user.wake.is_some(), user.text.clone(), String::new()));
            }
            Block::Assistant(reply) => {
                if let Some(turn) = turns.last_mut() {
                    turn.2.push_str(&reply.text);
                }
            }
            _ => {}
        }
    }
    turns
}

fn settled_turns(value: &HostSession) -> usize {
    value
        .session
        .blocks
        .iter()
        .filter(|block| {
            matches!(&***block, Block::User(UserBlock { turn: Some(turn), .. })
                if turn.state == TurnState::Settled)
        })
        .count()
}

#[tokio::test]
async fn a_wake_while_a_settlement_waits_for_checkpoints_runs_after_it() {
    let fixture = Fixture::new().await;
    let holds = Holds {
        settle: true,
        ..Holds::default()
    };
    let watched = Watched::new(&fixture, holds).await;
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        said("Edited."),
        completed(),
        woke(),
        said("The tests passed."),
        completed(),
        background("npm run dev"),
    ]);
    let engine = start(fixture, &harness, &watched).await;
    let id = engine.create("create").await;
    engine.send(&id, "edit-file", "Edit").await.unwrap();
    watched.settle_entered.cancelled().await;
    engine
        .until(&id, "every signal reached the core", |value| {
            value.session.background_tasks == ["npm run dev"]
        })
        .await;
    watched.settle_release.cancel();
    let value = engine
        .until(&id, "both turns settle", |value| {
            value.status == SessionStatus::Idle && settled_turns(value) == 2
        })
        .await;
    assert_eq!(
        turns(&value),
        [
            (false, "Edit".to_owned(), "Edited.".to_owned()),
            (true, String::new(), "The tests passed.".to_owned()),
        ]
    );
    engine.stop().await;
}

#[tokio::test]
async fn two_wakes_while_a_settlement_waits_for_checkpoints_both_run_after_it() {
    let fixture = Fixture::new().await;
    let holds = Holds {
        settle: true,
        ..Holds::default()
    };
    let watched = Watched::new(&fixture, holds).await;
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        said("Edited."),
        completed(),
        woke(),
        said("A"),
        completed(),
        woke(),
        said("B"),
        completed(),
        background("npm run dev"),
    ]);
    let engine = start(fixture, &harness, &watched).await;
    let id = engine.create("create").await;
    engine.send(&id, "edit-file", "Edit").await.unwrap();
    watched.settle_entered.cancelled().await;
    engine
        .until(&id, "every signal reached the core", |value| {
            value.session.background_tasks == ["npm run dev"]
        })
        .await;
    watched.settle_release.cancel();
    let value = engine
        .until(&id, "all three turns settle", |value| {
            value.status == SessionStatus::Idle && settled_turns(value) == 3
        })
        .await;
    assert_eq!(
        turns(&value),
        [
            (false, "Edit".to_owned(), "Edited.".to_owned()),
            (true, String::new(), "A".to_owned()),
            (true, String::new(), "B".to_owned()),
        ]
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_wake_before_a_turn_reaches_the_harness_runs_after_that_turn() {
    let fixture = Fixture::new().await;
    let holds = Holds {
        ensure: true,
        ..Holds::default()
    };
    let watched = Watched::new(&fixture, holds).await;
    let gate = Gate::default();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        completed(),
        ScriptStep::Wait(gate.clone()),
        woke(),
        said("The tests passed."),
        completed(),
        background("npm run dev"),
        submit(),
        said("Going on."),
        completed(),
    ]);
    let engine = start(fixture, &harness, &watched).await;
    let id = engine.create("create").await;
    let compact = engine
        .command(SessionsCompact::NAME, "compact", json!({ "sessionId": id }))
        .await
        .unwrap();
    engine
        .until(
            &id,
            "the compaction settles",
            settled_after(compact.revision),
        )
        .await;
    engine.send(&id, "go-on", "Go on").await.unwrap();
    watched.ensure_entered.cancelled().await;
    gate.release();
    engine
        .until(&id, "every signal reached the core", |value| {
            value.session.background_tasks == ["npm run dev"]
        })
        .await;
    watched.ensure_release.cancel();
    let value = engine
        .until(&id, "all three turns settle", |value| {
            value.status == SessionStatus::Idle && settled_turns(value) == 3
        })
        .await;
    let [_, sent, wake] = &turns(&value)[..] else {
        panic!("three turns in {:#?}", value.session.blocks);
    };
    assert_eq!(sent, &(false, "Go on".to_owned(), "Going on.".to_owned()));
    assert_eq!(wake, &(true, String::new(), "The tests passed.".to_owned()));
    assert_eq!(submits(&harness.calls()), 1);
    engine.stop().await;
}

#[tokio::test]
async fn an_unavailable_checkpoint_is_a_notice_and_the_turn_goes_on() {
    let fixture = Fixture::new().await;
    let watched = Watched::new(&fixture, Holds::default()).await;
    let harness = ScriptedHarness::new(Vec::new()).then(vec![submit(), completed()]);
    let missing = fixture.sandbox.root().join("missing");
    let engine = start(fixture, &harness, &watched).await;
    let id = session_at(&engine, &missing, "create").await;
    let sent = engine.send(&id, "send", "Edit").await.unwrap();
    let settled = engine
        .until(&id, "the turn settles", settled_after(sent.revision))
        .await;
    assert!(
        transcript(&settled).contains("Checkpoint unavailable: "),
        "{settled:#?}"
    );
    assert_eq!(submits(&harness.calls()), 1);
    engine.stop().await;
}

#[tokio::test]
async fn a_completion_without_a_start_is_not_undoable() {
    let fixture = Fixture::new().await;
    let watched = Watched::new(&fixture, Holds::default()).await;
    let path = project_dir(&fixture).join("a.txt");
    std::fs::write(&path, "Already changed\n").unwrap();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        edit_completed("late", &path),
        completed(),
    ]);
    let engine = start(fixture, &harness, &watched).await;
    let id = engine.create("create").await;
    let sent = engine.send(&id, "late-event", "Edit").await.unwrap();
    let settled = engine
        .until(&id, "the turn settles", settled_after(sent.revision))
        .await;
    assert_eq!(watched.order(), ["ensure"]);
    let files = reviewed(&settled);
    let files: Vec<_> = files
        .iter()
        .map(|file| (file.relative.as_str(), file.source, file.undo_block))
        .collect();
    assert_eq!(
        files,
        [("a.txt", FileSource::Unwatched, Some(UndoBlock::Unwatched))]
    );
    let cwd = engine.fixture.project.cwd.clone();
    assert!(watched.service.undo(&id, &cwd, None, None).await.is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "Already changed\n");
    engine.stop().await;
}

#[tokio::test]
async fn a_review_read_for_a_former_folder_does_not_attach() {
    let fixture = Fixture::new().await;
    let watched = Watched::new(&fixture, Holds::default()).await;
    let harness = ScriptedHarness::new(Vec::new());
    let dir = project_dir(&fixture);
    let moved = fixture.sandbox.root().join("moved");
    std::fs::create_dir(&moved).unwrap();
    let engine = start(fixture, &harness, &watched).await;
    let id = engine.create("create").await;
    let cwd = engine.fixture.project.cwd.clone();
    let path = dir.join("a.txt");
    std::fs::write(&path, "before\n").unwrap();
    let paths = [path.display().to_string()];
    watched.service.ensure(&id, &dir).await.unwrap();
    watched.service.prepare(&id, &dir, &paths).await.unwrap();
    std::fs::write(&path, "after\n").unwrap();
    watched.service.capture(&id, &dir, &paths).await.unwrap();
    let attached = engine
        .until(&id, "the capture's review attaches", |value| {
            reviewed(value).len() == 1
        })
        .await;
    assert!(reviewed(&attached)[0].undoable);

    std::fs::write(&path, "other\n").unwrap();
    let (entered, release) = watched.gate_status();
    watched
        .service
        .keep(&id, &cwd, Some("none"), None)
        .await
        .unwrap();
    entered.cancelled().await;
    let mut relocated = next(&attached, |value| {
        value.session.cwd = moved.display().to_string();
    });
    relocated.checkpoint.clone_from(&attached.checkpoint);
    engine
        .fixture
        .save(&relocated, Some(&attached), fields(), SaveEvent::Changed)
        .await;
    *watched.status_gate.lock().unwrap() = None;
    release.cancel();

    let moved_cwd = moved.display().to_string();
    watched
        .service
        .keep(&id, &moved_cwd, Some("none"), None)
        .await
        .unwrap();
    let refreshed = engine
        .until(&id, "the new folder's review attaches", |value| {
            value.revision > relocated.revision
        })
        .await;
    assert_eq!(refreshed.revision, relocated.revision + 1, "{refreshed:#?}");
    assert_eq!(refreshed.checkpoint, Some(CheckpointStatus::default()));
    engine.stop().await;
}

#[tokio::test]
async fn a_lost_forget_is_read_again_after_the_core_falls_behind() {
    let fixture = Fixture::new().await;
    let holds = Holds {
        feed: true,
        ..Holds::default()
    };
    let watched = Watched::new(&fixture, holds).await;
    let feed = watched.feed.clone().unwrap();
    let harness = ScriptedHarness::new(Vec::new());
    let dir = project_dir(&fixture);
    let engine = start(fixture, &harness, &watched).await;
    let id = engine.create("create").await;
    let path = dir.join("a.txt");
    std::fs::write(&path, "before\n").unwrap();
    let paths = [path.display().to_string()];
    watched.service.ensure(&id, &dir).await.unwrap();
    watched.service.prepare(&id, &dir, &paths).await.unwrap();
    std::fs::write(&path, "after\n").unwrap();
    watched.service.capture(&id, &dir, &paths).await.unwrap();
    let change = CheckpointChanged {
        session_id: id.clone(),
        cwd: Some(dir.clone()),
    };
    feed.send(change).unwrap();
    engine
        .until(&id, "the review attaches", |value| {
            reviewed(value).len() == 1
        })
        .await;
    watched.service.forget(&id).await.unwrap();
    for n in 0..3 {
        let lost = CheckpointChanged {
            session_id: format!("gone-{n}"),
            cwd: None,
        };
        feed.send(lost).unwrap();
    }
    engine
        .until(&id, "the missed forget clears the stored review", |value| {
            value
                .checkpoint
                .as_ref()
                .is_some_and(|status| status.files.is_empty())
        })
        .await;
    engine.stop().await;
}

#[tokio::test]
async fn deleting_a_session_removes_its_checkpoint_folder() {
    let fixture = Fixture::new().await;
    let git = Repository::new().await;
    let home = fixture.sandbox.home().to_owned();
    let data = fixture.sandbox.root().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let service = Arc::new(CheckpointService::new(
        &data,
        GitService::new(git.runner.clone(), home.clone()),
        home,
    ));
    let hooks = Arc::clone(&service) as Arc<dyn CheckpointHooks>;
    let engine = Engine::boot_with(
        fixture,
        ScriptedHarness::new(Vec::new()),
        Clock::system(),
        Some(hooks),
    )
    .await;
    let id = engine.create("create").await;
    let cwd = PathBuf::from(&engine.fixture.project.cwd);
    let made = [cwd.join("made.txt").display().to_string()];
    service.ensure(&id, &cwd).await.unwrap();
    service.prepare(&id, &cwd, &made).await.unwrap();
    std::fs::write(cwd.join("made.txt"), "agent\n").unwrap();
    service.capture(&id, &cwd, &made).await.unwrap();
    let folder = data.join("checkpoints").join(&id);
    assert!(folder.is_dir());
    engine
        .core()
        .delete_session(&minicode_kernel::SessionId(id.clone()))
        .await
        .unwrap();
    assert!(!folder.exists());
    engine.stop().await;
}

#[tokio::test]
async fn boot_removes_the_checkpoints_of_sessions_that_no_longer_exist() {
    let fixture = Fixture::new().await;
    let home = fixture.sandbox.home().to_owned();
    let git = Repository::new().await;
    let data = fixture.sandbox.root().join("data");
    let orphan = data.join("checkpoints").join("gone-session");
    std::fs::create_dir_all(&orphan).unwrap();
    std::fs::write(orphan.join("note"), "left by an unfinished deletion").unwrap();
    let service = Arc::new(CheckpointService::new(
        &data,
        GitService::new(git.runner.clone(), home.clone()),
        home,
    ));
    let hooks = Arc::clone(&service) as Arc<dyn CheckpointHooks>;
    let engine = Engine::boot_with(
        fixture,
        ScriptedHarness::new(Vec::new()),
        Clock::system(),
        Some(hooks),
    )
    .await;
    assert!(!orphan.exists());
    assert!(data.join("checkpoints").is_dir());
    engine.stop().await;
}

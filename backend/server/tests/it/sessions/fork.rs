use std::sync::Arc;

use bytes::Bytes;
use minicode_harness::api::{
    Admission, ControlOutcome, FreshReason, HarnessEvent, HarnessSignal, ResumeRef,
};
use minicode_integrations::antigravity;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, CommandId, SessionId};
use minicode_protocol::sessions::{
    AgentModeSetting, Block, CommandReceipt, HostSession, ImageBlock, ImageRef, NativeAgent,
    NativeAvailability, NativeControlProfile, NativeInteraction, NativeInteractionKind, RequestId,
    RuntimeMode, SessionDeleteParams, SessionForkParams, SessionStatus, SessionsConfigure,
    SessionsCreate, SessionsDelete, SessionsDraft, SessionsEditLastTurn, SessionsFork,
    SessionsSend,
};
use minicode_protocol::{AppId, Method};
use minicode_runtime::backend::blobs::Blobs;
use minicode_runtime::blobs::{BlobId, BlobLimit, BlobStore, NewBlob};
use minicode_sessions::decide::CommandContext;
use minicode_sessions::media::SessionMedia;
use minicode_sessions::store::SaveEvent;
use minicode_testkit::{Gate, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Engine, Fixture, Host, Wiring, completed, fields, opens, submits};
use crate::client::SchemaCheck;

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn reply(text: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::MessageDelta {
        text: text.to_owned(),
    }))
}

fn idle_with(turns: usize) -> impl Fn(&HostSession) -> bool {
    move |value| {
        value.status == SessionStatus::Idle
            && value
                .session
                .blocks
                .iter()
                .filter(|block| {
                    matches!(&***block, Block::User(user) if !user.draft && user.started_at.is_some())
                })
                .count()
                == turns
            && !value.session.busy
    }
}

async fn fork(engine: &Engine, id: &str, session: &str) -> Result<CommandReceipt, BackendError> {
    engine
        .command(SessionsFork::NAME, id, json!({ "sessionId": session }))
        .await
}

#[tokio::test]
async fn fork_copies_conversation_settings_instructions_and_worktree_omits_transient_state_and_replays_receipt()
 {
    let harness =
        ScriptedHarness::new(Vec::new()).then(vec![submit(), reply("First answer."), completed()]);
    let engine = Engine::start(harness).await;
    let created = engine
        .command(
            SessionsCreate::NAME,
            "create-rich",
            json!({
                "projectId": engine.fixture.project.id,
                "harness": "claude",
                "model": "claude:opus",
                "modelSettings": { "effort": "high" },
                "runtimeMode": "auto-accept-edits",
                "objectives": ["Keep changes minimal"],
                "fallbackModels": [{ "harness": "claude", "model": "claude:sonnet" }],
                "presentation": { "title": "claude · Auth work" },
            }),
        )
        .await
        .unwrap();
    let orig_id = created.session_id;
    engine
        .send(&orig_id, "turn-1", "Inspect auth")
        .await
        .unwrap();
    engine.until(&orig_id, "turn 1 settled", idle_with(1)).await;
    engine
        .command(
            SessionsDraft::NAME,
            "draft-1",
            json!({ "sessionId": orig_id, "text": "Unsent draft" }),
        )
        .await
        .unwrap();
    let mut stored = engine.fixture.find(&orig_id).await.unwrap();
    stored.session.branch = Some("feat/auth".to_owned());
    stored.session.worktree_cwd = Some(format!("{}/wt", engine.fixture.project.cwd));
    stored.session.background_tasks = vec!["cargo watch".to_owned()];
    stored.session.parent_session_id = Some("parent-1".to_owned());
    stored.session.automation_id = Some("auto-1".to_owned());
    stored.seen_at = None;
    engine
        .fixture
        .save(&stored, None, fields(), SaveEvent::Changed)
        .await;
    let fixture = engine.stop().await;
    let engine = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), Clock::system()).await;

    let first = fork(&engine, "fork-1", &orig_id).await.unwrap();
    let replay = fork(&engine, "fork-1", &orig_id).await.unwrap();
    assert_eq!(first, replay);
    assert_ne!(first.session_id, orig_id);
    assert_eq!(first.revision, 1);

    let orig = engine.fixture.find(&orig_id).await.unwrap();
    let forked = engine.fixture.find(&first.session_id).await.unwrap();
    assert_eq!(forked.session.title, "claude · Auth work (fork)");
    assert_eq!(forked.session.harness, orig.session.harness);
    assert_eq!(forked.session.model, "claude:opus");
    assert_eq!(
        forked
            .session
            .model_settings
            .get("effort")
            .map(String::as_str),
        Some("high")
    );
    assert_eq!(forked.session.runtime_mode, RuntimeMode::AutoAcceptEdits);
    assert_eq!(
        forked
            .objectives
            .iter()
            .map(|o| o.text.as_str())
            .collect::<Vec<_>>(),
        ["Keep changes minimal"]
    );
    assert_eq!(forked.session.fallback_models.len(), 1);
    assert_eq!(forked.session.branch.as_deref(), Some("feat/auth"));
    assert_eq!(forked.session.worktree_cwd, orig.session.worktree_cwd);
    assert_eq!(forked.seen_at, Some(forked.updated_at));
    assert!(!forked.archived);
    assert!(forked.session.provider_session_id.is_none());
    assert!(forked.session.provider_transcript.is_none());
    assert!(forked.session.background_tasks.is_empty());
    assert!(forked.session.parent_session_id.is_none());
    assert!(forked.session.automation_id.is_none());
    assert!(forked.session.queued_messages.is_empty());
    assert!(forked.session.sending.is_empty());
    assert!(forked.session.usage_limit.is_none());
    assert!(forked.checkpoint.is_none());
    assert!(forked.attributes.is_empty());
    assert!(
        !forked
            .session
            .blocks
            .iter()
            .any(|block| matches!(&**block, Block::User(u) if u.draft))
    );
    assert!(
        orig.session
            .blocks
            .iter()
            .any(|block| matches!(&**block, Block::User(u) if u.draft))
    );
    engine.stop().await;
}

#[tokio::test]
async fn fork_blobs_survive_deleting_either_chat_and_collect_when_both_are_deleted() {
    let engine = Engine::start(ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        reply("Generated."),
        completed(),
    ]))
    .await;
    let check = SchemaCheck::default();
    let blobs = Blobs::new(
        engine.fixture.store.clone(),
        engine.fixture.sandbox.root(),
        Clock::system(),
    );
    let attachment_id = BlobId::new();
    blobs
        .put(
            NewBlob {
                id: attachment_id.clone(),
                name: "notes.txt".to_owned(),
                mime_type: "text/plain".to_owned(),
                size: 5,
                limit: BlobLimit {
                    name: "upload",
                    max: 1024,
                },
                app: Some(AppId::MINICODE),
            },
            Bytes::from_static(b"hello"),
            None,
        )
        .await
        .unwrap();

    let project_id = engine.fixture.project.id.clone();
    let orig = engine
        .module
        .core()
        .command(
            SessionsCreate::NAME,
            json!({
                "projectId": project_id,
                "harness": "claude",
                "model": "claude:sonnet-5",
                "runtimeMode": "supervised",
            }),
            CommandContext {
                user_origin: true,
                ..CommandContext::system(CommandId("create-blobs".into()), AppId::MINICODE)
            },
        )
        .await
        .unwrap()
        .session_id;
    engine
        .module
        .core()
        .command(
            SessionsSend::NAME,
            json!({
                "sessionId": orig,
                "text": "Read this",
                "attachments": [{
                    "blobId": attachment_id.as_str(),
                    "name": "notes.txt",
                    "mimeType": "text/plain",
                    "kind": "file",
                    "size": 5
                }]
            }),
            CommandContext {
                user_origin: true,
                ..CommandContext::system(CommandId("send-blob".into()), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
    engine.until(&orig, "orig idle", idle_with(1)).await;

    let media = SessionMedia::new(engine.module.core().clone(), blobs.clone());
    let generated = media
        .save_generated_image(&SessionId(orig.clone()), "iVBORw0KGgo=", "chart")
        .await
        .unwrap();
    let image_id = BlobId::parse(&generated.blob_id).unwrap();
    let mut with_image = engine.fixture.find(&orig).await.unwrap();
    with_image
        .session
        .blocks
        .push(Arc::new(Block::Image(ImageBlock {
            id: "img-1".to_owned(),
            image: ImageRef {
                blob_id: generated.blob_id.clone(),
                name: "chart.png".to_owned(),
                mime_type: "image/png".to_owned(),
                size: generated.size,
                alt: None,
            },
        })));
    engine
        .fixture
        .save(&with_image, None, fields(), SaveEvent::Changed)
        .await;
    let fixture = engine.stop().await;
    let host = Host::on(fixture, ScriptedHarness::new(Vec::new()), Wiring::default()).await;
    let client = host.client("desk-2", &check).await;
    let blobs = Blobs::new(
        host.fixture.store.clone(),
        host.fixture.sandbox.root(),
        Clock::system(),
    );

    let fork_a = client
        .command::<SessionsFork>(
            CommandId("fork-a".into()),
            SessionForkParams {
                session_id: orig.clone(),
                app: None,
            },
        )
        .await
        .unwrap()
        .session_id;
    let fork_b = client
        .command::<SessionsFork>(
            CommandId("fork-b".into()),
            SessionForkParams {
                session_id: orig.clone(),
                app: None,
            },
        )
        .await
        .unwrap()
        .session_id;

    let delete_one = |cmd: &str, session_id: &str| {
        let client = &client;
        let project_id = project_id.clone();
        let cmd = CommandId(cmd.to_owned());
        let session_id = session_id.to_owned();
        async move {
            client
                .command::<SessionsDelete>(
                    cmd,
                    SessionDeleteParams {
                        project_id,
                        session_id,
                        app: None,
                    },
                )
                .await
                .unwrap();
        }
    };

    delete_one("del-fork-b", &fork_b).await;
    assert_eq!(
        blobs.read(&attachment_id, 0, 5).await.unwrap().data,
        Bytes::from_static(b"hello")
    );
    assert!(blobs.read(&image_id, 0, 8).await.is_ok());

    delete_one("del-orig", &orig).await;
    assert_eq!(
        blobs.read(&attachment_id, 0, 5).await.unwrap().data,
        Bytes::from_static(b"hello")
    );
    assert!(blobs.read(&image_id, 0, 8).await.is_ok());

    delete_one("del-fork-a", &fork_a).await;
    assert_eq!(
        blobs.read(&attachment_id, 0, 5).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        blobs.read(&image_id, 0, 8).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    check.assert_clean();
    drop(host);
}

#[tokio::test]
async fn non_antigravity_fork_continues_via_handoff_and_never_resumes_original() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), reply("Noted secret-alpha."), completed()])
        .then(vec![submit(), reply("It was secret-alpha."), completed()]);
    let engine = Engine::start(harness).await;
    let orig = engine.create("create").await;
    engine
        .send(&orig, "t1", "Remember secret-alpha")
        .await
        .unwrap();
    let orig_after = engine.until(&orig, "orig turn 1", idle_with(1)).await;
    let orig_conv = orig_after.session.provider_session_id.clone().unwrap();

    let forked = fork(&engine, "fork", &orig).await.unwrap().session_id;
    engine
        .send(&forked, "t2", "What was the secret?")
        .await
        .unwrap();
    engine.until(&forked, "fork turn 2", idle_with(2)).await;

    let calls = engine.harness.calls();
    let opened = opens(&calls);
    assert_eq!(opened.len(), 2);
    assert_eq!(opened[1].resume, None);
    assert_eq!(opened[1].fork_from, None);
    let prompt = &submits(&calls)[1].text;
    assert!(prompt.contains("<minicode kind=\"handoff\""), "{prompt}");
    assert!(prompt.contains("Remember secret-alpha"), "{prompt}");
    assert!(prompt.contains("Noted secret-alpha."), "{prompt}");
    assert_eq!(
        engine
            .fixture
            .find(&orig)
            .await
            .unwrap()
            .session
            .provider_session_id
            .as_deref(),
        Some(orig_conv.as_str())
    );
    assert_eq!(
        engine
            .fixture
            .find(&orig)
            .await
            .unwrap()
            .session
            .blocks
            .len(),
        orig_after.session.blocks.len()
    );
    engine.stop().await;
}

#[tokio::test]
async fn antigravity_fork_uses_native_fork_and_falls_back_on_error_or_original_turns() {
    let agy_desc = antigravity::harness().descriptor().clone();
    let agy = ScriptedHarness::new(Vec::new())
        .with_descriptor(agy_desc)
        .then(vec![
            submit(),
            reply("Reply one."),
            completed(),
            submit(),
            reply("Reply two on original."),
            completed(),
        ])
        .then(vec![submit(), reply("Native fork reply."), completed()])
        .then(vec![
            ScriptStep::LoseResume(FreshReason::ConversationMissing),
            submit(),
            reply("Fallback handoff reply."),
            completed(),
        ])
        .then(vec![
            submit(),
            reply("Moved original fallback."),
            completed(),
        ]);
    let claude = ScriptedHarness::new(vec![submit(), reply("Claude switched."), completed()]);
    let engine = Engine::wired(
        Fixture::new().await,
        claude,
        Clock::system(),
        Wiring {
            also: vec![agy.clone()],
            ..Wiring::default()
        },
    )
    .await;
    let orig = engine
        .command(
            SessionsCreate::NAME,
            "create-agy",
            json!({
                "projectId": engine.fixture.project.id,
                "harness": "antigravity",
                "model": "antigravity:gemini-3.5-pro",
                "runtimeMode": "supervised",
            }),
        )
        .await
        .unwrap()
        .session_id;
    engine.send(&orig, "o1", "Turn one").await.unwrap();
    let orig_t1 = engine.until(&orig, "orig t1", idle_with(1)).await;
    let orig_conv = orig_t1.session.provider_session_id.clone().unwrap();

    let native_fork = fork(&engine, "fork-native", &orig)
        .await
        .unwrap()
        .session_id;
    engine
        .send(&native_fork, "f1", "Continue natively")
        .await
        .unwrap();
    let native_done = engine
        .until(&native_fork, "native fork t2", idle_with(2))
        .await;
    assert_ne!(
        native_done.session.provider_session_id.as_deref(),
        Some(orig_conv.as_str())
    );
    let calls = agy.calls();
    assert_eq!(opens(&calls)[1].resume, None);
    assert_eq!(
        opens(&calls)[1].fork_from,
        Some(ResumeRef(orig_conv.clone()))
    );
    assert!(
        !submits(&calls)[1]
            .text
            .contains("<minicode kind=\"handoff\"")
    );

    let failed_fork = fork(&engine, "fork-fail", &orig).await.unwrap().session_id;
    engine
        .send(&failed_fork, "f2", "Continue after fail")
        .await
        .unwrap();
    engine
        .until(&failed_fork, "failed fork t2", idle_with(2))
        .await;
    let calls = agy.calls();
    assert_eq!(opens(&calls)[2].fork_from, Some(ResumeRef(orig_conv)));
    assert!(
        submits(&calls)[2]
            .text
            .contains("<minicode kind=\"handoff\"")
    );
    assert!(submits(&calls)[2].text.contains("Turn one"));

    let stale_fork = fork(&engine, "fork-stale", &orig).await.unwrap().session_id;
    let switched_fork = fork(&engine, "fork-switch", &orig)
        .await
        .unwrap()
        .session_id;
    engine
        .send(&orig, "o2", "Turn two on original")
        .await
        .unwrap();
    engine.until(&orig, "orig t2", idle_with(2)).await;

    engine
        .send(&stale_fork, "f3", "Continue without turn two")
        .await
        .unwrap();
    engine
        .until(&stale_fork, "stale fork t2", idle_with(2))
        .await;
    let calls = agy.calls();
    assert_eq!(opens(&calls).last().unwrap().fork_from, None);
    assert_eq!(opens(&calls).last().unwrap().resume, None);
    let stale_prompt = &submits(&calls).last().unwrap().text;
    assert!(
        stale_prompt.contains("<minicode kind=\"handoff\""),
        "{stale_prompt}"
    );
    assert!(stale_prompt.contains("Turn one"), "{stale_prompt}");
    assert!(
        !stale_prompt.contains("Turn two on original"),
        "{stale_prompt}"
    );

    engine
        .command(
            SessionsConfigure::NAME,
            "switch-to-claude",
            json!({
                "sessionId": switched_fork,
                "harness": "claude",
                "model": "claude:sonnet-5",
                "runtimeMode": "supervised",
            }),
        )
        .await
        .unwrap();
    engine
        .send(&switched_fork, "f4", "Continue on Claude")
        .await
        .unwrap();
    engine
        .until(&switched_fork, "switched fork t2", idle_with(2))
        .await;
    let claude_calls = engine.harness.calls();
    assert_eq!(opens(&claude_calls)[0].resume, None);
    assert!(
        submits(&claude_calls)[0]
            .text
            .contains("<minicode kind=\"handoff\"")
    );
    engine.stop().await;
}

#[tokio::test]
async fn fork_refuses_empty_running_waiting_sending_agent_and_minibot() {
    let gate = Gate::default();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        ScriptStep::Wait(gate.clone()),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let empty = engine.create("create-empty").await;
    let err = fork(&engine, "fork-empty", &empty).await.unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_deref()),
        (ErrorCode::BadRequest, Some("session_empty"))
    );

    engine.send(&empty, "run-1", "Working").await.unwrap();
    engine
        .until(&empty, "running", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    let err = fork(&engine, "fork-running", &empty).await.unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_deref()),
        (ErrorCode::Busy, Some("session_running"))
    );

    let agent_err = engine
        .core()
        .command(
            SessionsFork::NAME,
            json!({ "sessionId": empty }),
            CommandContext::system(CommandId("fork-agent".into()), AppId::MINICODE),
        )
        .await
        .unwrap_err();
    assert_eq!(
        (agent_err.code, agent_err.reason.as_deref()),
        (ErrorCode::Forbidden, Some("user_only"))
    );

    gate.release();
    engine.until(&empty, "settled", idle_with(1)).await;

    engine
        .command(
            SessionsSend::NAME,
            "hold-1",
            json!({ "sessionId": empty, "text": "Undoable", "undoMs": 10_000 }),
        )
        .await
        .unwrap();
    let err = fork(&engine, "fork-sending", &empty).await.unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_deref()),
        (ErrorCode::Busy, Some("session_sending"))
    );

    let minibot = engine
        .core()
        .command(
            SessionsCreate::NAME,
            json!({
                "projectId": engine.fixture.project.id,
                "harness": "claude",
                "model": "claude:sonnet-5",
                "runtimeMode": "supervised",
            }),
            CommandContext {
                user_origin: true,
                ..CommandContext::system(CommandId("create-bot".into()), AppId::new("minibot"))
            },
        )
        .await
        .unwrap()
        .session_id;
    let bot_err = engine
        .core()
        .command(
            SessionsFork::NAME,
            json!({ "sessionId": minibot }),
            CommandContext {
                user_origin: true,
                ..CommandContext::system(CommandId("fork-bot".into()), AppId::new("minibot"))
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        (bot_err.code, bot_err.reason.as_deref()),
        (ErrorCode::Unsupported, Some("fork_unsupported"))
    );

    let mut waiting = engine.fixture.find(&empty).await.unwrap();
    waiting.session.sending.clear();
    waiting.session.pending_question = Some(minicode_protocol::sessions::PendingQuestion {
        request_id: RequestId("q-2".into()),
        title: None,
        questions: Vec::new(),
        auto_resolve_at: None,
    });
    engine
        .fixture
        .save(&waiting, None, fields(), SaveEvent::Changed)
        .await;
    let fixture = engine.stop().await;
    let engine = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), Clock::system()).await;
    let err = fork(&engine, "fork-question", &empty).await.unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_deref()),
        (ErrorCode::Busy, Some("session_needs_input"))
    );
    engine.stop().await;
}

async fn wait_host(host: &Host, id: &str, pred: impl Fn(&HostSession) -> bool) -> HostSession {
    let mut events = host.events();
    loop {
        if let Some(value) = host.fixture.find(id).await
            && pred(&value)
        {
            return value;
        }
        let _ = events.recv().await;
    }
}

#[tokio::test]
async fn fork_of_a_fork_before_any_turn_carries_original_history_after_original_is_deleted() {
    let agy_desc = antigravity::harness().descriptor().clone();
    let agy = ScriptedHarness::new(Vec::new())
        .with_descriptor(agy_desc)
        .then(vec![submit(), reply("Noted secret-beta."), completed()])
        .then(vec![submit(), reply("Native fork of fork."), completed()])
        .then(vec![
            submit(),
            reply("Handoff after original deleted."),
            completed(),
        ]);
    let host = Host::wired(
        ScriptedHarness::new(Vec::new()),
        Wiring {
            also: vec![agy.clone()],
            ..Wiring::default()
        },
    )
    .await;
    let check = SchemaCheck::default();
    let client = host.client("desk", &check).await;
    let project_id = host.fixture.project.id.clone();

    let orig = host
        .module
        .core()
        .command(
            SessionsCreate::NAME,
            json!({
                "projectId": project_id,
                "harness": "antigravity",
                "model": "antigravity:gemini-3.5-pro",
                "runtimeMode": "supervised",
            }),
            CommandContext {
                user_origin: true,
                ..CommandContext::system(CommandId("create-chain".into()), AppId::MINICODE)
            },
        )
        .await
        .unwrap()
        .session_id;
    host.module
        .core()
        .command(
            SessionsSend::NAME,
            json!({ "sessionId": orig, "text": "Remember secret-beta" }),
            CommandContext {
                user_origin: true,
                ..CommandContext::system(CommandId("send-orig".into()), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
    let orig_after = wait_host(&host, &orig, idle_with(1)).await;
    let orig_conv = orig_after.session.provider_session_id.clone().unwrap();

    let fork_1 = client
        .command::<SessionsFork>(
            CommandId("fork-1".into()),
            SessionForkParams {
                session_id: orig.clone(),
                app: None,
            },
        )
        .await
        .unwrap()
        .session_id;
    let fork_2_live = client
        .command::<SessionsFork>(
            CommandId("fork-2-live".into()),
            SessionForkParams {
                session_id: fork_1.clone(),
                app: None,
            },
        )
        .await
        .unwrap()
        .session_id;
    let fork_2_deleted = client
        .command::<SessionsFork>(
            CommandId("fork-2-deleted".into()),
            SessionForkParams {
                session_id: fork_1.clone(),
                app: None,
            },
        )
        .await
        .unwrap()
        .session_id;

    host.module
        .core()
        .command(
            SessionsSend::NAME,
            json!({ "sessionId": fork_2_live, "text": "Continue before delete" }),
            CommandContext {
                user_origin: true,
                ..CommandContext::system(CommandId("send-f2-live".into()), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
    wait_host(&host, &fork_2_live, idle_with(2)).await;
    let calls = agy.calls();
    assert_eq!(opens(&calls)[1].resume, None);
    assert_eq!(opens(&calls)[1].fork_from, Some(ResumeRef(orig_conv)));
    assert!(
        !submits(&calls)[1]
            .text
            .contains("<minicode kind=\"handoff\"")
    );

    client
        .command::<SessionsDelete>(
            CommandId("del-orig".into()),
            SessionDeleteParams {
                project_id,
                session_id: orig.clone(),
                app: None,
            },
        )
        .await
        .unwrap();

    host.module
        .core()
        .command(
            SessionsSend::NAME,
            json!({ "sessionId": fork_2_deleted, "text": "What was the secret?" }),
            CommandContext {
                user_origin: true,
                ..CommandContext::system(CommandId("send-f2-del".into()), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
    wait_host(&host, &fork_2_deleted, idle_with(2)).await;
    let calls = agy.calls();
    assert_eq!(opens(&calls)[2].resume, None);
    assert_eq!(opens(&calls)[2].fork_from, None);
    let handoff_prompt = &submits(&calls)[2].text;
    assert!(
        handoff_prompt.contains("<minicode kind=\"handoff\""),
        "{handoff_prompt}"
    );
    assert!(
        handoff_prompt.contains("Remember secret-beta"),
        "{handoff_prompt}"
    );
    assert!(
        handoff_prompt.contains("Noted secret-beta."),
        "{handoff_prompt}"
    );

    check.assert_clean();
    drop(host);
}

#[tokio::test]
async fn fork_of_off_child_drops_parent_link_and_keeps_off_agent_mode() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), reply("Child answer."), completed()])
        .then(vec![submit(), reply("Fork answer."), completed()]);
    let engine = Engine::start(harness).await;
    let orig_id = engine
        .command(
            SessionsCreate::NAME,
            "create-off-child",
            json!({
                "projectId": engine.fixture.project.id,
                "harness": "claude",
                "model": "claude:sonnet-5",
                "runtimeMode": "supervised",
                "agentMode": "off",
            }),
        )
        .await
        .unwrap()
        .session_id;
    engine
        .send(&orig_id, "child-t1", "Work alone")
        .await
        .unwrap();
    engine.until(&orig_id, "child t1", idle_with(1)).await;
    let mut stored = engine.fixture.find(&orig_id).await.unwrap();
    stored.session.parent_session_id = Some("parent-1".to_owned());
    engine
        .fixture
        .save(&stored, None, fields(), SaveEvent::Changed)
        .await;
    let fixture = engine.stop().await;
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(Vec::new()).then(vec![submit(), reply("Fork answer."), completed()]),
        Clock::system(),
    )
    .await;

    let forked_id = fork(&engine, "fork-off-child", &orig_id)
        .await
        .unwrap()
        .session_id;
    let forked = engine.fixture.find(&forked_id).await.unwrap();
    assert_eq!(forked.agent_mode, Some(AgentModeSetting::Off));
    assert!(forked.session.parent_session_id.is_none());
    assert_eq!(
        minicode_sessions::agents::AgentMode::grant(forked.agent_mode),
        Some(minicode_sessions::agents::AgentMode::Own)
    );
    engine.stop().await;
}

#[tokio::test]
async fn fork_refuses_session_with_pending_native_agent_interaction() {
    let engine = Engine::start(
        ScriptedHarness::new(Vec::new()).then(vec![submit(), reply("Done."), completed()]),
    )
    .await;
    let id = engine.create("create-native-wait").await;
    engine.send(&id, "t1", "Spawn worker").await.unwrap();
    engine.until(&id, "settled", idle_with(1)).await;
    let mut stored = engine.fixture.find(&id).await.unwrap();
    stored.session.native_agents.push(NativeAgent {
        id: "na-1".into(),
        parent_agent_id: None,
        source_call_ids: Vec::new(),
        name: "Worker".into(),
        agent_type: None,
        model: None,
        effort: None,
        profile: NativeControlProfile::StopOnly,
        availability: NativeAvailability::Addressable,
        execution: None,
        interactions: vec![NativeInteraction {
            request_id: RequestId("na-req-1".into()),
            kind: NativeInteractionKind::Approval,
            title: "Run command".into(),
            command: None,
            questions: Vec::new(),
            execution_id: "exec-1".into(),
        }],
        last_operation: None,
    });
    engine
        .fixture
        .save(&stored, None, fields(), SaveEvent::Changed)
        .await;
    let fixture = engine.stop().await;
    let engine = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), Clock::system()).await;

    let err = fork(&engine, "fork-native-wait", &id).await.unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_deref()),
        (ErrorCode::Busy, Some("session_needs_input"))
    );
    engine.stop().await;
}

#[tokio::test]
async fn fork_refuses_edit_last_turn_until_fork_completes_its_own_turn() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), reply("Original answer."), completed()])
        .then(vec![
            submit(),
            reply("Fork answer."),
            completed(),
            ScriptStep::Control(Ok(ControlOutcome::Rewound { resume: None })),
            submit(),
            reply("Edited fork answer."),
            completed(),
        ]);
    let engine = Engine::start(harness).await;
    let orig = engine.create("create-edit").await;
    engine.send(&orig, "t1", "Original prompt").await.unwrap();
    engine.until(&orig, "orig t1", idle_with(1)).await;

    let forked = fork(&engine, "fork-edit", &orig).await.unwrap().session_id;
    let err = engine
        .command(
            SessionsEditLastTurn::NAME,
            "edit-before-turn",
            json!({ "sessionId": forked, "text": "Rewrite original" }),
        )
        .await
        .unwrap_err();
    assert_eq!(
        (err.code, err.reason.as_deref()),
        (ErrorCode::Unsupported, Some("nothing_to_edit"))
    );
    assert_eq!(opens(&engine.harness.calls()).len(), 1);

    engine
        .send(&forked, "fork-t1", "Fork own prompt")
        .await
        .unwrap();
    engine.until(&forked, "fork t1", idle_with(2)).await;

    engine
        .command(
            SessionsEditLastTurn::NAME,
            "edit-after-turn",
            json!({ "sessionId": forked, "text": "Edited fork prompt" }),
        )
        .await
        .unwrap();
    let edited = engine
        .until(&forked, "edited settled", |value| {
            value.status == SessionStatus::Idle
                && !value.session.busy
                && value.session.blocks.iter().any(|block| {
                    matches!(&**block, Block::Assistant(a) if a.text.contains("Edited fork answer."))
                })
        })
        .await;
    assert!(edited.session.handoff.is_none());
    engine.stop().await;
}

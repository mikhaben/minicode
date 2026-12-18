use minicode_connection::link::ConnectInfo;
use serde_json::Value;

use super::*;
use crate::support::serve;

type Served = (crate::support::MockServer, tokio::runtime::Runtime);

fn held_flow<'a>(cx: &'a mut TestAppContext) -> Option<(Flow<'a>, Served)> {
    cx.update(minicode_ui::field::bind_keys);
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.workspace.update(flow.cx, |workspace, _| {
        workspace
            .settings
            .set(device::UNDO_SEND, "1")
            .expect("Undo send is on");
    });
    flow.open("session-6");
    Some((flow, (server, runtime)))
}

fn calls(flow: &Flow, method: &str) -> Vec<Value> {
    flow.sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter_map(|frame| serde_json::from_str::<Value>(frame).ok())
        .filter(|frame| frame["method"] == method)
        .collect()
}

fn press(flow: &mut Flow, selector: &'static str) {
    let started = Instant::now();
    let bounds = loop {
        flow.cx.update(|window, _| window.refresh());
        flow.cx.run_until_parked();
        if let Some(bounds) = flow.cx.debug_bounds(selector) {
            break bounds;
        }
        assert!(started.elapsed() < WAIT, "{selector} is not drawn");
        std::thread::sleep(POLL);
    };
    flow.cx
        .simulate_click(bounds.center(), gpui::Modifiers::none());
    flow.cx.run_until_parked();
}

fn draft_text(workspace: &Workspace, cx: &App) -> Option<String> {
    let draft = workspace.new_session_draft()?;
    draft
        .read(cx)
        .composer()
        .read(cx)
        .draft(cx)
        .map(|draft| draft.text)
}

#[gpui::test]
fn a_quick_draft_refusal_retries_the_created_session_and_keeps_its_workspace(
    cx: &mut TestAppContext,
) {
    retry_quick_draft(true, cx);
}

#[gpui::test]
fn a_quick_draft_refusal_can_send_into_the_worktree_without_a_second_create(
    cx: &mut TestAppContext,
) {
    retry_quick_draft(false, cx);
}

fn retry_quick_draft(save: bool, cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::sessions::{SessionsCreate, WorkspaceMode};
    let Some((mut flow, (server, runtime))) = held_flow(cx) else {
        return;
    };
    let control = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    let receipt = control.call::<SessionsCreate>(
        serde_json::from_value(serde_json::json!({
            "projectId": "project-atlas", "harness": "claude", "model": "claude:sonnet-5",
            "modelSettings": {}, "runtimeMode": "supervised"
        }))
        .expect("create params"),
    );
    let refused = crate::quick_composer::launch::RefusedLaunch {
        text: "/draft Keep the created draft".into(),
        files: Vec::new(),
        error: Some("the disk is full".into()),
        project: crate::quick_composer::QuickProject {
            env: None,
            id: "project-atlas".into(),
            cwd: "/Users/demo/code/atlas-api".into(),
            label: "atlas-api".into(),
            mark: crate::project_picker::plain_mark("/Users/demo/code/atlas-api"),
        },
        workspace: crate::quick_composer::workspace::QuickWorkspace {
            mode: WorkspaceMode::Worktree,
            base: Some("main".into()),
            tree: None,
        },
        picks: vec![crate::new_session::Start {
            choice: minicode_app_client::rules::new_chat::NewChatChoice {
                harness: minicode_connection::minicode_protocol::HarnessId::new("claude"),
                model: "claude:sonnet-5".into(),
                model_settings: Default::default(),
            },
            access: minicode_connection::minicode_protocol::sessions::RuntimeMode::Supervised,
        }],
        created: Some(crate::quick_composer::launch::CreatedDraft {
            preparation: Default::default(),
            session_id: receipt.session_id.clone(),
        }),
    };
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.restore_refused_launch(refused, window, cx)
    });
    let draft = flow.until("the refused Draft is ready to retry", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    assert!(composer.read_with(flow.cx, |composer, cx| {
        composer.draft_workspace(cx).is_some_and(|choice| {
            choice.mode == WorkspaceMode::Worktree && choice.base.as_deref() == Some("main")
        })
    }));
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send(
            if save {
                "/draft Keep the created draft"
            } else {
                "Keep the created draft"
            },
            false,
            cx,
        )
    });
    let method = if save {
        "sessions.draft"
    } else {
        "sessions.send"
    };
    flow.until_sent_as(method, "Keep the created draft");
    flow.until("the retry opens the existing session", |workspace, _| {
        (workspace.new_session_draft().is_none()).then_some(())
    });
    assert!(
        calls(&flow, "sessions.create").is_empty(),
        "retry must not create another session"
    );
    assert_eq!(
        calls(&flow, method)[0]["params"]["sessionId"],
        receipt.session_id
    );
    assert_eq!(calls(&flow, "worktrees.create").len(), usize::from(!save));
}

#[gpui::test]
fn undo_of_a_new_chats_first_message_starts_its_tab_over_and_the_next_send_creates_afresh(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _served)) = held_flow(cx) else {
        return;
    };
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.until("the new chat is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    let tabs = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.decks.tabs().len());
    draft.update(flow.cx, |draft, cx| {
        draft.restore_model_choice(
            crate::new_session::Start {
                choice: minicode_app_client::rules::new_chat::NewChatChoice {
                    harness: minicode_connection::minicode_protocol::HarnessId::new("codex"),
                    model: "codex:gpt-5.4".into(),
                    model_settings: Default::default(),
                },
                access: minicode_connection::minicode_protocol::sessions::RuntimeMode::FullAccess,
            },
            cx,
        );
    });
    flow.until("the selected model is available", |_, cx| {
        (draft.read(cx).start()?.choice.model == "codex:gpt-5.4").then_some(())
    });
    let input = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    let content = b"first-message attachment";
    input.update(flow.cx, |input, cx| {
        input.add(
            vec![minicode_ui::draft_files::DraftFile::new(
                minicode_ui::draft_files::Bytes::Held(Arc::new(content.to_vec())),
                "first.txt",
                Some("text/plain"),
                content.len() as u64,
            )],
            cx,
        )
    });
    input.update(flow.cx, |input, cx| {
        input.type_and_send("  First message\n ", false, cx)
    });
    flow.until_sent_as("sessions.create", "First message");
    let created = calls(&flow, "sessions.create");
    assert_eq!(
        created[0]["params"]["initialMessage"]["undoMs"], 2500,
        "the first message waits out the machine's Undo window"
    );
    flow.until("the created session opens", |workspace, _| {
        (workspace.new_session_draft().is_none() && workspace.open.is_some()).then_some(())
    });
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert!(
            workspace.title_tab_strip_visible(cx),
            "a held first user turn is not an untouched blank tab"
        );
    });
    press(&mut flow, "composer-undo");
    flow.until(
        "Undo returns the tab to a new chat holding the text",
        |workspace, cx| {
            (draft_text(workspace, cx).as_deref() == Some("  First message\n ")).then_some(())
        },
    );
    assert_eq!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.decks.tabs().len()),
        tabs,
        "the same tab starts over instead of a second one opening"
    );
    let fresh = flow.until("the fresh chat is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    let input = fresh.read_with(flow.cx, |draft, _| draft.composer().clone());
    input.read_with(flow.cx, |input, cx| {
        let restored = input.draft(cx).expect("restored first message");
        assert_eq!(
            restored.files.len(),
            1,
            "first-message Undo keeps the attachment"
        );
        let attachment = restored.files[0]
            .backend_attachment()
            .expect("uploaded attachment");
        let original = &created[0]["params"]["initialMessage"]["attachments"][0];
        assert_eq!(attachment.blob_id.as_deref(), original["blobId"].as_str());
        assert_eq!(attachment.name, "first.txt");
        assert_eq!(attachment.mime_type, "text/plain");
        assert_eq!(attachment.size, content.len() as u64);
        let uploads = calls(&flow, "blobs.upload");
        assert_eq!(uploads.len(), 1);
        assert_eq!(
            uploads[0]["params"]["id"],
            attachment.blob_id.as_deref().expect("uploaded blob ID")
        );
        assert_eq!(
            uploads[0]["params"]["data"],
            minicode_app_client::rules::blobs::encode_base64(content)
        );
    });
    input.update(flow.cx, |input, cx| {
        input.type_and_send("Fresh second attempt", false, cx)
    });
    flow.until_sent_as("sessions.create", "Fresh second attempt");
    let created = calls(&flow, "sessions.create");
    assert_eq!(created.len(), 2);
    for call in &created {
        assert_eq!(call["params"]["model"], "codex:gpt-5.4");
        assert_eq!(call["params"]["runtimeMode"], "full-access");
    }
    assert_ne!(
        created[0]["commandId"], created[1]["commandId"],
        "the second chat is a new command, not a replay of the first"
    );
    assert!(
        calls(&flow, "sessions.send").is_empty(),
        "nothing is sent into the session the machine deleted"
    );
}

#[gpui::test]
fn undo_of_a_new_chats_first_message_brings_back_its_objectives_and_operator(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _served)) = held_flow(cx) else {
        return;
    };
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.until("the new chat is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    let input = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    input.update(flow.cx, |input, cx| {
        input.type_and_send("/objective Keep the tests green", false, cx);
        input.restore_draft_start(
            crate::drafts::DraftStart {
                objectives: input.new_chat_objectives().unwrap_or_default(),
                operator: true,
            },
            cx,
        );
    });
    let kept = input.read_with(flow.cx, |input, _| input.draft_start());
    assert_eq!(
        kept,
        crate::drafts::DraftStart {
            objectives: vec!["Keep the tests green".to_owned()],
            operator: true,
        }
    );
    input.update(flow.cx, |input, cx| {
        input.type_and_send("First message", false, cx)
    });
    flow.until_sent_as("sessions.create", "First message");
    let created = calls(&flow, "sessions.create");
    assert_eq!(created[0]["params"]["agentMode"], "operator");
    flow.until("the created session opens", |workspace, _| {
        (workspace.new_session_draft().is_none() && workspace.open.is_some()).then_some(())
    });
    press(&mut flow, "composer-undo");
    let fresh = flow.until("Undo returns the tab to a new chat", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        (draft.read(cx).start().is_some()
            && draft_text(workspace, cx).as_deref() == Some("First message"))
        .then(|| draft.clone())
    });
    let input = fresh.read_with(flow.cx, |draft, _| draft.composer().clone());
    let restored = input.read_with(flow.cx, |input, _| input.draft_start());
    assert_eq!(restored, kept, "Undo keeps what the chat would start with");
    input.update(flow.cx, |input, cx| {
        input.type_and_send("Second attempt", false, cx)
    });
    flow.until_sent_as("sessions.create", "Second attempt");
    let created = calls(&flow, "sessions.create");
    assert_eq!(created[1]["params"]["agentMode"], "operator");
    assert_eq!(
        created[1]["params"]["objectives"],
        serde_json::json!(["Keep the tests green"])
    );
}

#[gpui::test]
fn a_refused_quick_launch_reopens_in_a_new_chat_of_its_own_project_with_its_choices(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{RuntimeMode, WorkspaceMode};
    let Some((mut flow, _served)) = held_flow(cx) else {
        return;
    };
    let composer = flow
        .view()
        .read_with(flow.cx, |view, _| view.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.set_text("Already typed", cx)
    });
    let file = minicode_ui::draft_files::DraftFile::new(
        minicode_ui::draft_files::Bytes::Held(Arc::new(b"notes".to_vec())),
        "notes.txt",
        Some("text/plain"),
        5,
    );
    let start = crate::new_session::Start {
        choice: minicode_app_client::rules::new_chat::NewChatChoice {
            harness: minicode_connection::minicode_protocol::HarnessId::new("codex"),
            model: "codex:gpt-5.4".into(),
            model_settings: Default::default(),
        },
        access: RuntimeMode::FullAccess,
    };
    let refused = crate::quick_composer::launch::RefusedLaunch {
        text: "Refused quick launch".to_owned(),
        files: vec![file],
        error: Some("The harness is not installed.".to_owned()),
        created: None,
        project: crate::quick_composer::QuickProject {
            env: None,
            id: "project-atlas".into(),
            cwd: "/Users/demo/code/atlas-api".into(),
            label: "atlas-api".into(),
            mark: crate::project_picker::plain_mark("/Users/demo/code/atlas-api"),
        },
        picks: vec![start.clone()],
        workspace: crate::quick_composer::workspace::QuickWorkspace {
            mode: WorkspaceMode::Worktree,
            base: Some("main".into()),
            tree: None,
        },
    };
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.restore_refused_launch(refused, window, cx)
    });
    let draft = flow.until(
        "the refused launch opens its own new chat",
        |workspace, cx| {
            let draft = workspace.new_session_draft()?;
            draft.read(cx).start().map(|_| draft.clone())
        },
    );
    composer.read_with(flow.cx, |composer, cx| {
        assert_eq!(
            composer.draft(cx).map(|draft| draft.text),
            Some("Already typed".into()),
            "the open chat keeps only what it held"
        );
        assert!(composer.files().is_empty());
        assert_eq!(composer.file_notice(), None);
    });
    draft.read_with(flow.cx, |draft, cx| {
        assert_eq!(draft.cwd(), "/Users/demo/code/atlas-api");
        assert_eq!(
            draft.start(),
            Some(&start),
            "its model and access come back"
        );
        let composer = draft.composer().read(cx);
        let restored = composer.draft(cx).expect("the restored prompt");
        assert_eq!(restored.text, "Refused quick launch");
        assert_eq!(restored.files.len(), 1, "its attachment comes back with it");
        assert_eq!(
            composer.file_notice(),
            Some("The harness is not installed.")
        );
        assert!(composer.draft_workspace(cx).is_some_and(|choice| {
            choice.mode == WorkspaceMode::Worktree && choice.base.as_deref() == Some("main")
        }));
    });
}

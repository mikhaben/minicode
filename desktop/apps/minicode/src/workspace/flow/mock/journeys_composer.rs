use std::time::Duration;

use minicode_ui::draft_files::DraftFile;
use minicode_ui::field::{Direction, Selection};

use super::journeys::{SAVED, click, demo_flow};
use super::journeys_deck::{new_session_from_menu, requests};
use super::*;
use crate::composer::Composer;
use crate::support::mock_fault::FaultControl;

#[gpui::test]
fn closing_an_attachment_only_composer_during_upload_keeps_its_single_send(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, server, runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    flow.until_action("the composer can send", ComposerPrimaryAction::Send);
    let control = FaultControl::open(runtime.handle(), &server);
    control.send(serde_json::json!({"action":"hold", "method":"blobs.upload"}));
    let composer = composer_of_open(&mut flow);
    composer.update(flow.cx, |composer, cx| {
        composer.add(
            vec![DraftFile::new(
                minicode_ui::draft_files::Bytes::Held(Arc::new(b"notes".to_vec())),
                "upload.txt",
                Some("text/plain"),
                5,
            )],
            cx,
        );
        composer.type_and_send("", false, cx);
    });
    let sent = flow.sent.clone();
    flow.until("the upload is held", |_, _| {
        (!requests(&sent, "blobs.upload").is_empty()).then_some(())
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let tabs = workspace
            .decks
            .tabs()
            .iter()
            .filter(|tab| tab.content_id == SAVED)
            .map(|tab| tab.id.clone())
            .collect();
        workspace.close_tabs(tabs, window, cx);
    });
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.views.contains_key(SAVED)),
        "an in-flight upload retains its composer after the tab closes"
    );
    control.send(serde_json::json!({"action":"release", "method":"blobs.upload"}));
    flow.open(SAVED);
    flow.until("the attachment is sent once", |_, _| {
        requests(&sent, "sessions.send")
            .iter()
            .any(|frame| frame["params"]["attachments"][0]["name"] == "upload.txt")
            .then_some(())
    });
    assert_eq!(requests(&sent, "sessions.send").len(), 1);
    assert_eq!(requests(&sent, "blobs.upload").len(), 1);
}

fn composer_of_open(flow: &mut Flow) -> Entity<Composer> {
    flow.view()
        .read_with(flow.cx, |view, _| view.composer().clone())
}

fn draft_composer(flow: &mut Flow) -> (String, Entity<Composer>) {
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        let draft = workspace
            .new_session_draft()
            .expect("New session opens a draft");
        let shell = workspace
            .decks
            .active_session()
            .expect("the draft's tab")
            .to_owned();
        (shell, draft.read(cx).composer().clone())
    })
}

fn text_of(composer: &Entity<Composer>, flow: &mut Flow) -> String {
    composer.read_with(flow.cx, |composer, cx| {
        composer
            .draft(cx)
            .map(|draft| draft.text)
            .unwrap_or_default()
    })
}

fn shows_file(flow: &mut Flow, name: &str) -> bool {
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    flow.cx
        .debug_bounds(format!("composer-file-{name}").leak())
        .is_some()
}

fn writes(flow: &Flow) -> usize {
    [
        "sessions.create",
        "sessions.send",
        "sessions.steer",
        "sessions.queue",
    ]
    .iter()
    .map(|method| requests(&flow.sent, method).len())
    .sum()
}

fn new_session_draft_stays_apart(cx: &mut TestAppContext, existing: &str) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    let chat = composer_of_open(&mut flow);
    if !existing.is_empty() {
        chat.update(flow.cx, |composer, cx| composer.set_text(existing, cx));
    }
    let before = writes(&flow);
    new_session_from_menu(&mut flow);
    let (shell, draft) = draft_composer(&mut flow);
    assert_eq!(text_of(&draft, &mut flow), "");
    let raw = "  new-session draft\n ";
    draft.update(flow.cx, |composer, cx| composer.set_text(raw, cx));
    let files = tempfile::tempdir().expect("a file folder");
    let path = files.path().join("kept-new.txt");
    std::fs::write(&path, "k").expect("the attachment");
    minicode_launch::testing::render_frame(flow.cx);
    let bounds = flow.cx.debug_bounds("new-session").expect("the new chat");
    let position = gpui::point(bounds.left() + gpui::px(30.), bounds.top() + gpui::px(50.));
    flow.cx.simulate_event(gpui::FileDropEvent::Entered {
        position,
        paths: gpui::ExternalPaths(vec![path].into()),
    });
    minicode_launch::testing::render_frame(flow.cx);
    assert_eq!(flow.cx.debug_bounds("drop-light"), Some(bounds));
    flow.cx
        .simulate_event(gpui::FileDropEvent::Submit { position });
    flow.cx.executor().advance_clock(Duration::from_millis(340));
    minicode_launch::testing::render_frame(flow.cx);
    flow.cx
        .update(|window, cx| window.focus(&gpui::Focusable::focus_handle(draft.read(cx), cx), cx));
    for _ in 0..raw.len() - 7 {
        flow.cx.simulate_keystrokes("left");
    }
    for _ in 0..5 {
        flow.cx.simulate_keystrokes("shift-left");
    }
    let kept = Selection {
        range: 2..7,
        direction: Direction::Backward,
    };
    let selection = |composer: &Entity<Composer>, flow: &mut Flow| {
        composer.read_with(flow.cx, |composer, cx| {
            composer.draft(cx).map(|draft| draft.selection)
        })
    };
    assert_eq!(selection(&draft, &mut flow), Some(kept.clone()));
    assert!(shows_file(&mut flow, "kept-new.txt"));

    flow.open(SAVED);
    let chat = composer_of_open(&mut flow);
    assert_eq!(text_of(&chat, &mut flow), existing);
    assert!(!shows_file(&mut flow, "kept-new.txt"));

    new_session_from_menu(&mut flow);
    let (again, empty) = draft_composer(&mut flow);
    assert_ne!(again, shell, "New session opens an independent draft");
    assert_eq!(text_of(&empty, &mut flow), "");
    assert!(!shows_file(&mut flow, "kept-new.txt"));
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let tab = workspace
            .decks
            .session_tab(&shell)
            .expect("kept draft")
            .id
            .clone();
        workspace.select_tab(&tab, window, cx);
    });
    let (_, draft) = draft_composer(&mut flow);
    assert_eq!(text_of(&draft, &mut flow), raw);
    assert!(shows_file(&mut flow, "kept-new.txt"));
    assert_eq!(selection(&draft, &mut flow), Some(kept));

    flow.open(SAVED);
    let chat = composer_of_open(&mut flow);
    assert_eq!(text_of(&chat, &mut flow), existing);
    assert_eq!(writes(&flow), before, "nothing was created or sent");
}

#[gpui::test]
fn keeps_a_new_session_draft_apart_from_an_empty_chat_draft(cx: &mut TestAppContext) {
    new_session_draft_stays_apart(cx, "");
}

#[gpui::test]
fn keeps_a_new_session_draft_apart_from_an_existing_chat_draft(cx: &mut TestAppContext) {
    new_session_draft_stays_apart(cx, "  existing draft\n ");
}

#[gpui::test]
fn keeps_an_effort_picked_on_a_bound_session_and_remembers_it_for_new_chats(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::SessionsConfigure;
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    let configure = serde_json::from_value(serde_json::json!({
        "sessionId": SAVED,
        "harness": "claude",
        "model": "claude:opus-5-5",
        "modelSettings": { "effort": "high" },
        "runtimeMode": "supervised",
    }))
    .expect("configure params");
    flow.call::<SessionsConfigure>(configure);
    flow.until("the session runs Opus at high effort", |workspace, cx| {
        let session = &live_value(workspace, cx)?.session;
        (session.model == "claude:opus-5-5"
            && session.model_settings.get("effort").map(String::as_str) == Some("high"))
        .then_some(())
    });
    flow.until("the picker knows the session's model", |workspace, cx| {
        let composer = open_view(workspace).read(cx).composer().read(cx);
        let picker = composer.model_picker()?.read(cx);
        (!picker.current(cx).settings.is_empty()).then_some(())
    });
    click(&mut flow, "composer-model");
    let rail = flow
        .cx
        .debug_bounds("composer-effort-rail")
        .expect("the card's effort rail");
    flow.cx.simulate_click(
        gpui::point(rail.left() + gpui::px(16.), rail.center().y),
        gpui::Modifiers::none(),
    );
    flow.cx.run_until_parked();
    let sent = flow.sent.clone();
    flow.until("the session is configured at low effort", |_, _| {
        requests(&sent, "sessions.configure")
            .iter()
            .any(|frame| {
                frame["params"]["sessionId"] == SAVED
                    && frame["params"]["modelSettings"]["effort"] == "low"
            })
            .then_some(())
    });
    flow.until("new chats remember the low effort", |_, _| {
        requests(&sent, "settings.set")
            .iter()
            .any(|frame| {
                frame["params"]["key"] == "models.lastUsed"
                    && frame["params"]["value"]["settingsByHarness"]["claude"]["effort"] == "low"
            })
            .then_some(())
    });
    flow.until("the session takes the low effort", |workspace, cx| {
        let session = &live_value(workspace, cx)?.session;
        (session.model_settings.get("effort").map(String::as_str) == Some("low")).then_some(())
    });
}

#[gpui::test]
fn resends_an_edited_last_turn_through_edit_last_turn(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    let configure = serde_json::from_value(serde_json::json!({
        "sessionId": SAVED,
        "harness": "pi",
        "model": "pi:default",
        "runtimeMode": "supervised",
    }))
    .expect("configure params");
    flow.call::<minicode_connection::minicode_protocol::sessions::SessionsConfigure>(configure);
    flow.until("the session runs Pi", |workspace, cx| {
        (live_value(workspace, cx)?.session.harness.as_str() == "pi").then_some(())
    });
    flow.until_action("an idle session offers Send", ComposerPrimaryAction::Send);
    let files = tempfile::tempdir().expect("synthetic attachment folder");
    let path = files.path().join("recalled.txt");
    std::fs::write(&path, "Recalled attachment").expect("synthetic attachment");
    composer_of_open(&mut flow).update(flow.cx, |composer, cx| {
        composer.add(vec![DraftFile::from_path(&path).expect("attachment")], cx);
    });
    flow.send("Original editable turn");
    flow.until_action("the turn runs", ComposerPrimaryAction::Stop);
    flow.stop();
    let edit = flow.until("the stopped turn can be edited", |workspace, cx| {
        let value = live_value(workspace, cx)?;
        (value.status == SessionStatus::Idle).then_some(())?;
        let transcript = open_view(workspace).read(cx).transcript();
        let editable = transcript.editable()?;
        transcript.turns().iter().find_map(|turn| match turn {
            Turn::User(user)
                if user.block.id == editable && user.block.text == "Original editable turn" =>
            {
                Some(format!("{}-edit", user.id))
            }
            _ => None,
        })
    });
    click(&mut flow, &edit);
    let composer = composer_of_open(&mut flow);
    assert_eq!(text_of(&composer, &mut flow), "Original editable turn");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let tabs = workspace
            .decks
            .tabs()
            .iter()
            .filter(|tab| tab.content_id == SAVED)
            .map(|tab| tab.id.clone())
            .collect();
        workspace.close_tabs(tabs, window, cx);
    });
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.drop_views(vec![SAVED.to_owned()], cx)
    });
    flow.open(SAVED);
    flow.until_action("the reopened session is ready", ComposerPrimaryAction::Send);
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(
        flow.cx.debug_bounds("composer-cancel-edit").is_some(),
        "reopening preserves edit-last-turn intent"
    );
    flow.send("Edited characterization message");
    let sent = flow.sent.clone();
    flow.until("the edit goes through sessions.editLastTurn", |_, _| {
        requests(&sent, "sessions.editLastTurn")
            .iter()
            .any(|frame| {
                frame["params"]["sessionId"] == SAVED
                    && frame["params"]["text"] == "Edited characterization message"
                    && frame["params"]["attachments"]
                        .as_array()
                        .is_some_and(|attachments| {
                            attachments.iter().any(|attachment| {
                                attachment["path"] == path.to_string_lossy().as_ref()
                            })
                        })
            })
            .then_some(())
    });
    flow.until("the edited turn shows", |workspace, cx| {
        user_texts(live_value(workspace, cx)?)
            .iter()
            .any(|text| text == "Edited characterization message")
            .then_some(())
    });
}

#[gpui::test]
fn shows_a_sent_message_before_the_daemon_accepts_it_and_keeps_that_row_when_its_copy_lands(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, server, runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    flow.until_action("an idle session offers Send", ComposerPrimaryAction::Send);
    let text = "Shown before the round trip";
    let rows = |workspace: &Workspace, cx: &App| {
        open_view(workspace)
            .read(cx)
            .transcript()
            .turns()
            .iter()
            .filter(|turn| matches!(turn, Turn::User(user) if user.block.text == text))
            .count()
    };
    let faults = FaultControl::open(runtime.handle(), &server);
    faults.send(serde_json::json!({ "action": "hold", "method": "sessions.send" }));
    let composer = composer_of_open(&mut flow);
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send(text, false, cx)
    });
    let sent = flow.sent.clone();
    flow.until("the send leaves for the daemon", |_, _| {
        (!requests(&sent, "sessions.send").is_empty()).then_some(())
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    flow.cx.run_until_parked();
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert_eq!(
            rows(workspace, cx),
            1,
            "the row shows before the daemon answers"
        );
        assert!(
            !user_texts(live_value(workspace, cx).expect("the open session"))
                .iter()
                .any(|line| line == text),
            "the daemon has not taken the message yet"
        );
    });
    assert_eq!(text_of(&composer, &mut flow), "");
    faults.send(serde_json::json!({ "action": "release", "method": "sessions.send" }));
    flow.until_action("the accepted turn offers Stop", ComposerPrimaryAction::Stop);
    flow.stop();
    flow.until("the daemon's copy settles", |workspace, cx| {
        assert!(rows(workspace, cx) <= 1, "the message never shows twice");
        let value = live_value(workspace, cx)?;
        (value.status == SessionStatus::Idle
            && user_texts(value)
                .iter()
                .filter(|line| *line == text)
                .count()
                == 1)
            .then_some(())
    });
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert_eq!(rows(workspace, cx), 1);
    });
}

#[gpui::test]
fn up_in_an_empty_composer_recalls_the_last_turn_for_editing(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    let configure = serde_json::from_value(serde_json::json!({
        "sessionId": SAVED,
        "harness": "pi",
        "model": "pi:default",
        "runtimeMode": "supervised",
    }))
    .expect("configure params");
    flow.call::<minicode_connection::minicode_protocol::sessions::SessionsConfigure>(configure);
    flow.until("the session runs Pi", |workspace, cx| {
        (live_value(workspace, cx)?.session.harness.as_str() == "pi").then_some(())
    });
    flow.until_action("an idle session offers Send", ComposerPrimaryAction::Send);
    flow.send("Recall me with up");
    flow.until_action("the turn runs", ComposerPrimaryAction::Stop);
    flow.stop();
    flow.until("the stopped turn can be edited", |workspace, cx| {
        let value = live_value(workspace, cx)?;
        (value.status == SessionStatus::Idle).then_some(())?;
        open_view(workspace)
            .read(cx)
            .transcript()
            .editable()
            .map(|_| ())
    });
    let composer = composer_of_open(&mut flow);
    flow.cx.update(|window, cx| {
        window.focus(&gpui::Focusable::focus_handle(composer.read(cx), cx), cx);
    });
    flow.cx.simulate_keystrokes("up");
    flow.cx.run_until_parked();
    assert_eq!(text_of(&composer, &mut flow), "Recall me with up");
    assert!(composer.read_with(flow.cx, |composer, _| composer.is_editing()));
}

#[gpui::test]
fn native_file_drop_stays_in_the_conversation_beside_a_split_terminal(cx: &mut TestAppContext) {
    use minicode_app_client::rules::workspace_tabs::DockSide;

    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_terminal(None, window, cx);
        workspace.terminals().update(cx, |terminals, cx| {
            terminals.set_side(DockSide::Right, window, cx)
        });
    });
    flow.until("the right terminal dock shows", |workspace, cx| {
        (workspace.terminals().read(cx).shown()?.0 == DockSide::Right).then_some(())
    });
    minicode_launch::testing::render_frame(flow.cx);
    let composer = composer_of_open(&mut flow);
    let feed = flow
        .cx
        .debug_bounds("session-feed")
        .expect("the conversation feed");
    let terminal = flow
        .cx
        .debug_bounds("terminal-dock")
        .expect("the right terminal");
    let rail = flow
        .cx
        .debug_bounds("rail-session-list")
        .expect("the session sidebar");
    assert!(rail.right() <= feed.left() && feed.right() <= terminal.left());
    let over = gpui::point(feed.right() - gpui::px(2.), feed.top() + gpui::px(2.));
    let dir = tempfile::tempdir().expect("a temporary folder");
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "synthetic").expect("a synthetic file");

    let enter_feed = |cx: &mut gpui::VisualTestContext| {
        cx.simulate_event(gpui::FileDropEvent::Entered {
            position: over,
            paths: gpui::ExternalPaths(vec![file.clone()].into()),
        });
        minicode_launch::testing::render_frame(cx);
        let overlay = cx.debug_bounds("drop-light").expect("conversation overlay");
        assert_eq!(overlay.origin, feed.origin);
        assert_eq!(overlay.size.width, feed.size.width);
        assert!(overlay.bottom() > feed.bottom());
    };
    for outside in [rail.center(), terminal.center()] {
        enter_feed(flow.cx);
        flow.cx
            .simulate_event(gpui::FileDropEvent::Pending { position: outside });
        flow.cx.executor().advance_clock(Duration::from_millis(500));
        minicode_launch::testing::render_frame(flow.cx);
        assert!(flow.cx.debug_bounds("drop-light").is_none());
        flow.cx
            .simulate_event(gpui::FileDropEvent::Submit { position: outside });
        minicode_launch::testing::render_frame(flow.cx);
        assert!(composer.read_with(flow.cx, |composer, _| composer.files().is_empty()));
    }

    enter_feed(flow.cx);
    flow.cx
        .simulate_event(gpui::FileDropEvent::Submit { position: over });
    flow.cx.run_until_parked();
    assert_eq!(
        composer.read_with(flow.cx, |composer, _| composer.files().len()),
        1
    );
}

#[gpui::test]
fn shift_tab_leaves_the_composer_field_for_add_files_and_tab_comes_back(cx: &mut TestAppContext) {
    use crate::composer::test_keys::focused;
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let workspace = flow.workspace.clone();
    flow.cx.update(move |window, cx| {
        let machine = workspace.read(cx).machine.clone();
        window.replace_root(cx, move |_, cx| {
            crate::offline::Shell::new(machine, workspace, cx)
        });
    });
    flow.open(SAVED);
    let composer = composer_of_open(&mut flow);
    flow.cx.simulate_a11y_activation();
    flow.cx.update(|window, cx| {
        window.focus(&gpui::Focusable::focus_handle(composer.read(cx), cx), cx);
    });
    let field = focused(flow.cx).expect("the composer field is focused");
    assert_eq!(field.role.to_string(), "MultilineTextInput");
    flow.cx.simulate_keystrokes("shift-tab");
    assert_eq!(
        focused(flow.cx).map(|control| control.name),
        Some(crate::composer_files::ADD_FILES.to_owned()),
        "+ sits left of the field inside the pill"
    );
    flow.cx.simulate_keystrokes("tab");
    assert_eq!(
        focused(flow.cx).map(|control| control.name),
        Some(field.name.clone())
    );
    flow.cx.simulate_keystrokes("tab");
    assert_ne!(
        focused(flow.cx).map(|control| control.name),
        Some(field.name),
        "Tab leaves the field"
    );
    assert_eq!(text_of(&composer, &mut flow), "", "Tab inserts nothing");
}

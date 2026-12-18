use super::*;
use serde_json::json;

pub(super) fn open_quick(journey: &mut Journey) -> Entity<crate::quick_composer::QuickComposer> {
    let workspace = journey.flow.workspace.clone();
    journey.flow.cx.update(|_, cx| {
        crate::workspace::quick_composer::install_quick_composer(&workspace, false, cx)
    });
    journey
        .flow
        .cx
        .update(|_, cx| crate::quick_composer::panel::show(cx));
    let quick = journey
        .flow
        .cx
        .update(|_, cx| crate::quick_composer::panel::composer(cx))
        .expect("quick composer");
    journey
        .flow
        .until("Quick Composer loads its model", |_, cx| {
            quick.read(cx).is_ready().then_some(())
        });
    quick
}

fn submit_quick_with_missing_image(
    journey: &mut Journey,
    text: &str,
    missing: std::path::PathBuf,
    good: Option<std::path::PathBuf>,
) -> Entity<crate::quick_composer::QuickComposer> {
    let existing_windows = journey.flow.cx.windows();
    let quick = open_quick(journey);
    let popup = journey
        .flow
        .cx
        .windows()
        .into_iter()
        .find(|window| {
            !existing_windows
                .iter()
                .any(|existing| existing.window_id() == window.window_id())
        })
        .expect("quick composer popup");
    let mut popup = gpui::VisualTestContext::from_window(popup, journey.flow.cx);
    let mut paths = vec![missing];
    paths.extend(good);
    popup.write_to_clipboard(gpui::ClipboardItem {
        entries: vec![gpui::ClipboardEntry::ExternalPaths(gpui::ExternalPaths(
            paths.into(),
        ))],
    });
    quick.update_in(&mut popup, |quick, window, cx| {
        quick
            .prompt()
            .update(cx, |field, cx| field.set_text(text, cx));
        window.focus(&quick.prompt().focus_handle(cx), cx);
        window.dispatch_action(Box::new(minicode_ui::field::Paste), cx);
    });
    quick.update(journey.flow.cx, |quick, cx| quick.submit(false, cx));
    journey.flow.until("Quick Composer finishes", |_, cx| {
        (!quick.read(cx).is_busy()).then_some(())
    });
    quick
}

fn missing_clipboard_image(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join(
        "group.com.apple.coreservices.useractivityd/shared-pasteboard/items/synthetic/missing.png",
    )
}

#[gpui::test]
fn quick_sending_omits_an_unreadable_pasteboard_image_and_keeps_the_rest(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let dir = tempfile::tempdir().expect("synthetic attachments");
    let good = dir.path().join("notes.txt");
    std::fs::write(&good, b"notes").expect("usable attachment");
    let text = "Quick launch with an unavailable image";
    let quick = submit_quick_with_missing_image(
        &mut journey,
        text,
        missing_clipboard_image(&dir),
        Some(good.clone()),
    );
    let sends = journey.calls("sessions.create");
    assert_eq!(
        sends.len(),
        1,
        "the usable content should create one session"
    );
    let message = &sends[0]["params"]["initialMessage"];
    assert_eq!(message["text"], text);
    let files = message["attachments"].as_array().expect("attachments");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"].as_str(), good.to_str());
    assert!(journey.shows("action-notice-send-images"));
    assert!(quick.read_with(journey.flow.cx, |quick, _| quick.error().is_none()));
}

#[gpui::test]
fn quick_sending_only_a_missing_image_restores_its_draft_without_a_create(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let dir = tempfile::tempdir().expect("synthetic attachments");
    submit_quick_with_missing_image(&mut journey, "", missing_clipboard_image(&dir), None);
    journey
        .flow
        .until("the unavailable image is restored", |workspace, cx| {
            let draft = workspace.new_session_draft()?.read(cx);
            let input = draft.composer().read(cx);
            (input.files().iter().any(|file| file.name == "missing.png")
                && draft.error().is_none()
                && input.file_notice().is_none())
            .then_some(())
        });
    assert!(journey.calls("sessions.create").is_empty());
    assert!(journey.shows("action-notice-send-images"));
}

fn open_new_draft(journey: &mut Journey) -> Entity<crate::new_session::NewSession> {
    journey
        .flow
        .workspace
        .update_in(journey.flow.cx, |workspace, window, cx| {
            workspace.new_session(None, window, cx)
        });
    journey
        .flow
        .until("the new chat is ready", |workspace, cx| {
            let draft = workspace.new_session_draft()?;
            draft.read(cx).start().map(|_| draft.clone())
        })
}

#[gpui::test]
fn a_refused_first_message_in_new_session_uses_a_toast_and_keeps_the_draft(
    cx: &mut TestAppContext,
) {
    let mut journey = Journey::new(cx);
    let draft = open_new_draft(&mut journey);
    let input = draft.read_with(journey.flow.cx, |draft, _| draft.composer().clone());
    journey.transport.next(
        "sessions.create",
        transport::Outcome::Refuse { uncertain: false },
        false,
    );
    let text = "Keep the refused first message";
    input.update(journey.flow.cx, |input, cx| {
        input.type_and_send(text, false, cx)
    });
    journey.flow.until_sent_as("sessions.create", text);
    journey.flow.until("the refused create settles", |_, cx| {
        (!draft.read(cx).is_busy()).then_some(())
    });
    assert_eq!(journey.calls("sessions.create").len(), 1);
    assert!(journey.shows("action-notice-send-first-message"));
    assert!(draft.read_with(journey.flow.cx, |draft, _| draft.error().is_none()));
    assert_eq!(
        input.read_with(journey.flow.cx, |input, cx| input
            .draft(cx)
            .expect("restored draft")
            .text),
        text
    );
}

#[gpui::test]
fn a_refused_first_send_after_failed_draft_save_keeps_the_created_session(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let draft = open_new_draft(&mut journey);
    let input = draft.read_with(journey.flow.cx, |draft, _| draft.composer().clone());
    journey.transport.next(
        "sessions.draft",
        transport::Outcome::Refuse { uncertain: false },
        false,
    );
    input.update(journey.flow.cx, |input, cx| {
        input.type_and_send("/draft Keep this text", false, cx)
    });
    journey
        .flow
        .until("the atomic draft save reports its refusal", |_, cx| {
            draft
                .read(cx)
                .error()
                .filter(|error| error.contains("Saving the draft failed"))
                .map(|_| ())
        });
    journey.transport.next(
        "sessions.send",
        transport::Outcome::Refuse { uncertain: false },
        false,
    );
    let text = "Send to the session already created";
    input.update(journey.flow.cx, |input, cx| {
        input.type_and_send(text, false, cx)
    });
    journey.flow.until_sent_as("sessions.send", text);
    journey.flow.until("the refused send settles", |_, cx| {
        (!draft.read(cx).is_busy()).then_some(())
    });
    assert!(journey.shows("action-notice-send-first-message"));
    assert!(draft.read_with(journey.flow.cx, |draft, _| draft.error().is_none()));
    assert_eq!(
        input.read_with(journey.flow.cx, |input, cx| input
            .draft(cx)
            .expect("restored draft")
            .text),
        text
    );
    assert_eq!(journey.calls("sessions.create").len(), 1);
    let drafts = journey.calls("sessions.draft");
    let sends = journey.calls("sessions.send");
    assert_eq!(sends.len(), 1);
    assert_eq!(
        sends[0]["params"]["sessionId"],
        drafts[0]["params"]["sessionId"]
    );
}

#[gpui::test]
fn an_uncertain_quick_launch_belongs_to_the_outbox_not_a_second_create(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let quick = open_quick(&mut journey);
    journey.transport.next(
        "sessions.create",
        transport::Outcome::DisconnectAfterReceipt,
        false,
    );
    quick.update(journey.flow.cx, |quick, cx| {
        quick
            .prompt()
            .update(cx, |field, cx| field.set_text("Uncertain quick launch", cx));
        quick.submit(false, cx);
    });
    journey.flow.until(
        "the lost receipt is retained in the real command outbox",
        |workspace, cx| {
            let machine = workspace.machine.as_ref()?;
            (!machine.machines.read(cx).uncertain(&machine.id).is_empty()).then_some(())
        },
    );
    journey
        .flow
        .until("Quick Composer finishes the uncertain request", |_, cx| {
            (!quick.read(cx).is_busy()).then_some(())
        });
    assert!(
        !journey
            .flow
            .cx
            .update(|_, cx| crate::quick_composer::panel::is_shown(cx)),
        "an uncertain launch hands delivery to the outbox instead of offering another Create"
    );
    journey.flow.cx.update(|window, _| window.activate_window());
    journey.flow.cx.run_until_parked();
    assert_eq!(journey.calls("sessions.create").len(), 1);
}

#[gpui::test]
fn a_refused_quick_launch_restores_its_prompt_and_allows_the_next_launch(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let quick = open_quick(&mut journey);
    let open_chat = journey.composer();
    journey.transport.next(
        "sessions.create",
        transport::Outcome::Refuse { uncertain: false },
        false,
    );
    quick.update(journey.flow.cx, |quick, cx| {
        quick
            .prompt()
            .update(cx, |field, cx| field.set_text("Refused quick launch", cx));
        quick.submit(true, cx);
    });
    journey
        .flow
        .until("the refused launch is reported", |_, cx| {
            quick.read(cx).error().map(str::to_owned)
        });
    assert_eq!(
        open_chat.read_with(journey.flow.cx, |input, cx| input.draft(cx)),
        None,
        "the open chat is not the launch's"
    );
    journey.flow.until(
        "the refused launch reopens in its own new chat",
        |workspace, cx| {
            let draft = workspace.new_session_draft()?;
            let text = draft.read(cx).composer().read(cx).draft(cx)?.text;
            (text == "Refused quick launch").then_some(())
        },
    );
    journey
        .flow
        .cx
        .update(|_, cx| crate::quick_composer::panel::show(cx));
    journey.flow.until(
        "the reopened Quick Composer loads its new draft",
        |_, cx| quick.read(cx).is_ready().then_some(()),
    );
    quick.update(journey.flow.cx, |quick, cx| {
        quick
            .prompt()
            .update(cx, |field, cx| field.set_text("Next hidden launch", cx));
        quick.submit(false, cx);
    });
    journey
        .flow
        .until("the second quick launch succeeds", |_, cx| {
            (!quick.read(cx).is_busy() && quick.read(cx).error().is_none()).then_some(())
        });
    assert_eq!(journey.calls("sessions.create").len(), 2);
}

#[gpui::test]
fn another_devices_held_message_shows_once_without_offering_undo(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::sessions::SessionsSend;
    let mut journey = Journey::new(cx);
    let receipt = journey.flow.call::<SessionsSend>(
        serde_json::from_value(json!({
            "sessionId":"session-6", "text":"Held on another device", "undoMs":2500
        }))
        .expect("other device send"),
    );
    journey.flow.until(
        "the other device's held message arrives",
        |workspace, cx| {
            live_value(workspace, cx)?
                .session
                .sending
                .iter()
                .any(|entry| entry.id == receipt.command_id)
                .then_some(())
        },
    );
    assert_eq!(
        journey.prompt_ids("Held on another device"),
        vec![format!("user:{}", receipt.command_id)]
    );
    journey.flow.cx.update(|window, _| window.refresh());
    journey.flow.cx.run_until_parked();
    assert!(journey.flow.cx.debug_bounds("composer-undo").is_none());
    assert_eq!(journey.text(), "");
    journey.elapse_undo();
    journey
        .flow
        .until("the other device's hold is delivered", |workspace, cx| {
            let host = live_value(workspace, cx)?;
            (host.session.sending.is_empty()
                && user_texts(host)
                    .iter()
                    .any(|entry| entry == "Held on another device"))
            .then_some(())
        });
    assert_eq!(journey.prompt_ids("Held on another device").len(), 1);
}

#[gpui::test]
fn a_new_chats_first_send_uses_undo_and_can_start_afresh_after_undo(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    journey
        .flow
        .workspace
        .update_in(journey.flow.cx, |workspace, window, cx| {
            workspace.new_session(None, window, cx)
        });
    let draft = journey
        .flow
        .workspace
        .read_with(journey.flow.cx, |workspace, _| {
            workspace.new_session_draft().cloned()
        })
        .expect("draft");
    journey.flow.until("the new chat is ready", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    let input = draft.read_with(journey.flow.cx, |draft, _| draft.composer().clone());
    input.update(journey.flow.cx, |input, cx| {
        input.type_and_send("  First message\n ", false, cx)
    });
    journey
        .flow
        .until_sent_as("sessions.create", "First message");
    let calls = journey.calls("sessions.create");
    assert_eq!(calls[0]["params"]["initialMessage"]["undoMs"], 2500);
    journey
        .flow
        .until("the created session opens", |workspace, _| {
            (workspace.new_session_draft().is_none() && workspace.open.is_some()).then_some(())
        });
    journey.held("First message");
    journey.click("composer-undo");
    journey
        .flow
        .until("Undo returns to the unbound draft tab", |workspace, cx| {
            let draft = workspace.new_session_draft()?;
            draft
                .read(cx)
                .composer()
                .read(cx)
                .draft(cx)
                .filter(|draft| draft.text == "  First message\n ")
                .map(|_| ())
        });
    let input = journey
        .flow
        .workspace
        .read_with(journey.flow.cx, |workspace, cx| {
            workspace
                .new_session_draft()
                .expect("draft")
                .read(cx)
                .composer()
                .clone()
        });
    input.update(journey.flow.cx, |input, cx| {
        input.type_and_send("Fresh second attempt", false, cx)
    });
    journey
        .flow
        .until_sent_as("sessions.create", "Fresh second attempt");
    assert_eq!(journey.calls("sessions.create").len(), 2);
    assert!(journey.calls("sessions.send").is_empty());
}

#[gpui::test]
fn quick_composer_uses_the_machine_undo_window_and_reveals_an_undoable_pane(
    cx: &mut TestAppContext,
) {
    let mut journey = Journey::new(cx);
    let workspace = journey.flow.workspace.clone();
    journey.flow.cx.update(|_, cx| {
        crate::workspace::quick_composer::install_quick_composer(&workspace, false, cx)
    });
    journey
        .flow
        .cx
        .update(|_, cx| crate::quick_composer::panel::show(cx));
    let quick = journey
        .flow
        .cx
        .update(|_, cx| crate::quick_composer::panel::composer(cx))
        .expect("quick composer");
    journey
        .flow
        .until("Quick Composer's model is ready", |_, cx| {
            quick.read(cx).is_ready().then_some(())
        });
    quick.update(journey.flow.cx, |quick, cx| {
        quick
            .prompt()
            .update(cx, |field, cx| field.set_text("Held quick launch", cx));
        quick.submit(true, cx);
    });
    journey
        .flow
        .until_sent_as("sessions.create", "Held quick launch");
    assert_eq!(
        journey.calls("sessions.create")[0]["params"]["initialMessage"]["undoMs"],
        2500
    );
    journey
        .flow
        .until("the new quick conversation is active", |workspace, cx| {
            let host = live_value(workspace, cx)?;
            (host.session.id != "session-6" && !host.session.sending.is_empty()).then_some(())
        });
    journey.click("composer-undo");
}

fn quick_window(journey: &mut Journey) -> gpui::WindowHandle<crate::quick_composer::QuickComposer> {
    journey
        .flow
        .cx
        .update(|_, cx| {
            cx.windows()
                .into_iter()
                .find_map(|window| window.downcast::<crate::quick_composer::QuickComposer>())
        })
        .expect("the Quick Composer window")
}

#[gpui::test]
fn a_quick_permissions_pick_is_saved_as_its_machines_last_used_access(cx: &mut TestAppContext) {
    use minicode_app_client::rules::labels::RUNTIME_MODES;
    use minicode_connection::minicode_protocol::sessions::RuntimeMode;
    let mut journey = Journey::new(cx);
    let quick = open_quick(&mut journey);
    let before = quick.read_with(journey.flow.cx, |quick, _| quick.runtime_mode());
    let mode = *RUNTIME_MODES
        .iter()
        .find(|mode| **mode != before && **mode == RuntimeMode::FullAccess)
        .or_else(|| RUNTIME_MODES.iter().find(|mode| **mode != before))
        .expect("another permissions mode");
    let index = RUNTIME_MODES
        .iter()
        .position(|candidate| *candidate == mode)
        .expect("listed mode");
    let handle = quick_window(&mut journey);
    let mut panel = gpui::VisualTestContext::from_window(handle.into(), journey.flow.cx);
    panel.update(|window, cx| {
        quick.update(cx, |quick, cx| {
            quick.focus_prompt(window, cx);
            quick.open_picker(crate::quick_composer::Picker::Permissions, window, cx)
        })
    });
    panel.run_until_parked();
    let from = RUNTIME_MODES
        .iter()
        .position(|candidate| *candidate == before)
        .expect("listed current mode");
    let step = if index > from { "down" } else { "up" };
    for _ in 0..index.abs_diff(from) {
        panel.simulate_keystrokes(step);
    }
    panel.simulate_keystrokes("enter");
    panel.run_until_parked();
    assert_eq!(
        quick.read_with(&panel, |quick, _| quick.runtime_mode()),
        mode
    );
    let wanted = serde_json::to_value(mode).expect("a wire mode");
    let sent = journey.flow.sent.clone();
    journey
        .flow
        .until("the pick is saved as the machine's last access", |_, _| {
            sent.frames
                .lock()
                .expect("sent frames")
                .iter()
                .filter_map(|frame| serde_json::from_str::<Value>(frame).ok())
                .any(|frame| {
                    frame["method"] == "settings.set"
                        && frame["params"]["key"] == "models.lastUsed"
                        && frame["params"]["value"]["runtimeMode"] == wanted
                })
                .then_some(())
        });
}

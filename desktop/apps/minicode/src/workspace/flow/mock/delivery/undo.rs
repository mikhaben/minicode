use super::*;

#[gpui::test]
fn escape_takes_a_held_message_back_with_its_raw_whitespace(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let raw = "  Exact raw message\n  ";
    journey.type_text(raw);
    journey.flow.cx.simulate_keystrokes("enter");
    assert_eq!(journey.text(), "");
    journey.held(raw);
    assert_eq!(journey.prompt_ids("Exact raw message").len(), 1);
    assert_eq!(journey.calls("sessions.send")[0]["params"]["undoMs"], 2500);
    journey.flow.cx.simulate_keystrokes("escape");
    journey.restored(raw);
    assert_eq!(journey.messages("Exact raw message"), 0);
    assert!(journey.calls("sessions.cancel").is_empty());
}

#[gpui::test]
fn sending_an_existing_draft_keeps_its_one_prompt_through_transport_and_hold(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{SessionDraftParams, SessionsDraft};
    let mut journey = Journey::new(cx);
    let text = "A draft already in the transcript";
    journey.flow.call::<SessionsDraft>(SessionDraftParams {
        session_id: "session-6".into(),
        text: text.into(),
        attachments: Vec::new(),
        app: None,
    });
    let draft = journey.flow.until(
        "the daemon's draft is in the transcript",
        |workspace, cx| {
            live_value(workspace, cx)?
                .session
                .blocks
                .iter()
                .find_map(|block| match block.as_ref() {
                    Block::User(user) if user.draft && user.text == text => Some(user.clone()),
                    _ => None,
                })
        },
    );
    let gate = journey
        .transport
        .next("sessions.send", transport::Outcome::Forward, true);
    let actions = journey
        .flow
        .view()
        .update(journey.flow.cx, |view, cx| view.reply_actions(cx));
    journey.flow.cx.update(|window, cx| {
        actions
            .send_draft
            .as_ref()
            .expect("send the existing draft")(&draft, window, cx)
    });
    journey.flow.until_sent_as("sessions.send", text);
    assert_eq!(journey.prompt_ids(text).len(), 1);
    gate.release();
    journey.held(text);
    assert_eq!(journey.prompt_ids(text).len(), 1);
}

#[gpui::test]
fn continue_from_the_feed_sends_at_once_and_the_next_typed_message_is_held(
    cx: &mut TestAppContext,
) {
    use minicode_app_client::rules::follow_up::CONTINUE_PROMPT;
    let mut journey = Journey::new(cx);
    let actions = journey
        .flow
        .view()
        .update(journey.flow.cx, |view, cx| view.reply_actions(cx));
    journey.flow.cx.update(|window, cx| {
        actions
            .continue_turn
            .as_ref()
            .expect("an idle session offers Continue")(None, window, cx)
    });
    journey.flow.until_sent_as("sessions.send", CONTINUE_PROMPT);
    assert!(
        journey.calls("sessions.send")[0]["params"]["undoMs"].is_null(),
        "Continue is not the user's message, so it is not held for Undo"
    );
    assert!(
        !journey.shows("composer-undo"),
        "nothing to undo after Continue"
    );
    journey.type_text("Typed after Continue");
    journey.flow.cx.simulate_keystrokes("enter");
    journey.held("Typed after Continue");
}

#[gpui::test]
fn a_held_send_marks_its_project_without_inventing_foreground_work(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::sessions::{SessionCancelParams, SessionsCancel};
    let mut journey = Journey::new(cx);
    let cwd = journey
        .flow
        .workspace
        .read_with(journey.flow.cx, |workspace, cx| {
            workspace.tree_root(cx).expect("project")
        });
    let running = journey
        .flow
        .workspace
        .read_with(journey.flow.cx, |workspace, _| {
            workspace
                .sessions
                .rows()
                .filter(|row| row.cwd == cwd && row.status == SessionStatus::Running)
                .map(|row| row.id.clone())
                .collect::<Vec<_>>()
        });
    for session_id in running {
        journey.flow.call::<SessionsCancel>(SessionCancelParams {
            session_id,
            run_id: None,
            agents: None,
            app: None,
        });
    }
    let busy = |workspace: &Workspace, cx: &App| {
        let model = workspace.rail_model(cx);
        model
            .projects
            .iter()
            .chain(&model.pinned)
            .chain(model.groups.iter().flat_map(|group| &group.projects))
            .find(|project| project.path == cwd)
            .expect("visible project")
            .busy
    };
    journey.flow.until(
        "the synthetic project has no foreground work",
        |workspace, cx| (!busy(workspace, cx)).then_some(()),
    );
    let gate = journey
        .transport
        .next("sessions.send", transport::Outcome::Forward, true);
    journey.type_text("Sending is not foreground work");
    journey.click("composer-send");
    journey
        .flow
        .until_sent_as("sessions.send", "Sending is not foreground work");
    assert!(
        journey
            .flow
            .workspace
            .read_with(journey.flow.cx, |workspace, cx| busy(workspace, cx))
    );
    gate.release();
    journey.held("Sending is not foreground work");
    journey
        .flow
        .until("the navigation index sees the hold", |workspace, _| {
            workspace
                .sessions
                .rows()
                .find(|row| row.id == "session-6")
                .filter(|row| row.sending)
                .map(|_| ())
        });
    assert!(
        !journey
            .composer()
            .read_with(journey.flow.cx, |input, _| input.is_busy())
    );
}

#[gpui::test]
fn undoing_a_follow_up_leaves_the_running_turn_untouched(cx: &mut TestAppContext) {
    follow_up(cx, false);
}

#[gpui::test]
fn escape_takes_a_follow_up_back_instead_of_arming_stop(cx: &mut TestAppContext) {
    follow_up(cx, true);
}

fn follow_up(cx: &mut TestAppContext, escape: bool) {
    let mut journey = Journey::new(cx);
    journey.running("Already running");
    let run = journey
        .flow
        .workspace
        .read_with(journey.flow.cx, |workspace, cx| {
            live_value(workspace, cx).expect("live").run_id.clone()
        });
    journey
        .flow
        .view()
        .update(journey.flow.cx, |view, _| view.set_undo_send(true));
    journey.type_text("Undo this follow-up only");
    journey.flow.cx.simulate_keystrokes("enter");
    journey.held("Undo this follow-up only");
    assert_eq!(
        journey.prompt_ids("Undo this follow-up only"),
        Vec::<String>::new()
    );
    assert!(
        journey
            .flow
            .cx
            .debug_bounds("backend-message-queue")
            .is_some(),
        "held follow-ups appear in the queue, never as a bubble"
    );
    if escape {
        journey.flow.cx.simulate_keystrokes("escape");
    } else {
        journey.click("composer-undo");
    }
    journey.restored("Undo this follow-up only");
    journey
        .flow
        .workspace
        .read_with(journey.flow.cx, |workspace, cx| {
            let host = live_value(workspace, cx).expect("live");
            assert_eq!(host.run_id, run);
            assert!(
                !host
                    .session
                    .queued_messages
                    .iter()
                    .any(|row| row.text == "Undo this follow-up only")
            );
            assert!(
                !user_texts(host)
                    .iter()
                    .any(|row| row == "Undo this follow-up only")
            );
        });
    assert!(journey.calls("sessions.cancel").is_empty());
}

#[gpui::test]
fn one_prompt_identity_survives_transport_hold_and_the_daemon_echo(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let gate = journey
        .transport
        .next("sessions.send", transport::Outcome::Forward, true);
    let text = "One identity through the window";
    journey.type_text(text);
    journey.click("composer-send");
    journey.flow.until_sent_as("sessions.send", text);
    let command = journey.calls("sessions.send")[0]["commandId"]
        .as_str()
        .expect("command")
        .to_owned();
    assert_eq!(journey.prompt_ids(text), vec![format!("user:{command}")]);
    assert!(journey.flow.cx.debug_bounds("composer-undo").is_none());
    gate.release();
    journey.held(text);
    assert_eq!(journey.prompt_ids(text), vec![format!("user:{command}")]);
    journey.elapse_undo();
    journey.flow.until(
        "the Undo window expires into a running turn",
        |workspace, cx| {
            let host = live_value(workspace, cx)?;
            (host.status == SessionStatus::Running && host.session.sending.is_empty()).then_some(())
        },
    );
    assert_eq!(journey.prompt_ids(text), vec![format!("user:{command}")]);
    assert_eq!(journey.calls("sessions.send").len(), 1);
}

#[gpui::test]
fn leaving_a_held_conversation_sends_once_and_does_not_restore_its_draft(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let raw = "  Keep on leave\n ";
    journey.type_text(raw);
    journey.click("composer-send");
    journey.held(raw);
    let view = journey.flow.view();
    journey.flow.open("session-9");
    journey.elapse_undo();
    journey
        .flow
        .until("the hidden session's held message is delivered", |_, cx| {
            let host = view.read(cx).live().value()?;
            (host.session.sending.is_empty()
                && user_texts(host)
                    .iter()
                    .any(|text| text.trim() == "Keep on leave"))
            .then_some(())
        });
    journey.flow.open("session-6");
    assert_eq!(journey.text(), "");
    let calls = journey.calls("sessions.send");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["params"]["text"], "Keep on leave");
    assert_eq!(calls[0]["params"]["undoMs"], 2500);
}

#[gpui::test]
fn sending_starts_at_the_tap_but_undo_waits_for_the_machine_hold(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let gate = journey
        .transport
        .next("sessions.send", transport::Outcome::Forward, true);
    journey.type_text("Held, then taken back");
    journey.click("composer-send");
    journey
        .flow
        .until_sent_as("sessions.send", "Held, then taken back");
    assert_eq!(journey.prompt_ids("Held, then taken back").len(), 1);
    assert!(journey.flow.cx.debug_bounds("composer-undo").is_none());
    journey.type_text("Typing stays available during transport");
    assert_eq!(journey.text(), "Typing stays available during transport");
    journey.flow.cx.simulate_keystrokes("enter");
    journey.flow.cx.run_until_parked();
    assert_eq!(
        journey.calls("sessions.send").len(),
        1,
        "Enter sends nothing while the held send waits for its receipt"
    );
    assert_eq!(journey.text(), "Typing stays available during transport");
    gate.release();
    journey.held("Held, then taken back");
    journey.click("composer-undo");
    journey.restored("Held, then taken back");
    assert_eq!(journey.messages("Held, then taken back"), 0);
    assert!(journey.calls("sessions.cancel").is_empty());
}

#[gpui::test]
fn a_fresh_send_gives_an_old_session_the_first_working_place(cx: &mut TestAppContext) {
    use minicode_app_client::rules::navigator::SessionSort;
    use minicode_app_client::rules::session_list::SESSION_PRIORITY;
    use minicode_connection::minicode_protocol::sessions::SessionsListEvent;

    let mut journey = Journey::new(cx);
    journey
        .flow
        .workspace
        .update(journey.flow.cx, |workspace, cx| {
            let session = workspace
                .sessions
                .rows()
                .find(|row| row.id == "session-6")
                .expect("listed continuation")
                .clone();
            let project = session.project_id.clone();
            workspace
                .sessions
                .edit_folders(&project, |folders| folders.clear());
            for (id, age) in [("working-peer", 60_000), ("working-lower", 120_000)] {
                let peer = minicode_connection::minicode_protocol::sessions::HostSessionSummary {
                    id: id.into(),
                    created_at: crate::workspace::unix_ms() - age,
                    status: SessionStatus::Running,
                    latest_turn: None,
                    ..session.clone()
                };
                workspace
                    .sessions
                    .apply_event(
                        &project,
                        SessionsListEvent::Upsert {
                            session: Box::new(peer),
                        },
                    )
                    .expect("list the working peer");
            }
            workspace.set_session_sort(SessionSort::Priority, cx);
        });
    let working = |journey: &mut Journey<'_>| {
        journey
            .flow
            .workspace
            .read_with(journey.flow.cx, |workspace, _| {
                workspace
                    .rail_items
                    .iter()
                    .filter_map(|row| match &row.item {
                        Item::Session(card)
                            if matches!(
                                card.id.as_str(),
                                "session-6" | "working-peer" | "working-lower"
                            ) =>
                        {
                            Some((card.id.clone(), workspace.projects.session_bands[&card.id]))
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
    };
    let peer = ("working-peer".to_owned(), SESSION_PRIORITY.working);
    let lower = ("working-lower".to_owned(), SESSION_PRIORITY.working);
    assert_eq!(
        working(&mut journey),
        [
            peer.clone(),
            lower.clone(),
            ("session-6".to_owned(), SESSION_PRIORITY.idle)
        ]
    );

    let text = "Continue this older session";
    let gate = journey
        .transport
        .next("sessions.send", transport::Outcome::Forward, true);
    journey.type_text(text);
    journey.click("composer-send");
    journey.flow.until_sent_as("sessions.send", text);
    let at_tap = working(&mut journey);
    gate.release();
    journey.held(text);
    journey
        .flow
        .until("the list reports the held send", |workspace, _| {
            workspace
                .sessions
                .rows()
                .any(|row| row.id == "session-6" && row.sending)
                .then_some(())
        });
    journey
        .flow
        .workspace
        .update(journey.flow.cx, |workspace, cx| {
            workspace.refresh_rail(cx);
            if let Some(ticker) = &mut workspace.held {
                while let Some(due) = ticker.next_deadline_ms() {
                    ticker.advance(due);
                }
            }
            workspace.refresh_rail(cx);
        });
    let held = working(&mut journey);
    journey.elapse_undo();
    journey
        .flow
        .until("the list reports the running turn", |workspace, _| {
            workspace
                .sessions
                .rows()
                .any(|row| {
                    row.id == "session-6" && row.status == SessionStatus::Running && !row.sending
                })
                .then_some(())
        });
    let running = working(&mut journey);
    let expected = [
        ("session-6".to_owned(), SESSION_PRIORITY.working),
        peer,
        lower,
    ];
    assert_eq!(
        [at_tap, held, running],
        [expected.clone(), expected.clone(), expected]
    );
}

#[gpui::test]
fn rapid_double_escape_on_antigravity_takes_back_once_without_undo_failed_notice(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::SessionsConfigure;
    let mut journey = Journey::new(cx);
    journey.flow.call::<SessionsConfigure>(
        serde_json::from_value(serde_json::json!({
            "sessionId": "session-6",
            "harness": "antigravity",
            "model": "antigravity:gemini-3.5-pro",
            "runtimeMode": "full-access"
        }))
        .expect("configured Antigravity session"),
    );
    let raw = "ok can u pls reinstall minicode and back if needed to my pc";
    journey.type_text(raw);
    journey.flow.cx.simulate_keystrokes("enter");
    journey.held(raw);
    let undo_gate = journey
        .transport
        .next("sessions.undoSend", transport::Outcome::Forward, true);
    journey.flow.cx.simulate_keystrokes("escape");
    journey
        .flow
        .until_sent("\"method\":\"sessions.undoSend\"", 1);
    journey.flow.cx.simulate_keystrokes("escape");
    journey.click("composer-undo");
    journey.flow.cx.run_until_parked();
    assert_eq!(
        journey.calls("sessions.undoSend").len(),
        1,
        "a second Escape or click while undoSend is in flight must not dispatch a duplicate command"
    );
    undo_gate.release();
    journey.restored(raw);
    journey.flow.cx.simulate_keystrokes("escape");
    journey.flow.cx.run_until_parked();
    assert_eq!(
        journey.calls("sessions.undoSend").len(),
        1,
        "Escape right after undoSend succeeds must not dispatch a stale undoSend"
    );
    let notice = journey.composer().read_with(journey.flow.cx, |input, _| {
        input.file_notice().map(str::to_owned)
    });
    assert_eq!(notice, None, "Undo must not leave a false failure notice");
    assert_eq!(journey.messages(raw), 0);
}

#[gpui::test]
fn escape_while_hold_is_in_flight_or_unfocused_undoes_held_message(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::sessions::SessionsConfigure;
    let mut journey = Journey::new(cx);
    journey.flow.call::<SessionsConfigure>(
        serde_json::from_value(serde_json::json!({
            "sessionId": "session-6",
            "harness": "antigravity",
            "model": "antigravity:gemini-3.5-pro",
            "runtimeMode": "full-access"
        }))
        .expect("configured Antigravity session"),
    );
    let workspace = journey.flow.workspace.clone();
    journey.flow.cx.update(|window, cx| {
        crate::window::watch(&workspace, crate::window::state::MAIN, window, cx)
    });
    let gate = journey
        .transport
        .next("sessions.send", transport::Outcome::Forward, true);
    let first = "Pressed Esc right after Enter";
    journey.type_text(first);
    journey.flow.cx.simulate_keystrokes("enter");
    journey.flow.until_sent_as("sessions.send", first);
    journey.flow.cx.simulate_keystrokes("escape");
    gate.release();
    journey.restored(first);
    assert_eq!(journey.calls("sessions.undoSend").len(), 1);
    assert_eq!(journey.messages(first), 0);

    let second = "Pressed Esc while focus is outside composer";
    journey.type_text(second);
    journey.click("composer-send");
    journey.held(second);
    journey.flow.cx.update(|window, cx| window.blur(cx));
    journey.flow.cx.run_until_parked();
    journey.flow.cx.simulate_keystrokes("escape");
    journey.restored(second);
    let restored_focus = journey
        .composer()
        .read_with(journey.flow.cx, |input, cx| input.focus_handle(cx));
    assert!(
        journey
            .flow
            .cx
            .update(|window, _| restored_focus.is_focused(window)),
        "unfocused Escape focuses the composer immediately when taking back a held message"
    );
    let notice = journey.composer().read_with(journey.flow.cx, |input, _| {
        input.file_notice().map(str::to_owned)
    });
    assert_eq!(notice, None);
    assert_eq!(journey.messages(second), 0);
}

#[gpui::test]
fn escape_dismisses_slash_picker_during_pending_or_held_send_without_undoing(
    cx: &mut TestAppContext,
) {
    let mut journey = Journey::new(cx);
    let gate = journey
        .transport
        .next("sessions.send", transport::Outcome::Forward, true);
    let sent = "Keep sending while picker closes";
    journey.type_text(sent);
    journey.click("composer-send");
    journey.flow.until_sent_as("sessions.send", sent);

    journey.type_text("/d");
    assert!(
        journey
            .composer()
            .read_with(journey.flow.cx, |input, cx| input
                .menus()
                .read(cx)
                .is_open(cx)),
        "typing a slash prefix during transport opens the command picker"
    );
    journey.flow.cx.simulate_keystrokes("escape");
    journey.flow.cx.run_until_parked();
    assert!(
        !journey
            .composer()
            .read_with(journey.flow.cx, |input, cx| input
                .menus()
                .read(cx)
                .is_open(cx)),
        "Escape dismisses the open command picker first"
    );
    assert_eq!(journey.text(), "/d");

    gate.release();
    journey.held(sent);
    journey.flow.cx.run_until_parked();
    assert!(
        journey.calls("sessions.undoSend").is_empty(),
        "dismissing the picker while awaiting hold must not queue Undo"
    );
    assert_eq!(journey.text(), "/d");

    journey.flow.cx.simulate_keystrokes("backspace backspace");
    journey.type_text("/");
    assert!(
        journey
            .composer()
            .read_with(journey.flow.cx, |input, cx| input
                .menus()
                .read(cx)
                .is_open(cx)),
        "typing a slash prefix during a confirmed hold opens the command picker"
    );
    journey.flow.cx.simulate_keystrokes("escape");
    journey.flow.cx.run_until_parked();
    assert!(
        !journey
            .composer()
            .read_with(journey.flow.cx, |input, cx| input
                .menus()
                .read(cx)
                .is_open(cx)),
        "Escape dismisses the picker during a confirmed hold"
    );
    assert!(
        journey.calls("sessions.undoSend").is_empty(),
        "dismissing the picker during a confirmed hold must not dispatch undoSend"
    );
    assert_eq!(journey.text(), "/");
}

#[gpui::test]
fn delayed_undo_reply_restores_draft_without_stealing_focus_after_navigation(
    cx: &mut TestAppContext,
) {
    let mut journey = Journey::new(cx);
    let raw = "Restore quietly in background";
    journey.type_text(raw);
    journey.click("composer-send");
    journey.held(raw);

    let origin_composer = journey.composer();
    let undo_gate = journey
        .transport
        .next("sessions.undoSend", transport::Outcome::Forward, true);
    journey.flow.cx.simulate_keystrokes("escape");
    journey
        .flow
        .until_sent("\"method\":\"sessions.undoSend\"", 1);

    journey
        .flow
        .workspace
        .update_in(journey.flow.cx, |workspace, window, cx| {
            workspace.open_id("session-9", window, cx);
        });
    let destination_focus = journey
        .composer()
        .read_with(journey.flow.cx, |input, cx| input.focus_handle(cx));
    journey
        .flow
        .cx
        .update(|window, cx| window.focus(&destination_focus, cx));
    journey.flow.cx.run_until_parked();
    assert!(
        journey
            .flow
            .cx
            .update(|window, _| destination_focus.is_focused(window))
    );

    undo_gate.release();
    journey
        .flow
        .until("origin session restores its draft", |_, cx| {
            origin_composer
                .read(cx)
                .draft(cx)
                .filter(|draft| draft.text == raw)
                .map(|_| ())
        });
    journey.flow.cx.run_until_parked();
    assert!(
        journey
            .flow
            .cx
            .update(|window, _| destination_focus.is_focused(window)),
        "delayed undoSend completion must not steal focus from the newly active session"
    );
}

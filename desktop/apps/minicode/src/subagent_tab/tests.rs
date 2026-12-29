use minicode_connection::minicode_protocol::sessions::SessionSync;
use serde_json::json;

use super::*;

#[path = "files_tests.rs"]
mod files;

#[path = "question_upload_tests.rs"]
mod question_upload;

#[gpui::test]
fn a_message_draft_clears_only_on_its_own_acceptance_without_an_edit(
    cx: &mut gpui::TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("runtime");
    let (tab, cx) = mounted(source(Some("n1"), "g1"), None, &runtime, cx);
    for (state, operation, edit) in [
        ("refused", "mine", false),
        ("uncertain", "mine", false),
        ("accepted", "other", false),
        ("accepted", "mine", true),
        ("accepted", "mine", false),
    ] {
        let snapshot = |admission: &str| {
            let mut child = agent("n1", "direct_conversation");
            child["lastOperation"] = json!({"operationId":operation,"admission":admission,"action":"start","actor":{"kind":"user"},"at":1,"reportedBy":"daemon"});
            host(json!([child]))
        };
        tab.update(cx, |tab, cx| {
            tab.message
                .update(cx, |field, cx| field.set_text("Draft", cx));
            tab.sent = Some(("mine".into(), tab.draft_revision));
            tab.awaiting = Some(Awaiting {
                operation_id: "mine".into(),
                execution_id: Some("old".into()),
            });
        });
        cx.update(|_, cx| seed(&tab, snapshot("requested"), cx));
        if edit {
            tab.update(cx, |tab, cx| {
                tab.message
                    .update(cx, |field, cx| field.insert_text("!", cx))
            });
            cx.run_until_parked();
        }
        let before = tab.read_with(cx, |tab, cx| tab.message.read(cx).text().to_owned());
        assert!(!before.is_empty());
        cx.update(|_, cx| seed(&tab, snapshot(state), cx));
        let after = tab.read_with(cx, |tab, cx| tab.message.read(cx).text().to_owned());
        assert_eq!(
            after,
            if state == "accepted" && operation == "mine" && !edit {
                ""
            } else {
                &before
            }
        );
    }
}

pub(crate) fn seed(tab: &Entity<SubagentTab>, value: HostSession, cx: &mut App) {
    tab.update(cx, |tab, cx| {
        tab._follow = Task::ready(());
        tab.gone = false;
        tab.live = LiveSession::seeded(value);
        tab.synced(cx);
    });
}

fn host(agents: serde_json::Value) -> HostSession {
    serde_json::from_value(json!({
        "projectId": "p1", "app": "minicode", "revision": 1, "status": "running",
        "createdAt": 1, "updatedAt": 1,
        "session": {
            "id": "s-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Review", "cwd": "/tmp/p1", "busy": true,
            "blocks": [
                { "role": "user", "id": "u1", "text": "Review it", "turn": { "runId": "r1", "state": "running" } },
                { "role": "tool", "id": "g1", "title": "Task: review", "kind": "task", "status": "in_progress",
                  "callId": "call-a" }
            ],
            "nativeAgents": agents,
        },
    }))
    .expect("a synthetic session")
}

fn agent(id: &str, profile: &str) -> serde_json::Value {
    json!({ "id": id, "name": format!("Reviewer {id}"), "sourceCallIds": ["call-a"], "profile": profile,
        "availability": "addressable", "model": "claude-opus-5-5", "effort": "high",
        "execution": { "id": format!("exec-{id}"), "state": "running" },
        "interactions": [{ "requestId": format!("ask-{id}"), "kind": "approval", "title": "Shell",
            "command": "rm -rf build", "executionId": format!("exec-{id}") }] })
}

fn source(agent_id: Option<&str>, block_id: &str) -> SubagentTabSource {
    SubagentTabSource {
        session_id: "s-1".into(),
        block_id: block_id.into(),
        agent_id: agent_id.map(str::to_owned),
        title: "Reviewer".into(),
        env: None,
    }
}

#[test]
fn a_tab_shows_the_agent_it_names_and_only_a_sole_linked_one_otherwise() {
    let two = host(json!([agent("n1", "stop_only"), agent("n2", "stop_only")]));
    let named = shown_agent(&two, &source(Some("n2"), "g1"));
    assert_eq!(named.0.map(Block::id), Some("g1"));
    assert_eq!(named.1.map(|agent| agent.id.as_str()), Some("n2"));
    assert_eq!(
        shown_agent(&two, &source(None, "g1")).1,
        None,
        "a call that spawned two agents never guesses one"
    );
    let one = host(json!([agent("n1", "stop_only")]));
    assert_eq!(
        shown_agent(&one, &source(None, "g1"))
            .1
            .map(|agent| agent.id.as_str()),
        Some("n1")
    );
    assert_eq!(shown_agent(&one, &source(None, "gone")).0, None);
}

#[gpui::test]
fn a_subagent_tab_names_its_model_from_the_projects_catalog(cx: &mut gpui::TestAppContext) {
    use minicode_app_client::rules::models::ModelCatalogState;
    let value = host(json!([agent("n1", "running_steer")]));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let (tab, cx) = mounted(source(Some("n1"), "g1"), Some(value.clone()), &runtime, cx);
    tab.update(cx, |tab, cx| {
        tab.catalogs.update(cx, |catalogs, cx| {
            for (project, name) in [(None, "Machine name"), (Some("p1"), "Project name")] {
                let catalog = serde_json::from_value(json!({
                    "models": { "claude": [{ "id": "claude:opus-5-5", "nativeId": "claude-opus-5-5", "harness": "claude", "name": name }] },
                    "errors": {}
                })).expect("a synthetic catalog");
                let state = ModelCatalogState::default().read(value.session.harness, &catalog).expect("a catalog read");
                catalogs.set_state(&tab.machine.machines, &tab.machine.id, project, state, cx);
            }
        });
        assert_eq!(tab.runtime_label(&value, Some("claude-opus-5-5"), None, cx), "Claude Code · Project name");
    });
}

#[gpui::test]
fn remote_mkv_play_via_real_subagent_tab_callback_reports_error_without_double_lease_panic(
    cx: &mut gpui::TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{Attachment, AttachmentKind};
    use minicode_ui::draft_files::DraftFile;

    let value = host(json!([agent("n1", "running_steer")]));
    let runtime = minicode_connection::runtime().expect("runtime");
    let mut remote_source = source(Some("n1"), "g1");
    remote_source.env = Some("remote-box".into());
    let (tab, cx) = mounted(remote_source, Some(value), &runtime, cx);

    let mkv = DraftFile::from_attachment(Attachment {
        blob_id: None,
        path: Some("/srv/demo.mkv".into()),
        name: "demo.mkv".into(),
        mime_type: "video/x-matroska".into(),
        kind: AttachmentKind::File,
        size: 40 * 1024 * 1024,
        origin: None,
    });
    assert!(mkv.opens_as_video());

    let play_file = tab
        .update(cx, |tab, cx| tab.reply_actions(cx).play_file)
        .expect("SubagentTab play_file callback");
    cx.update(|window, cx| play_file(&mkv, window, cx));
    cx.run_until_parked();

    let error = tab.read_with(cx, |tab, _| tab.error.clone());
    let message = error.expect("unsupported remote .mkv sets SubagentTab error");
    assert!(
        message.contains("demo.mkv") && message.contains("isn’t a supported video"),
        "unexpected subagent error: {message}"
    );
}

#[test]
fn a_sent_control_unlocks_once_its_operation_lands_or_the_run_moves_on() {
    let agent: NativeAgent =
        serde_json::from_value(json!({ "id": "n1", "name": "R", "profile": "running_steer",
        "availability": "addressable", "execution": { "id": "exec-1", "state": "running" },
        "lastOperation": { "operationId": "op-1", "action": "steer", "actor": { "kind": "user" }, "at": 1,
            "admission": "accepted", "reportedBy": "daemon" } }))
        .expect("a synthetic agent");
    assert!(awaiting_settled(&agent, "op-1", Some("exec-1")));
    assert!(
        !awaiting_settled(&agent, "op-2", Some("exec-1")),
        "still waiting on op-2"
    );
    assert!(
        awaiting_settled(&agent, "op-2", Some("exec-0")),
        "a new execution ends the wait"
    );
}

fn mounted<'a>(
    source: SubagentTabSource,
    value: Option<HostSession>,
    runtime: &tokio::runtime::Runtime,
    cx: &'a mut gpui::TestAppContext,
) -> (Entity<SubagentTab>, &'a mut gpui::VisualTestContext) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let machines = cx.new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let (tab, cx) = cx.add_window_view(move |window, cx| {
        let machine = Machine {
            machines,
            id: minicode_connection::machines::MachineId("atlas".into()),
        };
        SubagentTab::new(source, machine, window, cx)
    });
    cx.run_until_parked();
    if let Some(value) = value {
        tab.update(cx, |tab, cx| {
            tab.gone = false;
            let applied = tab.live.apply(SessionSync::Snapshot {
                value,
                window: None,
            });
            assert_eq!(applied, Synced::Applied);
            tab.synced(cx);
        });
    }
    cx.run_until_parked();
    (tab, cx)
}

#[gpui::test]
fn native_agent_steer_and_stop_are_keyboard_controls_and_report_refusals(
    cx: &mut gpui::TestAppContext,
) {
    let mut native = agent("n1", "running_steer");
    native["interactions"] = json!([]);
    let value = host(json!([native]));
    let runtime = minicode_connection::runtime().expect("test runtime");
    let (tab, cx) = mounted(source(Some("n1"), "g1"), Some(value), &runtime, cx);
    tab.update(cx, |tab, cx| {
        tab.message
            .update(cx, |field, cx| field.set_text("Check this too", cx));
        cx.notify();
    });
    cx.update(|window, _| window.activate_window());
    cx.simulate_a11y_activation();
    for name in [STEER, STOP] {
        let mut reached = false;
        for _ in 0..40 {
            cx.update(|window, cx| {
                window.focus_next(cx);
                window.refresh();
            });
            cx.run_until_parked();
            let focused = cx
                .update(|window, _| minicode_ui::a11y::Tree::read(window))
                .and_then(|tree| tree.focused());
            if focused.is_some_and(|control| control.name == name) {
                reached = true;
                break;
            }
        }
        assert!(reached, "the keyboard reaches {name}");
        tab.update(cx, |tab, _| tab.error = None);
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").expect("key"),
        });
        cx.run_until_parked();
        assert!(
            tab.read_with(cx, |tab, _| tab.error.is_some()),
            "{name} attempts its request against the disconnected synthetic machine"
        );
    }
}

#[gpui::test]
fn a_native_agents_tab_draws_its_approval_message_field_and_runtime_with_stop(
    cx: &mut gpui::TestAppContext,
) {
    let value = host(json!([agent("n1", "running_steer")]));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let (_, cx) = mounted(source(Some("n1"), "g1"), Some(value), &runtime, cx);
    for selector in [
        "subagent-native-controls",
        "open-approval-ask-n1",
        "subagent-message",
        "subagent-runtime",
        "subagent-stop",
        "subagent-send",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector} is drawn");
    }
    let pill = cx.debug_bounds("subagent-message").expect("message pill");
    for button in ["subagent-stop", "subagent-send"] {
        let bounds = cx.debug_bounds(button).expect("round button");
        assert!(pill.contains(&bounds.center()), "{button} sits in the pill");
        assert_eq!(bounds.size.width, bounds.size.height, "{button} is round");
    }
    let runtime = cx.debug_bounds("subagent-runtime").expect("runtime line");
    assert!(
        runtime.top() >= pill.bottom(),
        "the runtime line sits under the pill"
    );
    assert!(cx.debug_bounds("subagent-gone").is_none());
}

#[gpui::test]
fn a_finished_stop_only_agent_shows_its_runtime_and_finished_time_without_stop(
    cx: &mut gpui::TestAppContext,
) {
    let mut done = agent("n1", "stop_only");
    done["execution"] =
        json!({ "id": "exec-n1", "state": "settled", "startedAt": 0, "endedAt": 134_000 });
    done["interactions"] = json!([]);
    let value = host(json!([done]));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let (tab, cx) = mounted(source(Some("n1"), "g1"), Some(value), &runtime, cx);
    assert!(cx.debug_bounds("subagent-finished").is_some());
    assert!(cx.debug_bounds("subagent-stop").is_none());
    let agent = tab.read_with(cx, |tab, _| tab.native()).expect("the agent");
    assert_eq!(
        super::native::finished_label(&agent).as_deref(),
        Some("Finished \u{b7} 2m 14s")
    );
}

#[gpui::test]
fn a_stop_only_agent_offers_stop_without_a_message_field(cx: &mut gpui::TestAppContext) {
    let value = host(json!([agent("n1", "stop_only")]));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let (_, cx) = mounted(source(Some("n1"), "g1"), Some(value), &runtime, cx);
    assert!(cx.debug_bounds("subagent-stop").is_some());
    assert!(
        cx.debug_bounds("subagent-message").is_none(),
        "a stop-only profile takes no message"
    );
}

#[gpui::test]
fn a_native_agent_without_its_call_rolls_its_status_through_the_ticker(
    cx: &mut gpui::TestAppContext,
) {
    let mut quiet = agent("n1", "stop_only");
    quiet["interactions"] = json!([]);
    let value = host(json!([quiet]));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let (tab, cx) = mounted(source(Some("n1"), "gone-call"), Some(value), &runtime, cx);
    assert!(
        cx.debug_bounds("subagent-heading-n1-native").is_some(),
        "the heading's status is the activity's native status line"
    );
    assert!(
        tab.read_with(cx, |tab, _| tab.ticking())
            .iter()
            .any(|(key, _)| key == "subagent-heading-n1"),
        "a running agent's heading ticks"
    );
}

#[gpui::test]
fn a_run_gone_from_its_session_says_so(cx: &mut gpui::TestAppContext) {
    let value = host(json!([]));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let (_, cx) = mounted(source(None, "missing"), Some(value), &runtime, cx);
    assert!(cx.debug_bounds("subagent-gone").is_some());
    assert!(cx.debug_bounds("subagent-dock").is_none());
}

#[gpui::test]
fn a_native_agents_question_is_the_full_question_form_as_in_a_session(
    cx: &mut gpui::TestAppContext,
) {
    let mut asking = agent("n1", "running_steer");
    asking["interactions"] = json!([{ "requestId": "ask-n1", "kind": "question", "title": "Fixture format",
        "executionId": "exec-n1",
        "questions": [{ "id": "format", "prompt": "Which fixture format?", "multiSelect": false, "allowCustom": true,
            "options": [{ "id": "json", "label": "JSON files" }, { "id": "inline", "label": "Inline objects" }] }] }]);
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let (_, cx) = mounted(
        source(Some("n1"), "g1"),
        Some(host(json!([asking]))),
        &runtime,
        cx,
    );
    for selector in [
        crate::question_form::QUESTION_FORM,
        "question-option-json",
        "question-option-inline",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector} is drawn");
    }
    assert!(
        cx.debug_bounds("ask-n1-request-option-json").is_none(),
        "the compact request row is not the question's form"
    );
}

#[gpui::test]
fn a_native_agents_message_grows_like_the_composer_and_offers_only_what_it_supports(
    cx: &mut gpui::TestAppContext,
) {
    let value = host(json!([agent("n1", "running_steer")]));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let (tab, cx) = mounted(source(Some("n1"), "g1"), Some(value), &runtime, cx);
    let bounds = |id: &'static str, cx: &mut gpui::VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} is drawn"))
    };
    let send = bounds("subagent-send", cx);
    assert_eq!(send.size.width, gpui::px(crate::composer::ACTION_SIZE));
    let field = bounds("subagent-field", cx);
    assert!(
        (field.center().y - send.center().y).abs() < gpui::px(1.),
        "one line sits beside Send, as in the composer"
    );
    tab.update(cx, |tab, cx| {
        tab.message
            .update(cx, |field, cx| field.set_text("first\nsecond", cx));
        cx.notify();
    });
    let field = bounds("subagent-field", cx);
    let send = bounds("subagent-send", cx);
    assert!(
        field.bottom() <= send.top(),
        "a second line moves the text above Send, as in the composer"
    );
    for absent in [
        "composer-plus",
        "composer-model",
        crate::access_picker::ACCESS_PICKER,
        "footer-provider-usage",
    ] {
        assert!(
            cx.debug_bounds(absent).is_none(),
            "{absent} is not offered: the native agent API takes text, stop and replies only"
        );
    }
    let pill = bounds("subagent-message", cx);
    let runtime = bounds("subagent-runtime", cx);
    assert!(
        runtime.top() >= pill.bottom(),
        "the footer row sits under the pill"
    );
}

pub(crate) fn long_trail_session(steps: usize, report_lines: usize) -> HostSession {
    let steps: Vec<serde_json::Value> = (0..steps)
        .map(|step| {
            let (kind, text) = match step % 3 {
                0 => ("read", format!("Read src/part_{step}.rs")),
                1 => ("execute", format!("Bash cargo test part_{step}")),
                _ => ("edit", format!("Edit src/part_{step}.rs")),
            };
            json!({ "id": format!("s{step}"), "kind": "tool", "text": text, "toolKind": kind,
                    "status": "completed" })
        })
        .collect();
    let fence = (0..report_lines)
        .map(|line| format!("let line_{line} = {line};"))
        .collect::<Vec<_>>()
        .join("\n");
    let report = format!("# Report\n\nFound three issues.\n\n```rust\n{fence}\n```\n\nDone.");
    serde_json::from_value(json!({
        "projectId": "p1", "app": "minicode", "revision": 1, "status": "running",
        "createdAt": 1, "updatedAt": 1,
        "session": {
            "id": "s-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Review", "cwd": "/tmp/p1", "busy": true,
            "blocks": [
                { "role": "user", "id": "u1", "text": "Review it",
                  "turn": { "runId": "r1", "state": "running" } },
                { "role": "tool", "id": "g1", "title": "Task: review", "kind": "task",
                  "status": "completed", "callId": "call-a", "detail": report,
                  "agentRun": { "name": "Review the change", "steps": steps } }
            ],
            "nativeAgents": [],
        },
    }))
    .expect("a synthetic session")
}

pub(crate) fn trail_source() -> SubagentTabSource {
    source(None, "g1")
}

#[gpui::test]
fn no_row_of_a_long_subagent_trail_outgrows_the_tab(cx: &mut gpui::TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let value = long_trail_session(60, 120);
    let (tab, cx) = mounted(trail_source(), Some(value), &runtime, cx);
    let rows = tab.read_with(cx, |tab, _| tab.trail.list().state().item_count());
    assert!(
        rows > 8,
        "the trail and report are rows, not one subtree: {rows}"
    );
    for item_ix in (0..rows).step_by(2) {
        tab.update(cx, |tab, _| {
            tab.trail.list().state().scroll_to(gpui::ListOffset {
                item_ix,
                offset_in_item: px(0.),
            })
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let tall = tab.read_with(cx, |tab, _| tab.trail.list().record_tall_rows());
        assert_eq!(tall, 0, "a row from {item_ix} outgrew the subagent tab");
    }
}

use super::*;

#[gpui::test]
fn a_conversation_not_read_yet_draws_the_thread_skeleton(cx: &mut gpui::TestAppContext) {
    let loading = read_items(cx, |live| live.profile = Some(home_profile("home-1")));
    assert_eq!(loading, ["skeleton"]);
}

#[gpui::test]
fn a_failed_first_read_offers_try_again_which_reads_again(cx: &mut gpui::TestAppContext) {
    let (live, cx) = unread(cx, "environment_offline");
    assert!(cx.debug_bounds("state-panel").is_some());
    assert!(cx.debug_bounds("conversation-close").is_none());
    click(cx, "conversation-retry");
    assert_eq!(live.read_with(cx, |live, _| live.ended.clone()), None);
}

#[gpui::test]
fn a_removed_conversation_offers_close_and_no_retry(cx: &mut gpui::TestAppContext) {
    let (_, cx) = unread(cx, "not_found");
    let closed = Rc::new(std::cell::Cell::new(false));
    let seen = closed.clone();
    cx.update(|window, cx| {
        let conversation = window
            .root::<Conversation>()
            .flatten()
            .expect("the conversation is the root");
        conversation.update(cx, |conversation, cx| {
            conversation.set_on_close(
                Rc::new(move |_: &mut Window, _: &mut gpui::App| seen.set(true)),
                cx,
            );
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("conversation-retry").is_none());
    click(cx, "conversation-close");
    assert!(closed.get());
}

#[gpui::test]
fn an_empty_side_conversation_says_no_messages_yet_but_the_home_chat_does_not(
    cx: &mut gpui::TestAppContext,
) {
    let side = read_items(cx, |live| live.home = Some(quiet_session(false)));
    assert_eq!(side, ["empty"]);
    let home = read_items(cx, |live| {
        live.profile = Some(home_profile("side-1"));
        live.home = Some(quiet_session(false));
    });
    assert!(home.is_empty(), "{home:?}");
}

#[gpui::test]
fn an_archived_conversation_says_so(cx: &mut gpui::TestAppContext) {
    let archived = read_items(cx, |live| live.home = Some(quiet_session(true)));
    assert_eq!(archived.first().map(String::as_str), Some("archived"));
}

#[gpui::test]
fn an_uncertain_stop_shows_its_own_line_but_a_working_refusal_of_archive_does_not(
    cx: &mut gpui::TestAppContext,
) {
    let shown = read_items(cx, |live| {
        live.home = Some(quiet_session(false));
        live.requests.insert(
            STOP.into(),
            RequestOutcome::Uncertain {
                command_id: "c1".into(),
                method: crate::live::RequestMethod::Cancel,
            },
        );
        live.requests.insert(
            ARCHIVE.into(),
            RequestOutcome::Refused(SESSION_WORKING.into()),
        );
    });
    assert_eq!(shown, ["operation:stop", "empty"]);
}

#[test]
fn failure_copy_names_the_machine_by_its_own_name_then_its_row_then_its_id() {
    use minibot_native::machine_choice::MachineRow;
    let id = MachineId("m-2".into());
    let rows = [MachineRow {
        id: id.clone(),
        name: "Studio".into(),
        status: minicode_app_client::rules::machine_status::LinkState::Open,
    }];
    assert_eq!(machine_name(Some("Atlas"), &rows, &id), "Atlas");
    assert_eq!(machine_name(None, &rows, &id), "Studio");
    assert_eq!(machine_name(None, &[], &id), "m-2");
}

pub(crate) fn limited_session(resets_at: i64) -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": false,
            "blocks": [
                {"role": "user", "id": "u1", "text": "go", "turn": {"runId": "run-1", "state": "settled"}},
                {"role": "assistant", "id": "r1", "text": "Partly done"},
            ],
            "usageLimit": {"resetsAt": resets_at, "resumeAtReset": false},
        },
    }))
    .expect("a host session")
}

#[gpui::test]
fn a_paused_turn_offers_resume_at_reset_and_dismiss_reaches_the_machine(
    cx: &mut gpui::TestAppContext,
) {
    let (live, cx) = drawn(cx, limited_session(i64::MAX / 2));
    assert!(cx.debug_bounds("usage-limit").is_some());
    assert!(cx.debug_bounds("usage-limit-resume").is_some());
    click(cx, "usage-limit-dismiss");
    assert_eq!(
        live.read_with(cx, |live, _| live.requests.get(USAGE_LIMIT).cloned()),
        Some(RequestOutcome::Pending)
    );
}

#[gpui::test]
fn a_limit_whose_window_already_reset_offers_no_resume_toggle(cx: &mut gpui::TestAppContext) {
    let (_, cx) = drawn(cx, limited_session(1));
    assert!(cx.debug_bounds("usage-limit").is_some());
    assert!(cx.debug_bounds("usage-limit-resume").is_none());
}

#[gpui::test]
fn a_limit_the_account_blocked_offers_its_action_instead_of_resume_at_reset(
    cx: &mut gpui::TestAppContext,
) {
    let mut session = limited_session(i64::MAX / 2);
    if let Some(limit) = session.session.usage_limit.as_mut() {
        limit.account_block = Some(
            minicode_connection::minicode_protocol::accounts::UsageFailureReason::CreditsExhausted,
        );
    }
    let (_, cx) = drawn(cx, session);
    assert!(cx.debug_bounds("usage-limit").is_some());
    assert!(
        cx.debug_bounds("usage-limit-resume").is_none(),
        "a blocked account never resumes by itself"
    );
    assert!(
        cx.debug_bounds("usage-limit-action").is_some(),
        "Claude's out-of-credits block opens billing"
    );
}

fn timed_out_session() -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": false,
            "blocks": [
                {"role": "user", "id": "u1", "text": "go", "turn": {"runId": "run-1", "state": "failed"}},
                {"role": "system", "id": "e1", "text": "Claude didn't start in time", "notice": "error", "startTimedOut": true},
            ],
        },
    }))
    .expect("a host session")
}

#[gpui::test]
fn a_start_timeout_has_a_failure_card_and_retry(cx: &mut gpui::TestAppContext) {
    let (_, cx) = drawn(cx, timed_out_session());
    assert!(names(cx).iter().any(|name| name == "Turn failed"));
    assert!(cx.debug_bounds("turn-retry").is_some());
    assert!(cx.debug_bounds("start-timeout-step").is_none());
}

fn ended_session(turn: serde_json::Value) -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": false,
            "blocks": [{"role": "user", "id": "u1", "text": "go", "turn": turn}],
        },
    }))
    .expect("a host session")
}

fn names(cx: &mut gpui::VisualTestContext) -> Vec<String> {
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the window keeps an accessibility tree")
        .controls()
        .into_iter()
        .map(|control| control.name)
        .collect()
}

#[gpui::test]
fn a_failed_turn_is_an_alert_named_turn_failed(cx: &mut gpui::TestAppContext) {
    let failed = serde_json::json!({"runId": "run-1", "state": "failed", "error": "Boom", "dispatchedAt": 2});
    let (_, cx) = drawn(cx, ended_session(failed));
    let drawn = names(cx);
    assert!(drawn.iter().any(|name| name == "Turn failed"), "{drawn:?}");
    assert!(!drawn.iter().any(|name| name == "Message not sent"));
}

#[gpui::test]
fn a_message_stopped_before_sending_is_an_alert_named_message_not_sent(
    cx: &mut gpui::TestAppContext,
) {
    let (_, cx) = drawn(
        cx,
        ended_session(serde_json::json!({"runId": "run-1", "state": "stopped"})),
    );
    let drawn = names(cx);
    assert!(
        drawn.iter().any(|name| name == "Message not sent"),
        "{drawn:?}"
    );
}

#[gpui::test]
fn a_usage_limit_card_is_named_usage_limit(cx: &mut gpui::TestAppContext) {
    let (_, cx) = drawn(cx, limited_session(i64::MAX / 2));
    let drawn = names(cx);
    assert!(drawn.iter().any(|name| name == "Usage limit"), "{drawn:?}");
}

#[gpui::test]
fn a_side_chat_on_a_synthetic_source_shows_the_unavailable_task_brief(
    cx: &mut gpui::TestAppContext,
) {
    let (_, cx) = drawn(
        cx,
        ended_session(serde_json::json!({"runId": "run-1", "state": "settled"})),
    );
    assert!(cx.debug_bounds("task-brief").is_none());
    cx.update(|window, cx| {
        let conversation = window
            .root::<Conversation>()
            .flatten()
            .expect("the conversation is the root");
        conversation.update(cx, |conversation, cx| conversation.show_brief(true, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("task-brief").is_some());
}

#[gpui::test]
fn copy_code_in_an_opened_helper_report_puts_the_code_on_the_clipboard(
    cx: &mut gpui::TestAppContext,
) {
    let session: HostSession = serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": false,
            "blocks": [
                {"role": "user", "id": "r1", "text": "report",
                    "turn": {"runId": "run-1", "state": "settled"},
                    "agentMessages": [
                        {"version": 1, "kind": "outcome", "status": "settled",
                            "from": "child-1", "to": "home-1",
                            "body": "Run this:\n\n```sh\npnpm test\n```"},
                    ]},
            ],
        },
    }))
    .expect("a reported host session");
    let (_live, cx) = drawn(cx, session);
    click(cx, "receipt:r1:child-1");
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    click(cx, "markdown-copy");
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some("pnpm test".to_owned())
    );
}

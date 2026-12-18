use super::*;
use minicode_app_client::rules::time::{format_clock, format_locale_date_time};

const NINE_AM: i64 = 1_793_955_600_000;
const WORKED_MS: i64 = 65_000;
const NEXT_MS: i64 = 120_000;

fn answered_then_asking() -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "running",
        "createdAt": 1, "updatedAt": 3, "runId": "run-2",
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": true,
            "blocks": [
                {"role": "user", "id": "u1", "text": "Plan the trip", "startedAt": NINE_AM,
                    "durationMs": WORKED_MS,
                    "turn": {"runId": "run-1", "state": "settled", "dispatchedAt": NINE_AM}},
                {"role": "assistant", "id": "b1", "text": "Booked the train."},
                {"role": "user", "id": "u2", "text": "And the hotel?",
                    "startedAt": NINE_AM + NEXT_MS,
                    "turn": {"runId": "run-2", "state": "running"}},
            ],
        },
    }))
    .expect("a session with a finished and a working turn")
}

fn feet(cx: &mut gpui::TestAppContext, home: HostSession) -> Vec<foot::Foot> {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| live.home = Some(home));
    live.read_with(cx, |live, _| {
        items(live, &None, None, None, None)
            .items
            .into_iter()
            .filter_map(|item| match item {
                Item::Foot(foot) => Some(foot),
                _ => None,
            })
            .collect()
    })
}

#[gpui::test]
fn each_sent_message_and_finished_reply_ends_with_copy_and_its_time_and_a_working_turn_has_none(
    cx: &mut gpui::TestAppContext,
) {
    let tz = jiff::tz::TimeZone::system();
    let dates = minicode_ui::dates::system_dates();
    let clock = |at: i64| {
        Some(format_clock(
            at,
            minibot_native::routines::CLOCK,
            &tz,
            &*dates,
        ))
    };
    let full = |at: i64| Some(format_locale_date_time(at, &tz, &*dates));
    assert_eq!(
        feet(cx, answered_then_asking()),
        [
            foot::Foot {
                turn: "user:u1".into(),
                kind: foot::FootKind::Sent,
                copy: true,
                time: clock(NINE_AM),
                full: full(NINE_AM),
            },
            foot::Foot {
                turn: "agent:u1".into(),
                kind: foot::FootKind::Reply,
                copy: true,
                time: clock(NINE_AM + WORKED_MS),
                full: None,
            },
            foot::Foot {
                turn: "user:u2".into(),
                kind: foot::FootKind::Sent,
                copy: true,
                time: clock(NINE_AM + NEXT_MS),
                full: full(NINE_AM + NEXT_MS),
            },
        ],
        "a reply's time is when its turn finished, and the working reply waits for its own"
    );
}

#[gpui::test]
fn outcome_steers_keep_the_recorded_batch_and_one_reply_footer(cx: &mut gpui::TestAppContext) {
    let report = |id: &str| {
        serde_json::json!({
            "role": "user", "id": id, "text": "Child finished",
            "agentMessages": [{"version": 1, "kind": "outcome", "status": "settled",
                "from": "worker", "to": "home-1", "body": "Child finished"}]
        })
    };
    let mut value = serde_json::to_value(answered_then_asking()).expect("synthetic session");
    value["session"]["blocks"]
        .as_array_mut()
        .expect("blocks")
        .splice(
            1..1,
            [
                serde_json::json!({"role": "assistant", "id": "p1", "text": "I checked the theme."}),
                report("outcome-1"),
                serde_json::json!({"role": "tool", "id": "call", "title": "Bash",
                    "kind": "execute", "status": "completed",
                    "preview": {"kind": "shell", "command": "pnpm test"}}),
                report("outcome-2"),
                report("outcome-3"),
            ],
        );
    let home: HostSession = serde_json::from_value(value).expect("a steered session");
    let replies = feet(cx, home.clone())
        .into_iter()
        .filter(|foot| foot.kind == foot::FootKind::Reply)
        .map(|foot| foot.turn)
        .collect::<Vec<_>>();
    assert_eq!(replies, ["agent:outcome-3"]);
    let (live, cx) = drawn(cx, home);
    let batch = live.read_with(cx, |live, _| {
        items(live, &None, None, None, None)
            .items
            .into_iter()
            .find_map(|item| match item {
                Item::Batch(batch) => Some(batch.id),
                _ => None,
            })
            .expect("the tool is a recorded batch")
    });
    assert!(cx.debug_bounds("agent:outcome-3-time").is_some());
    click(cx, format!("batch-{batch}").leak());
    assert!(cx.debug_bounds("step-call").is_some());
}

fn clipboard(cx: &mut gpui::VisualTestContext) -> Option<String> {
    cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
}

fn copy_state(cx: &mut gpui::VisualTestContext) -> Option<foot::CopyState> {
    cx.update(|window, cx| {
        window
            .root::<Conversation>()
            .flatten()
            .expect("drawn conversation")
            .read(cx)
            .copy_state
            .clone()
    })
}

#[gpui::test]
fn copy_under_a_message_and_under_a_reply_puts_their_own_words_on_the_clipboard(
    cx: &mut gpui::TestAppContext,
) {
    let (_, cx) = drawn(cx, answered_then_asking());
    assert!(cx.debug_bounds("user:u1-time").is_some());
    assert!(cx.debug_bounds("agent:u1-time").is_some());
    assert!(cx.debug_bounds("agent:u2-copy").is_none());
    click(cx, "user:u1-copy");
    assert_eq!(clipboard(cx).as_deref(), Some("Plan the trip"));
    assert_eq!(
        copy_state(cx),
        Some(foot::CopyState::Copied("user:u1".into()))
    );
    click(cx, "agent:u1-copy");
    assert_eq!(clipboard(cx).as_deref(), Some("Booked the train."));
    assert_eq!(
        copy_state(cx),
        Some(foot::CopyState::Copied("agent:u1".into()))
    );
    cx.executor()
        .advance_clock(minicode_ui::code_block::COPIED_FOR);
    cx.run_until_parked();
    assert_eq!(
        copy_state(cx),
        None,
        "Copied returns to Copy after a moment"
    );
}

#[gpui::test]
fn a_message_from_another_chat_offers_copy_message_not_copy_response(
    cx: &mut gpui::TestAppContext,
) {
    let home: HostSession = serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": false,
            "blocks": [
                {"role": "user", "id": "m1", "text": "<minicode>raw</minicode>",
                    "startedAt": NINE_AM,
                    "turn": {"runId": "run-1", "state": "settled", "dispatchedAt": NINE_AM},
                    "agentMessages": [{"version": 1, "kind": "task", "from": "other-1",
                        "to": "home-1", "body": "Check the build."}]},
            ],
        },
    }))
    .expect("a session holding a message another chat sent");
    let incoming = feet(cx, home)
        .into_iter()
        .find(|foot| foot.turn == "user:m1")
        .expect("the incoming message has a footer");
    assert_eq!(incoming.kind, foot::FootKind::Incoming);
    assert_eq!(foot::copy_label(false, incoming.kind), foot::COPY_MESSAGE);
    assert_eq!(
        foot::copy_label(false, foot::FootKind::Reply),
        foot::COPY_RESPONSE
    );
}

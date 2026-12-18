use minicode_protocol::automations::{AutomationRun, AutomationRunStatus};
use minicode_protocol::sessions::{HostSession, SessionsQueue};
use serde_json::json;

use super::delivery::{HOLD, REPORTS, Target, reports, runs, settled, target};
use super::targets::{run_now, until};
use crate::flow::agents::{reached, release};
use crate::flow::{Follower, command, idle, send, texts};

const THEN_USER: &str = "automations/run-session-then-user.jsonl";

async fn answered(t: &Target, session: &str, replies: usize) -> HostSession {
    let mut follower = Follower::new(&t.client, session).await;
    follower
        .until("the session answered", |value| {
            idle(value) && texts(value, "assistant").len() >= replies
        })
        .await
        .clone()
}

async fn later_in(t: &Target, r: &str) {
    let value = answered(t, r, 2).await;
    assert_eq!(texts(&value, "assistant"), ["Hello.", "Later."]);
}

async fn only_the_run_reached_the_target(t: &Target, run: &AutomationRun) {
    command::<SessionsQueue>(
        &t.client,
        "queue-target",
        json!({ "sessionId": t.session, "text": "Next", "followUp": "queue" }),
    )
    .await
    .unwrap();
    let mut follower = Follower::new(&t.client, &t.session).await;
    let value = follower
        .until("the target answered its own turn", |value| {
            idle(value)
                && texts(value, "user").iter().any(|text| text == "Next")
                && texts(value, "assistant").len() >= 2
        })
        .await
        .clone();
    let delivered = reports(&value);
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(
        (delivered[0].body.as_str(), delivered[0].interim),
        ("Hello.", false)
    );
    let history = runs(&t.client, "daily").await;
    assert_eq!(history.len(), 1, "{history:?}");
    assert_eq!(
        serde_json::to_value(&history[0]).unwrap(),
        serde_json::to_value(run).unwrap()
    );
    let automation = until(&t.client, "daily", |_| true).await;
    assert_eq!(automation.failed_in_a_row, 0);
    assert_eq!(automation.failure, None);
    assert_eq!(
        automation.last_run_status,
        Some(AutomationRunStatus::Succeeded)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn b24_a_user_turn_in_a_finished_run_session_reaches_no_target_and_no_run() {
    let t = target(&[THEN_USER, REPORTS], &[], false).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    let (_, run) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    answered(&t, &t.session, 1).await;
    let r = run.session_id.clone().unwrap();
    send(&t.client, "send-r", &r, "And later?").await.unwrap();
    later_in(&t, &r).await;
    only_the_run_reached_the_target(&t, &run).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn b24_a_user_turn_queued_while_the_run_works_reaches_no_target_and_no_run() {
    let t = target(
        &[THEN_USER, REPORTS],
        &[("MINICODE_TEST_PAUSE", HOLD)],
        false,
    )
    .await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    reached(&t.flow, HOLD);
    let r = runs(&t.client, "daily").await[0]
        .session_id
        .clone()
        .unwrap();
    command::<SessionsQueue>(
        &t.client,
        "queue-r",
        json!({ "sessionId": r, "text": "And later?", "followUp": "queue" }),
    )
    .await
    .unwrap();
    release(&t.flow, HOLD);
    later_in(&t, &r).await;
    let (_, run) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    answered(&t, &t.session, 1).await;
    only_the_run_reached_the_target(&t, &run).await;
}

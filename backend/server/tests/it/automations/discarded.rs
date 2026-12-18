use minicode_kernel::error::ErrorCode;
use minicode_protocol::automations::{
    AutomationIdParams, AutomationRunPath, AutomationRunStatus, AutomationsDelete,
};
use minicode_protocol::sessions::{AgentAction, Block};
use serde_json::json;

use super::delivery::{
    HELLO, REPORT, REPORTS, Target, alerts, children, fill_history, fire, followups, listed_until,
    runs, settled, target,
};
use super::targets::{definition, refused, run_now, until, upsert, write_stopped};
use crate::flow::{Follower, idle, send, texts};
use crate::support::logs::wait_in_folder;

const SEND_REFUSED: (&str, &str) = (
    "MINICODE_TEST_FAULT",
    "automations.run_session.send_refused",
);
const SEND_AND_DIRECT_REFUSED: (&str, &str) = (
    "MINICODE_TEST_FAULT",
    "automations.run_session.send_refused,automations.direct.refused",
);

async fn delete_automation(t: &Target, id: &str) {
    t.client
        .call::<AutomationsDelete>(AutomationIdParams {
            id: id.to_owned(),
            app: None,
        })
        .await
        .unwrap();
}

fn deletes_of(t: &Target, session: &str) -> Vec<String> {
    let queued = format!("delete-session:{session}");
    followups(&t.flow)
        .into_iter()
        .filter(|id| *id == queued)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn h1_a_refused_first_send_delivers_directly_and_the_discard_tells_the_target_nothing() {
    let t = target(&["automations/targeted-idle.jsonl"], &[SEND_REFUSED], false).await;
    fire(&t.client, "run-1", "daily").await;
    let (_, run) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    assert_eq!(run.path, Some(AutomationRunPath::Direct));
    assert_eq!(run.session_id.as_deref(), Some(t.session.as_str()));
    let mut follower = Follower::new(&t.client, &t.session).await;
    let value = follower.until("the routine's turn", idle).await;
    assert_eq!(texts(value, "assistant"), ["Hello."]);
    let received: Vec<_> = value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(user.agent_messages.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(received.len(), 1, "{received:?}");
    assert_eq!(received[0].len(), 1, "{received:?}");
    assert!(received[0][0].automation.is_some(), "{received:?}");
    assert_eq!(children(&t.client, &t.project, &t.session).await, 0);
    let list = alerts(&t.client, |_| true).await;
    assert!(
        list.iter()
            .all(|alert| !format!("{} {:?}", alert.title, alert.body).contains("deleted")),
        "{list:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn h1_a_refused_first_send_and_direct_delivery_never_make_the_target_a_run_session() {
    let mut t = target(&[], &[SEND_AND_DIRECT_REFUSED], false).await;
    fire(&t.client, "run-1", "daily").await;
    let (automation, first) = settled(&t.client, "daily", AutomationRunStatus::Failed).await;
    assert_eq!(first.path, None, "{first:?}");
    assert!(automation.failure.unwrap().undelivered);
    assert!(t.flow.fake.starts().is_empty());

    t.flow.daemon.stop();
    fill_history(&t.flow, "daily");
    t.flow.daemon.restart();
    t.client = t.flow.daemon.connect_desktop(None).await;
    fire(&t.client, "run-2", "daily").await;
    until(&t.client, "daily", |automation| {
        automation.last_run_at > Some(first.created_at + 100)
    })
    .await;
    assert!(
        runs(&t.client, "daily")
            .await
            .iter()
            .all(|run| run.id != first.id)
    );
    assert_eq!(deletes_of(&t, &t.session), Vec::<String>::new());
    let listed = listed_until(&t.client, &t.project, |_| true).await;
    assert!(listed.contains_key(&t.session), "trimming kept the target");

    delete_automation(&t, "daily").await;
    assert_eq!(deletes_of(&t, &t.session), Vec::<String>::new());
    let listed = listed_until(&t.client, &t.project, |_| true).await;
    assert!(listed.contains_key(&t.session), "deleting kept the target");
}

#[tokio::test(flavor = "multi_thread")]
async fn h1_the_follow_up_keeps_a_session_that_is_not_the_automations_run_session() {
    let mut t = target(&[HELLO, REPORT], &[], false).await;
    let ordinary = crate::flow::create(&t.client, "create-ordinary", &t.project).await;
    t.flow.daemon.stop();
    write_stopped(
        &t.flow,
        "INSERT INTO automation_runs (id, automation_id, created_at, status, session_id, run) \
         VALUES ('planted', 'daily', 1, 'succeeded', ?1, json_object('id', 'planted', \
         'automationId', 'daily', 'trigger', 'manual', 'scheduledFor', 1, 'createdAt', 1, \
         'status', 'succeeded', 'sessionId', ?1, 'path', 'runSession'))",
        &[&ordinary],
    );
    fill_history(&t.flow, "daily");
    t.flow.daemon.restart();
    t.client = t.flow.daemon.connect_desktop(None).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    wait_in_folder(
        &t.flow.daemon.data("logs"),
        "automations.followups",
        |record| record["outcome"] == "kept" && record["session"] == ordinary.as_str(),
    );
    assert_eq!(deletes_of(&t, &ordinary), Vec::<String>::new());
    let listed = listed_until(&t.client, &t.project, |_| true).await;
    assert!(listed.contains_key(&ordinary), "the ordinary session stays");
    assert!(listed.contains_key(&t.session), "the target stays");
}

#[tokio::test(flavor = "multi_thread")]
async fn m1_f5_deleting_an_automation_keeps_its_run_sessions_across_a_restart() {
    let mut t = target(&[HELLO, REPORT], &[], false).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    let (_, run) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    let r = run.session_id.unwrap();
    let mut follower = Follower::new(&t.client, &t.session).await;
    let reported = follower
        .until("the target took the report", |value| {
            idle(value) && texts(value, "assistant") == ["Done."]
        })
        .await
        .clone();
    let from = super::delivery::reports(&reported)
        .into_iter()
        .find_map(|message| message.automation.map(|_| message.from))
        .unwrap();
    assert_eq!(from, r, "the result message opens its run session");

    delete_automation(&t, "daily").await;
    assert_eq!(deletes_of(&t, &r), Vec::<String>::new());
    t.flow.daemon.stop();
    t.flow.daemon.restart();
    t.client = t.flow.daemon.connect_desktop(None).await;
    let listed = listed_until(&t.client, &t.project, |rows| rows.contains_key(&r)).await;
    assert_eq!(
        listed[&r].parent_session_id.as_deref(),
        Some(t.session.as_str())
    );
    let opened = Follower::new(&t.client, &r).await;
    assert_eq!(opened.value.session.id, r);
}

#[tokio::test(flavor = "multi_thread")]
async fn h1_s40_a_prompt_no_session_could_take_is_refused_at_save_with_the_limit_that_works() {
    let t = target(&[], &[], false).await;
    let session_limit = 256_000;
    let mut long = definition("long", "Long", "", &t.project.cwd, &t.session);
    long["prompt"] = json!("x".repeat(session_limit));
    let error = refused(upsert(&t.client, long.clone()).await);
    assert_eq!(error.code, ErrorCode::LimitExceeded, "{error:?}");
    let limit = error.limit.unwrap();
    assert_eq!(
        (limit.name.as_str(), limit.actual),
        ("max_automation_prompt", session_limit as u64)
    );
    assert!(limit.max < session_limit as u64, "{limit:?}");
    long["prompt"] = json!("x".repeat(limit.max as usize));
    upsert(&t.client, long).await.unwrap();

    let mut chat = definition("chat", "Chat", "", &t.project.cwd, "");
    chat.as_object_mut().unwrap().remove("targetSessionId");
    chat["prompt"] = json!("x".repeat(session_limit + 1));
    let error = refused(upsert(&t.client, chat.clone()).await);
    assert_eq!(
        error.limit.map(|limit| (limit.max, limit.actual)),
        Some((session_limit as u64, session_limit as u64 + 1))
    );
    chat["prompt"] = json!("x".repeat(session_limit));
    upsert(&t.client, chat).await.unwrap();
}

async fn answered(t: &Target, replies: usize) -> minicode_protocol::sessions::HostSession {
    let mut follower = Follower::new(&t.client, &t.session).await;
    follower
        .until("the target answered", |value| {
            idle(value) && texts(value, "assistant").len() == replies
        })
        .await
        .clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn m1_b22_a_new_automation_under_a_deleted_ones_id_leaves_the_old_run_sessions() {
    let mut t = target(&[HELLO, REPORT], &[], false).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    let (_, run) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    let r = run.session_id.unwrap();
    delete_automation(&t, "daily").await;
    let mut again = definition("daily", "Daily", "Say hello", &t.project.cwd, &t.session);
    again["fallbackModels"] = json!([]);
    upsert(&t.client, again).await.unwrap();
    t.flow.daemon.stop();
    t.flow.daemon.restart();
    t.client = t.flow.daemon.connect_desktop(None).await;
    let listed = listed_until(&t.client, &t.project, |_| true).await;
    assert_eq!(deletes_of(&t, &r), Vec::<String>::new());
    assert!(listed.contains_key(&r), "the old run session stays");
}

#[tokio::test(flavor = "multi_thread")]
async fn b18_a_run_session_trimmed_from_history_goes_without_telling_its_target() {
    let mut t = target(&[HELLO, REPORTS, HELLO, REPORTS], &[], false).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    let (_, first) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    let r = first.session_id.unwrap();
    answered(&t, 1).await;
    t.flow.daemon.stop();
    fill_history(&t.flow, "daily");
    t.flow.daemon.restart();
    t.client = t.flow.daemon.connect_desktop(None).await;
    run_now(&t.client, "run-2", "daily").await.unwrap();
    answered(&t, 2).await;
    listed_until(&t.client, &t.project, |rows| !rows.contains_key(&r)).await;
    send(&t.client, "send-next", &t.session, "Next")
        .await
        .unwrap();
    let value = answered(&t, 3).await;
    let told: Vec<_> = value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(user.agent_messages.clone()),
            _ => None,
        })
        .flatten()
        .filter(|message| message.action == Some(AgentAction::Delete))
        .collect();
    assert!(told.is_empty(), "{told:?}");
}

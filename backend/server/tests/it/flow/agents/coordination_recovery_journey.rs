use super::*;
use crate::support::fake::{Start, stdin};
use minicode_protocol::sessions::{SessionsUsageLimitUpdate, TurnQuotaReason, TurnState};

const CAPTAIN: &str = "coord-journey.captain";
const QUOTA: &str = "coord-journey.captain-quota";
const LIMITED: &str = "coord-journey.captain-limited";
const REVIEWER: &str = "coord-journey.reviewer";
const QUESTION: &str = "coord-journey.reviewer-question";
const TESTER: &str = "coord-journey.tester";
const REDIRECTED: &str = "coord-journey.tester-redirected";
const RESUMED: &str = "coord-journey.resumed";
const PAST_RESET_MS: i64 = 1_000_000_000_000;
const FINDING: &str = "The checkout omits its fixture directory.";
const REDIRECT: &str = "Switch to the empty checkout case.";
const ASK: &str = "Which revision contains the fixture?";
const ANSWER: &str = "Use revision two.";
const FOLLOWUP: &str = "Check the second revision.";
const LATE: &str = "The first review missed the generated fixture.";

fn harness(flow: &Flow, id: &str) -> Start {
    let marker = format!("session=\"{id}\"");
    flow.fake
        .starts()
        .into_iter()
        .rfind(|start| start.args.iter().any(|arg| arg.contains(&marker)))
        .expect("the session reached its fake-harness gate")
}

fn prompt_count(flow: &Flow, text: &str) -> usize {
    stdin(&flow.fake.log())
        .iter()
        .filter(|line| {
            line["type"] == "user"
                && line["message"]["content"][0]["text"]
                    .as_str()
                    .is_some_and(|prompt| prompt.contains(text))
        })
        .count()
}

fn reports(
    value: &HostSession,
) -> impl Iterator<Item = &minicode_protocol::sessions::AgentMessage> {
    value
        .session
        .blocks
        .iter()
        .flat_map(|block| match &**block {
            Block::User(user) => user.agent_messages.iter(),
            _ => [].iter(),
        })
}

#[tokio::test(flavor = "multi_thread")]
async fn two_workers_keep_their_attempts_through_captain_quota_and_restart() {
    let gates = [
        CAPTAIN, QUOTA, LIMITED, REVIEWER, QUESTION, TESTER, REDIRECTED, RESUMED,
    ]
    .join(",");
    let mut flow = Flow::with_fake(
        Fake::claude(&[
            "agents/coordination-journey-captain.jsonl",
            "agents/coordination-journey-reviewer.jsonl",
            "agents/coordination-journey-tester.jsonl",
            "agents/coordination-journey-resumed.jsonl",
        ])
        .with_catalog("claude/22-catalog.jsonl"),
        &[("MINICODE_TEST_PAUSE", &gates)],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "create-captain", &project).await;
    send(
        &client,
        "captain-start",
        &parent,
        "Coordinate the checkout review",
    )
    .await
    .unwrap();
    reached(&flow, CAPTAIN);
    let captain = harness(&flow, &parent);
    let reviewer_assignment = json!({"prompt":"Review the checkout", "name":"Reviewer"});
    let reviewer_receipt = cli_ok(
        &flow,
        &captain.env,
        "sessions.start",
        reviewer_assignment.clone(),
        Some("review"),
    )
    .await;
    let reviewer = reviewer_receipt["sessionId"].as_str().unwrap();
    reached(&flow, REVIEWER);
    let reviewer_harness = harness(&flow, reviewer);
    let tester_receipt = cli_ok(
        &flow,
        &captain.env,
        "sessions.start",
        json!({"prompt":"Run the checkout tests", "name":"Tester"}),
        Some("test"),
    )
    .await;
    let tester = tester_receipt["sessionId"].as_str().unwrap();
    assert_ne!(reviewer, tester);
    reached(&flow, TESTER);
    let mut review_feed = Follower::new(&client, reviewer).await;
    let mut test_feed = Follower::new(&client, tester).await;
    let mut parent_feed = Follower::new(&client, &parent).await;
    let first_review_run = review_feed.value.run_id.clone().unwrap();
    let test_run = test_feed.value.run_id.clone().unwrap();
    let captain_run = parent_feed.value.run_id.clone().unwrap();

    release(&flow, CAPTAIN);
    let finding = cli_ok(
        &flow,
        &reviewer_harness.env,
        "sessions.send",
        json!({"to":"parent","prompt":FINDING}),
        Some("finding"),
    )
    .await;
    assert_eq!(finding["sessionId"], parent);
    release(&flow, TESTER);
    let redirect = cli_ok(
        &flow,
        &captain.env,
        "sessions.send",
        json!({"sessionId":tester,"prompt":REDIRECT}),
        Some("redirect"),
    )
    .await;
    assert_eq!(redirect["steered"], true, "{redirect}");
    reached(&flow, REDIRECTED);
    assert_eq!(prompt_count(&flow, REDIRECT), 1);
    test_feed
        .until("redirect appears on the original tester run", |value| {
            value.run_id.as_deref() == Some(test_run.as_str())
                && reports(value).any(|message| {
                    message.request_id.as_deref() == Some("redirect") && message.body == REDIRECT
                })
        })
        .await;

    release(&flow, REVIEWER);
    let asked = cli_ok(
        &flow,
        &captain.env,
        "sessions.ask",
        json!({"sessionId":reviewer,"prompt":ASK}),
        Some("revision"),
    )
    .await;
    let question_id = &asked["questionId"];
    assert!(question_id.is_string(), "{asked}");
    let open = cli_ok(
        &flow,
        &captain.env,
        "sessions.get",
        json!({"sessionId":reviewer}),
        None,
    )
    .await;
    assert_eq!(
        open["coordination"]["openQuestions"][0]["questionId"],
        *question_id
    );
    assert_eq!(
        open["coordination"]["currentAssignment"]["requestId"],
        "review"
    );
    reached(&flow, QUESTION);
    assert_eq!(prompt_count(&flow, ASK), 1);
    let answer_input = json!({"questionId":question_id,"prompt":ANSWER});
    let answer = cli_ok(
        &flow,
        &reviewer_harness.env,
        "sessions.answer",
        answer_input.clone(),
        Some("revision-answer"),
    )
    .await;
    assert_eq!(answer["questionId"], *question_id);
    assert_eq!(answer["sessionId"], parent);
    assert_eq!(
        cli_ok(
            &flow,
            &reviewer_harness.env,
            "sessions.answer",
            answer_input,
            Some("revision-answer")
        )
        .await,
        answer
    );
    let closed = cli_ok(
        &flow,
        &captain.env,
        "sessions.get",
        json!({"sessionId":reviewer}),
        None,
    )
    .await;
    assert_eq!(closed["coordination"]["openQuestions"], json!([]));
    assert_eq!(
        closed["coordination"]["latestMaterialMessage"]["questionId"],
        *question_id
    );

    let followup_input = json!({"to":reviewer,"mode":"queue","prompt":FOLLOWUP});
    let followup = cli_ok(
        &flow,
        &captain.env,
        "sessions.send",
        followup_input.clone(),
        Some("review-revision-two"),
    )
    .await;
    review_feed
        .until("the follow-up waits outside the first review", |value| {
            value.run_id.as_deref() == Some(first_review_run.as_str())
                && value
                    .session
                    .queued_messages
                    .iter()
                    .any(|message| Some(message.id.as_str()) == followup["queueId"].as_str())
        })
        .await;
    reached(&flow, QUOTA);
    assert_eq!(prompt_count(&flow, FINDING), 1);
    assert_eq!(prompt_count(&flow, ANSWER), 1);
    release(&flow, QUOTA);
    let limited = parent_feed
        .until("the captain settles on its typed limit", |value| {
            idle(value) && value.session.usage_limit.is_some()
        })
        .await;
    let limited_turn = limited
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref().filter(|turn| turn.run_id == captain_run),
            _ => None,
        })
        .unwrap();
    assert_eq!(limited_turn.state, TurnState::Settled);
    let quota = limited_turn
        .quota
        .clone()
        .expect("the attempt recorded its own quota");
    assert_eq!(quota.reason, TurnQuotaReason::UsageLimit);
    assert_eq!(quota.resets_at, Some(PAST_RESET_MS));
    assert_eq!(quota.resume_at_reset, Some(false));
    assert!(
        !limited
            .session
            .usage_limit
            .as_ref()
            .unwrap()
            .resume_at_reset
    );

    let late = cli_ok(
        &flow,
        &reviewer_harness.env,
        "sessions.send",
        json!({"to":"parent","prompt":LATE}),
        Some("review-correction"),
    )
    .await;
    let late_delivery = late["deliveryId"].as_str().unwrap();
    release(&flow, QUESTION);
    release(&flow, REDIRECTED);
    let reviewed = review_feed
        .until(
            "reviewer completes both attempts while the captain is limited",
            |value| {
                idle(value)
                    && super::super::texts(value, "assistant")
                        .iter()
                        .any(|text| text == "Second revision checked.")
            },
        )
        .await;
    let second_review_run = reviewed.run_id.clone().unwrap();
    assert_ne!(second_review_run, first_review_run);
    test_feed
        .until("tester finishes the redirected work", |value| {
            idle(value)
                && super::super::texts(value, "assistant")
                    .iter()
                    .any(|text| text == "The empty checkout case passes.")
        })
        .await;
    let still_limited = Follower::new(&client, &parent).await;
    assert_eq!(
        still_limited.value.run_id.as_deref(),
        Some(captain_run.as_str())
    );
    assert!(
        !reports(&still_limited.value)
            .any(|message| message.delivery_id.as_deref() == Some(late_delivery))
    );
    assert_eq!(flow.fake.starts().len(), 3);

    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect_desktop(None).await;
    let mut parent_feed = Follower::new(&client, &parent).await;
    assert_eq!(
        parent_feed
            .value
            .session
            .usage_limit
            .as_ref()
            .and_then(|limit| limit.resets_at),
        Some(PAST_RESET_MS)
    );
    command::<SessionsUsageLimitUpdate>(
        &client,
        "arm-after-restart",
        json!({"sessionId":parent, "resumeAtReset":true}),
    )
    .await
    .unwrap();
    reached(&flow, RESUMED);
    let resumed = harness(&flow, &parent);
    assert_ne!(resumed.pid, captain.pid);
    let recovered = parent_feed
        .until(
            "the restarted captain takes the backlogged reports",
            |value| {
                value.status == SessionStatus::Running
                    && reports(value)
                        .any(|message| message.delivery_id.as_deref() == Some(late_delivery))
            },
        )
        .await;
    let recovered_run = recovered.run_id.clone().unwrap();
    assert_ne!(recovered_run, captain_run);
    assert_eq!(recovered.session.usage_limit, None);
    let grouped = agent_blocks(recovered)
        .into_iter()
        .find(|block| {
            block
                .agent_messages
                .iter()
                .any(|message| message.delivery_id.as_deref() == Some(late_delivery))
        })
        .expect("the resumed run received the correction");
    let correction = grouped
        .agent_messages
        .iter()
        .find(|message| message.delivery_id.as_deref() == Some(late_delivery))
        .unwrap();
    assert_eq!(
        correction.attempt_id.as_deref(),
        Some(first_review_run.as_str())
    );
    assert_eq!(
        correction.newer_attempt_id.as_deref(),
        Some(second_review_run.as_str())
    );
    assert_eq!(correction.newer_attempt_state, Some(TurnState::Settled));
    for (worker, request) in [(reviewer, "review-revision-two"), (tester, "test")] {
        assert!(
            grouped
                .agent_messages
                .iter()
                .any(|message| message.from == worker
                    && message.kind == AgentMessageKind::Outcome
                    && message.request_id.as_deref() == Some(request)),
            "the resumed report group lacks {request}: {:?}",
            grouped.agent_messages
        );
    }

    let current = cli_ok(
        &flow,
        &resumed.env,
        "sessions.get",
        json!({"sessionId":reviewer}),
        None,
    )
    .await;
    assert_eq!(
        current["coordination"]["latestAttempt"]["runId"],
        second_review_run
    );
    assert_eq!(
        current["coordination"]["previousResult"]["result"]["requestId"],
        "review-revision-two"
    );
    assert_eq!(
        current["coordination"]["previousResult"]["deliveryState"],
        "harnessAccepted"
    );
    assert_eq!(
        current["coordination"]["previousResult"]["observingRunId"],
        recovered_run
    );
    assert_eq!(
        cli_ok(
            &flow,
            &resumed.env,
            "sessions.start",
            reviewer_assignment,
            Some("review")
        )
        .await,
        reviewer_receipt
    );
    assert_eq!(
        cli_ok(
            &flow,
            &resumed.env,
            "sessions.send",
            followup_input,
            Some("review-revision-two")
        )
        .await,
        followup
    );

    release(&flow, RESUMED);
    let finished = parent_feed
        .until("the recovered captain settles", |value| {
            idle(value)
                && super::super::texts(value, "assistant")
                    .iter()
                    .any(|text| text == "The resumed captain reconciled both workers.")
        })
        .await;
    assert_eq!(
        reports(finished)
            .filter(|message| message.delivery_id.as_deref() == Some(late_delivery))
            .count(),
        1
    );
    assert_eq!(prompt_count(&flow, FOLLOWUP), 1);
    assert_eq!(prompt_count(&flow, LATE), 1);
    assert_eq!(prompt_count(&flow, "Continue from where you left off."), 1);
    assert_eq!(flow.fake.starts().len(), 4);
    flow.daemon.stop();
}

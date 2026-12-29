use super::*;

#[tokio::test]
async fn agent_end_without_retry_settles_after_the_stats() {
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("agent-end"), config()).await;
    assert_eq!(
        run.submit(input("Explain this code", config())).await,
        Admission::Accepted
    );
    let signals = run.settled(1).await;
    assert_eq!(outcomes(&signals), [&completed()]);
    assert_eq!(text(&signals), "Hello there");
    assert!(events(&signals).contains(&&HarnessEvent::Context {
        used: Some(1500),
        window: Some(200_000)
    }));
    assert_eq!(
        events(&signals)
            .iter()
            .filter(|e| matches!(e, HarnessEvent::MessageCompleted))
            .count(),
        1
    );
    assert_eq!(
        events(&signals)
            .iter()
            .filter(|e| matches!(e, HarnessEvent::ReasoningCompleted))
            .count(),
        1
    );
    assert!(events(&signals).iter().any(|event| matches!(
        event,
        HarnessEvent::TurnMetrics(metrics) if metrics.cache_read_tokens == Some(50)
    )));
    assert!(events(&signals).iter().any(|event| matches!(
        event,
        HarnessEvent::ReasoningDelta { text } if text == "Reading"
    )));
    run.close().await;
}

#[tokio::test]
async fn agent_settled_settles_only_once_pi_is_idle() {
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("settled-busy"), config()).await;
    assert_eq!(
        run.submit(input("first", config())).await,
        Admission::Accepted
    );
    run.until("the first answer", |signals| {
        text(signals) == "first answer"
    })
    .await;
    let steer = SteerInput {
        text: "also this".into(),
        attachments: Vec::new(),
    };
    assert_eq!(run.session.steer(steer).await, Ok(Admission::Accepted));
    let signals = run.settled(1).await;
    assert_eq!(text(&signals), "first answersteered answer");
    assert_eq!(outcomes(&signals), [&completed()]);
    run.close().await;
}

#[tokio::test]
async fn agent_settled_on_an_idle_pi_settles() {
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("settled-idle"), config()).await;
    assert_eq!(run.submit(input("go", config())).await, Admission::Accepted);
    let signals = run.settled(1).await;
    assert_eq!(outcomes(&signals), [&completed()]);
    run.close().await;
}

#[tokio::test]
async fn a_handled_prompt_finishes_after_idle_proof() {
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("handled"), config()).await;
    assert_eq!(
        run.submit(input("/some-command", config())).await,
        Admission::Accepted
    );
    let signals = run.settled(1).await;
    assert_eq!(outcomes(&signals), [&completed()]);
    let completions = events(&signals)
        .iter()
        .filter(|event| matches!(event, HarnessEvent::MessageCompleted))
        .count();
    assert_eq!(completions, 0, "no assistant message opened");
    run.close().await;
}

#[tokio::test]
async fn a_turn_held_by_compaction_settles_when_it_ends() {
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("compaction-holds"), config()).await;
    assert_eq!(run.submit(input("go", config())).await, Admission::Accepted);
    let signals = run.settled(1).await;
    assert_eq!(outcomes(&signals), [&completed()]);
    assert!(statuses(&signals).contains(&"Compacting context…"));
    run.close().await;
}

#[tokio::test]
async fn a_retried_failure_completes_and_shows_the_retry() {
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("retry"), config()).await;
    assert_eq!(run.submit(input("go", config())).await, Admission::Accepted);
    let signals = run.settled(1).await;
    assert_eq!(outcomes(&signals), [&completed()]);
    assert_eq!(text(&signals), "recovered");
    assert!(statuses(&signals).contains(&"Retrying (1/3)…"));
    run.close().await;
}

#[tokio::test]
async fn a_failed_assistant_message_fails_the_turn() {
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("failed"), config()).await;
    assert_eq!(run.submit(input("go", config())).await, Admission::Accepted);
    let signals = run.settled(1).await;
    assert_eq!(
        outcomes(&signals),
        [&TurnOutcome::Failed {
            message: "Authentication required for provider openai-codex".into(),
            auth_required: true,
            unavailable: None,
        }]
    );
    run.close().await;
}

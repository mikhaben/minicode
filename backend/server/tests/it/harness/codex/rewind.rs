use super::*;

#[tokio::test]
async fn rewind_reverts_before_the_named_turn() {
    let run = run(Setup::slot("19-rewind", Slot::Rewind)).await;
    assert_eq!(
        sent(&run.log, "thread/revert"),
        [json!({"threadId": THREAD, "beforeTurnId": "turn_1"})]
    );
    assert!(sent(&run.log, "thread/turns/list").is_empty());
}

async fn after_one_turn(lab: &Lab, scenario: &str) -> Direct {
    let fixture = lab.fixture("turn", &scenario_path(scenario), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    direct.turn(prompt("edit me")).await;
    direct
}

#[tokio::test]
async fn rewind_lists_turns_when_none_is_named() {
    let lab = Lab::new();
    let direct = after_one_turn(&lab, "19-rewind-listed").await;
    let rewound = direct
        .session
        .control(SessionControl::Rewind {
            provider_turn_id: None,
        })
        .await;
    assert_eq!(rewound, Ok(ControlOutcome::Rewound { resume: None }));
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert_eq!(
        sent(&log, "thread/revert"),
        [json!({"threadId": THREAD, "beforeTurnId": "turn_1"})]
    );
}

#[tokio::test]
async fn rewind_without_a_user_turn_is_rejected() {
    let lab = Lab::new();
    let direct = after_one_turn(&lab, "19-rewind-no-user-turn").await;
    let rewound = direct
        .session
        .control(SessionControl::Rewind {
            provider_turn_id: None,
        })
        .await;
    assert_eq!(
        rewound,
        Err(HarnessError::Protocol {
            message: "Codex did not expose a user turn id to edit".into()
        })
    );
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert!(sent(&log, "thread/revert").is_empty(), "{log:?}");
}

#[tokio::test]
async fn an_unanswered_revert_is_uncertain() {
    let lab = Lab::new();
    let direct = after_one_turn(&lab, "19-rewind-uncertain").await;
    let rewound = direct
        .session
        .control(SessionControl::Rewind {
            provider_turn_id: Some("turn_1".into()),
        })
        .await;
    assert!(
        matches!(&rewound, Ok(ControlOutcome::RewindUncertain { reason }) if reason.contains("thread/revert")),
        "{rewound:?}"
    );
    direct.close().await;
}

use super::*;

fn task_tool(id: &str, tool: &str, input: Value, result: &str, conversation: &str) -> [String; 2] {
    [
        json!({"emit": {"type": "assistant", "session_id": conversation, "message": {
            "id": format!("msg_{id}"), "role": "assistant",
            "content": [{"type": "tool_use", "id": id, "name": tool, "input": input}],
        }}})
        .to_string(),
        json!({"emit": {"type": "user", "session_id": conversation, "message": {
            "role": "user",
            "content": [{"type": "tool_result", "tool_use_id": id, "content": result}],
        }}})
        .to_string(),
    ]
}

#[tokio::test]
async fn task_tools_build_one_list_that_survives_a_respawn() {
    let lab = Lab::new();
    let mut first = turn_on(
        SESSION_ID,
        [
            task_tool(
                "toolu_c1",
                "TaskCreate",
                json!({"subject": "Write tests", "description": "Cover the parser"}),
                "Task #1 created successfully: Write tests",
                SESSION_ID,
            ),
            task_tool(
                "toolu_c2",
                "TaskCreate",
                json!({"subject": "Ship it"}),
                "Task #2 created successfully: Ship it",
                SESSION_ID,
            ),
            task_tool(
                "toolu_u1",
                "TaskUpdate",
                json!({"taskId": "1", "status": "in_progress"}),
                "Updated task #1 status",
                SESSION_ID,
            ),
        ]
        .concat(),
    );
    let mut second = vec![format!(
        r#"{{"expect_args_contain": ["--resume", "{SESSION_ID}"]}}"#
    )];
    second.extend(turn_on(
        SESSION_ID,
        task_tool(
            "toolu_u2",
            "TaskUpdate",
            json!({"taskId": 1, "status": "completed"}),
            "Updated task #1 status",
            SESSION_ID,
        )
        .to_vec(),
    ));
    first.extend(live_control(
        "mc_2",
        json!({"subtype":"set_permission_mode","mode":"default"}),
        true,
    ));
    first.extend(second[3..].iter().cloned());
    let dir = lab.scenarios("tasks", &[first, second]);
    let mut fixture = lab.fixture("turn", &dir, &fake_harness(), Start::Fresh);
    let edits = TurnConfig {
        runtime_mode: RuntimeMode::AutoAcceptEdits,
        ..model_config()
    };
    fixture.request.config = edits.clone();
    let mut direct = Direct::open(fixture.request).await;
    let supervised = model_config();
    let opus = TurnConfig {
        model: Some("claude-opus-5".into()),
        ..model_config()
    };
    for (n, config) in [edits, supervised, opus].into_iter().enumerate() {
        let turn = turn_with(&format!("turn {n}"), config);
        assert_eq!(direct.session.submit(turn).await, Admission::Accepted);
        direct
            .until(|signals| settled(signals).len() == n + 1)
            .await;
    }
    let signals = direct.until(|signals| settled(signals).len() == 3).await;
    direct.close().await;
    let lists = task_lists(&signals);
    let conversation = Some(SESSION_ID);
    assert_eq!(
        lists.first(),
        Some(&(
            conversation,
            vec![("1", "Write tests", TaskStatus::Pending)]
        ))
    );
    assert_eq!(
        lists.last(),
        Some(&(
            conversation,
            vec![
                ("1", "Write tests", TaskStatus::Completed),
                ("2", "Ship it", TaskStatus::Pending),
            ]
        ))
    );
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert_eq!(started(&log).len(), 2, "{log:?}");
}

#[tokio::test]
async fn a_reopened_conversation_reseeds_its_own_tasks() {
    let lab = Lab::new();
    let mut lines = vec![format!(
        r#"{{"expect_args_contain": ["--resume", "{RESUME_ID}"]}}"#
    )];
    lines.extend(turn_on(
        RESUME_ID,
        [
            task_tool(
                "toolu_u1",
                "TaskUpdate",
                json!({"taskId": "1", "status": "completed"}),
                "Updated task #1 status",
                RESUME_ID,
            ),
            task_tool(
                "toolu_c3",
                "TaskCreate",
                json!({"subject": "Tag release"}),
                "Task #3 created successfully: Tag release",
                RESUME_ID,
            ),
        ]
        .concat(),
    ));
    let scenario = lab.scenario("reseed", &lines);
    let conversation = Some(RESUME_ID);
    for (restored, expected) in [
        (
            RESUME_ID,
            vec![
                (
                    conversation,
                    vec![
                        ("1", "Write tests", TaskStatus::Completed),
                        ("2", "Ship it", TaskStatus::Pending),
                    ],
                ),
                (
                    conversation,
                    vec![
                        ("1", "Write tests", TaskStatus::Completed),
                        ("2", "Ship it", TaskStatus::Pending),
                        ("3", "Tag release", TaskStatus::Pending),
                    ],
                ),
            ],
        ),
        (
            SESSION_ID,
            vec![(
                conversation,
                vec![("3", "Tag release", TaskStatus::Pending)],
            )],
        ),
    ] {
        let mut fixture = lab.fixture("turn", &scenario, &fake_harness(), Start::Resume);
        fixture.request.restore = Some(restored_tasks(restored));
        let mut direct = Direct::open(fixture.request).await;
        assert_eq!(
            direct.session.submit(prompt("go on")).await,
            Admission::Accepted
        );
        let signals = direct.until(|signals| settled(signals).len() == 1).await;
        direct.close().await;
        assert_eq!(task_lists(&signals), expected, "restored from {restored}");
    }
}

#[tokio::test]
async fn a_different_conversation_starts_a_clean_task_map() {
    let lab = Lab::new();
    let next = "33333333-3333-4333-8333-333333333333";
    let mut body = task_tool(
        "toolu_c1",
        "TaskCreate",
        json!({"subject": "Write tests"}),
        "Task #1 created successfully: Write tests",
        SESSION_ID,
    )
    .to_vec();
    body.extend(task_tool(
        "toolu_u1",
        "TaskUpdate",
        json!({"taskId": "1", "status": "completed"}),
        "Updated task #1 status",
        next,
    ));
    body.extend(task_tool(
        "toolu_c2",
        "TaskCreate",
        json!({"subject": "Fresh task"}),
        "Task #1 created successfully: Fresh task",
        next,
    ));
    let mut lines = opening_on(SESSION_ID);
    lines.extend(body);
    lines.extend([
        json!({"emit": {"type": "result", "subtype": "success", "is_error": false, "session_id": next}})
            .to_string(),
        idle_on(next),
    ]);
    let scenario = lab.scenario("rebound", &lines);
    let fixture = lab.fixture("turn", &scenario, &fake_harness(), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("go")).await,
        Admission::Accepted
    );
    let signals = direct.until(|signals| settled(signals).len() == 1).await;
    direct.close().await;
    assert_eq!(
        task_lists(&signals),
        [
            (
                Some(SESSION_ID),
                vec![("1", "Write tests", TaskStatus::Pending)]
            ),
            (Some(next), vec![("1", "Fresh task", TaskStatus::Pending)]),
        ]
    );
}

#[tokio::test]
async fn a_lost_conversation_drops_its_tasks() {
    let lab = Lab::new();
    let mut lines = vec![format!(
        r#"{{"expect_args_contain": ["--session-id", "{RESUME_ID}"]}}"#
    )];
    lines.extend(turn_on(
        RESUME_ID,
        task_tool(
            "toolu_u1",
            "TaskUpdate",
            json!({"taskId": "1", "status": "completed"}),
            "Updated task #1 status",
            RESUME_ID,
        )
        .to_vec(),
    ));
    let scenario = lab.scenario("lost-tasks", &lines);
    let mut fixture = lab.fixture(
        "turn",
        &scenario,
        &missing_transcript_cli(&lab),
        Start::Resume,
    );
    fixture.request.restore = Some(restored_tasks(RESUME_ID));
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("go")).await,
        Admission::Accepted
    );
    let signals = direct.until(|signals| settled(signals).len() == 1).await;
    direct.close().await;
    assert_eq!(task_lists(&signals), []);
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
}

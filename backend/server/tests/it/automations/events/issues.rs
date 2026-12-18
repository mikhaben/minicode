use super::*;

const HELD: &str = "automations.run_turn";

fn hold_file(flow: &Flow, kind: &str) -> PathBuf {
    flow.daemon
        .sandbox()
        .root()
        .join("pause")
        .join(format!("{HELD}.{kind}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn ten_issues_run_three_at_a_time_and_the_rest_wait_their_turn() {
    let rig = Rig::start(
        &["automations/any-turn-held.jsonl"; 10],
        &Answers::default(),
        &[("MINICODE_TEST_PAUSE", HELD)],
    )
    .await;
    let project = rig.flow.open_project(&rig.client).await;
    upsert(&rig.client, on_issues("triage", &project.cwd)).await;
    rig.set_scope(scope_value(&[project.cwd.as_str()], false, false))
        .await;
    rig.rounds(2, Some("triage")).await;

    rig.answer(&Answers {
        everything: numbered(1..=10),
        ..Answers::default()
    });
    let held = rig
        .until("triage", |runs| {
            runs.len() == 10
                && count(runs, AutomationRunStatus::Running) == 3
                && count(runs, AutomationRunStatus::Waiting) == 7
        })
        .await;
    wait_for(&hold_file(&rig.flow, "reached"), true).await;
    for run in &held {
        assert_eq!(
            run.session_id.is_some(),
            run.status == AutomationRunStatus::Running
        );
    }
    rig.rounds(3, None).await;
    let again = runs(&rig.client, "triage").await;
    assert_eq!(again.len(), 10, "{again:?}");
    assert_eq!(count(&again, AutomationRunStatus::Running), 3, "{again:?}");
    assert_eq!(rig.flow.fake.starts().len(), 3);

    std::fs::write(hold_file(&rig.flow, "release"), b"").unwrap();
    let done = rig
        .until("triage", |runs| {
            count(runs, AutomationRunStatus::Succeeded) == 10
        })
        .await;
    let mut numbers: Vec<u64> = done.iter().map(issue_number).collect();
    numbers.sort_unstable();
    assert_eq!(numbers, (1..=10).collect::<Vec<u64>>());
    assert_eq!(rig.flow.fake.starts().len(), 10);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_resumes_the_backlog_with_the_limit_held() {
    let mut rig = Rig::start(
        &["automations/any-turn-held.jsonl"; 6],
        &Answers::default(),
        &[("MINICODE_TEST_PAUSE", HELD)],
    )
    .await;
    let project = rig.flow.open_project(&rig.client).await;
    upsert(&rig.client, on_issues("triage", &project.cwd)).await;
    rig.set_scope(scope_value(&[project.cwd.as_str()], false, false))
        .await;
    rig.rounds(2, Some("triage")).await;
    rig.answer(&Answers {
        everything: numbered(1..=10),
        ..Answers::default()
    });
    rig.until("triage", |runs| {
        runs.len() == 10 && count(runs, AutomationRunStatus::Running) == 3
    })
    .await;
    wait_for(&hold_file(&rig.flow, "reached"), true).await;

    rig.flow.daemon.stop();
    rig.flow.daemon.restart();
    rig.client = rig.flow.daemon.connect_desktop(None).await;
    let resumed = rig
        .until("triage", |runs| {
            count(runs, AutomationRunStatus::Interrupted) == 3
                && count(runs, AutomationRunStatus::Running) == 3
                && count(runs, AutomationRunStatus::Waiting) == 4
        })
        .await;
    assert_eq!(resumed.len(), 10, "{resumed:?}");
    std::fs::write(hold_file(&rig.flow, "release"), b"").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn e1_archiving_a_target_ends_its_queued_event_runs() {
    let mut rig = Rig::start(
        &[
            "automations/targeted-restart.jsonl",
            "automations/any-turn.jsonl",
        ],
        &Answers::default(),
        &[super::super::targets::DIRECT],
    )
    .await;
    let project = rig.flow.open_project(&rig.client).await;
    let target = create(&rig.client, "create-1", &project).await;
    let mut definition = on_issues("triage", &project.cwd);
    definition["targetSessionId"] = json!(target);
    upsert(&rig.client, definition).await;
    rig.rounds(2, Some("triage")).await;
    let mut follower = Follower::new(&rig.client, &target).await;
    send(&rig.client, "send-1", &target, "First").await.unwrap();
    follower
        .until("the first turn runs", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    rig.answer(&Answers {
        everything: numbered(1..=4),
        ..Answers::default()
    });
    rig.until("triage", |runs| {
        runs.len() == 4 && count(runs, AutomationRunStatus::Waiting) == 1
    })
    .await;
    follower
        .until("three messages wait in the queue", |value| {
            value.session.queued_messages.len() == 3
        })
        .await;
    command::<SessionsCancel>(&rig.client, "stop-1", json!({ "sessionId": target }))
        .await
        .unwrap();
    follower
        .until("the stop paused the queue", |value| {
            value.status != SessionStatus::Running
                && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    drop(follower);
    rig.client
        .request(RawRequest {
            method: "sessions.update".to_owned(),
            params: json!({ "projectId": project.id, "sessionId": target, "archived": true }),
            command_id: Some(minicode_kernel::CommandId("archive-1".to_owned())),
            env: None,
        })
        .await
        .unwrap();
    rig.flow.daemon.stop();
    rig.flow.daemon.restart();
    rig.client = rig.flow.daemon.connect_desktop(None).await;

    let ended = rig
        .until("triage", |runs| {
            count(runs, AutomationRunStatus::Cancelled) == 4
        })
        .await;
    assert_eq!(count(&ended, AutomationRunStatus::Running), 0, "{ended:?}");
    assert!(summary(&rig.client, &project, &target).await.archived);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_label_filter_starts_one_run_for_the_one_item_it_passes() {
    let rig = Rig::start(&["automations/any-turn.jsonl"], &Answers::default(), &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    let mut definition = on_issues("triage", &project.cwd);
    definition["triggers"][0]["labels"] = json!(["bug"]);
    upsert(&rig.client, definition).await;
    rig.rounds(3, Some("triage")).await;
    rig.answer(&Answers {
        everything: numbered(1..=2),
        bugs: vec![1],
        ..Answers::default()
    });
    let fired = rig.until("triage", |runs| runs.len() == 1).await;
    assert_eq!(issue_number(&fired[0]), 1, "{fired:?}");
    rig.rounds(3, None).await;
    assert_eq!(runs(&rig.client, "triage").await.len(), 1);
}

async fn inbox_numbers(snapshot: &InboxSnapshot) -> Vec<u64> {
    snapshot.items.iter().map(|item| item.item.number).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_trigger_outside_the_scope_fires_and_the_inbox_keeps_its_scope() {
    let rig = Rig::start(&["automations/any-turn.jsonl"], &Answers::default(), &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    upsert(&rig.client, on_issues("triage", &project.cwd)).await;
    let elsewhere = rig.flow.daemon.sandbox().root().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    rig.set_scope(scope_value(&[elsewhere.to_str().unwrap()], false, false))
        .await;
    rig.rounds(3, Some("triage")).await;
    rig.answer(&Answers {
        everything: numbered(1..=1),
        ..Answers::default()
    });
    rig.until("triage", |runs| runs.len() == 1).await;
    rig.rounds(2, None).await;
    let mut inbox = rig
        .client
        .subscribe::<InboxTopic>(InboxTopicParams {})
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = inbox.next().await else {
        panic!("the inbox topic opened with something else than a snapshot");
    };
    assert_eq!(inbox_numbers(&data).await, Vec::<u64>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_minibot_trigger_fires_with_no_minicode_project() {
    let rig = Rig::start(&["automations/any-turn.jsonl"], &Answers::default(), &[]).await;
    let bot = rig.flow.daemon.connect_app(AppId::new("minibot")).await;
    let project = rig.flow.open_project(&bot).await;
    upsert(&bot, on_issues("triage", &project.cwd)).await;
    rig.set_scope(scope_value(&[], false, false)).await;
    let deadline = rig.lists() + 2;
    while rig.lists() < deadline {
        rig.poke().await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    rig.answer(&Answers {
        everything: numbered(1..=1),
        ..Answers::default()
    });
    let fired = rig.until_as(&bot, "triage", |runs| runs.len() == 1).await;
    assert_eq!(issue_number(&fired[0]), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_trigger_list_leaves_the_inbox_its_items_and_is_logged() {
    let answers = Answers {
        open: vec![(5, OLD.to_owned())],
        ..Answers::default()
    };
    let rig = Rig::start(&[], &answers, &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    upsert(&rig.client, on_issues("triage", &project.cwd)).await;
    rig.set_scope(scope_value(&[project.cwd.as_str()], false, true))
        .await;
    let mut inbox = rig
        .client
        .subscribe::<InboxTopic>(InboxTopicParams {})
        .await
        .unwrap();
    loop {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = inbox.next().await else {
            panic!("the inbox topic ended");
        };
        if inbox_numbers(&data).await == [5] {
            break;
        }
    }
    let mut failing = answers.clone();
    failing.everything_fails = true;
    rig.answer(&failing);
    let logs = rig.flow.daemon.data("logs");
    let deadline = Timestamp::now().as_second() + WAIT_SECONDS;
    while !of(&read_folder(&logs), LISTED)
        .iter()
        .any(|record| record["failed_forges"] == 1)
    {
        assert!(
            Timestamp::now().as_second() < deadline,
            "no failed list logged"
        );
        rig.poke().await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let mut inbox = rig
        .client
        .subscribe::<InboxTopic>(InboxTopicParams {})
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = inbox.next().await else {
        panic!("the inbox topic opened with something else than a snapshot");
    };
    assert_eq!(inbox_numbers(&data).await, [5]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stored_event_is_offered_after_a_restart() {
    let mut rig = Rig::start(&["automations/any-turn.jsonl"], &Answers::default(), &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    upsert(&rig.client, on_issues("triage", &project.cwd)).await;
    rig.flow.daemon.stop();
    {
        let db = rusqlite::Connection::open(rig.flow.daemon.data("db/host.db")).unwrap();
        let payload = json!({
            "provider": "github", "kind": "issue", "number": 9, "title": "Issue 9",
            "url": "https://github.com/acme/app/issues/9", "state": "open",
            "updatedAt": OLD, "createdAt": OLD, "labels": [], "assignees": [], "draft": false,
            "repo": "acme/app", "projectPath": project.cwd,
        });
        db.execute(
            "INSERT INTO inbox_pending_events \
             (key, source, event_key, payload_json, created_at, event) \
             VALUES ('inbox/event/github:issue:acme/app:9', 'github', \
             'github:issue:acme/app:9', ?1, 1, 'issue_opened')",
            [payload.to_string()],
        )
        .unwrap();
    }
    rig.flow.daemon.restart();
    rig.client = rig.flow.daemon.connect_desktop(None).await;
    let fired = rig.until("triage", |runs| runs.len() == 1).await;
    assert_eq!(issue_number(&fired[0]), 9);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_item_of_the_display_scope_still_banners() {
    let rig = Rig::start(&[], &Answers::default(), &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    rig.set_scope(scope_value(&[project.cwd.as_str()], false, false))
        .await;
    let mut banners = rig
        .client
        .subscribe::<NotificationsTopic>(NotificationsTopicParams { app: None })
        .await
        .unwrap();
    let inbox_banner = |list: &[Notification]| {
        list.iter()
            .any(|notification| notification.kind == NotificationKind::Inbox)
    };
    let snapshot = banners.next().await;
    if let Step::Snapshot { data, .. } = &snapshot {
        assert!(!inbox_banner(data), "{data:?}");
    }
    let listed = rig.flow.daemon.data("logs");
    let deadline = Timestamp::now().as_second() + WAIT_SECONDS;
    while !of(&read_folder(&listed), "inbox.poll.completed")
        .iter()
        .any(|record| record["failed_forges"] == 0)
    {
        assert!(Timestamp::now().as_second() < deadline, "no list completed");
        rig.poke().await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    rig.answer(&Answers {
        everything: numbered(1..=1),
        ..Answers::default()
    });
    rig.client
        .call::<minicode_protocol::inbox::InboxListGet>(minicode_protocol::inbox::InboxListParams {
            projects: vec![minicode_protocol::inbox::InboxProject {
                path: project.cwd.clone(),
            }],
            query: minicode_protocol::inbox::InboxQuery {
                assigned_to_me: false,
                state: minicode_protocol::inbox::StateFilter::All,
                search: String::new(),
                review_requested: false,
            },
            force: Some(true),
            cursors: Default::default(),
        })
        .await
        .unwrap();
    loop {
        rig.poke().await;
        match banners.next_or_quiet().await {
            Some(Step::Snapshot { data, .. } | Step::Event { data, .. }) if inbox_banner(&data) => {
                break;
            }
            None | Some(Step::Snapshot { .. } | Step::Event { .. }) => {}
            Some(other) => panic!("the notifications ended with {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_event_prompt_without_room_for_the_items_text_is_refused_at_save() {
    let rig = Rig::start(&[], &Answers::default(), &[]).await;
    let project = rig.flow.open_project(&rig.client).await;
    let mut definition = on_issues("triage", &project.cwd);
    definition["prompt"] = json!("x".repeat(246_001));
    let refused = rig
        .client
        .request(RawRequest {
            method: AutomationsUpsert::NAME.to_owned(),
            params: json!({ "automation": definition }),
            command_id: None,
            env: None,
        })
        .await
        .unwrap_err();
    let refused = format!("{refused:?}");
    assert!(
        refused.contains("max_automation_prompt=246000, asked for 246001"),
        "{refused}"
    );
    definition["prompt"] = json!("x".repeat(246_000));
    upsert(&rig.client, definition).await;
}

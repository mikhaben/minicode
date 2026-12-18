use super::*;

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

async fn send(client: &Client, id: &str, session: &str, text: &str) -> Result<u64, CallError> {
    let params = json!({ "sessionId": session, "text": text });
    let receipt = client
        .request(minicode_client::RawRequest {
            method: SessionsSend::NAME.to_owned(),
            params,
            command_id: Some(CommandId(id.to_owned())),
            env: None,
        })
        .await?;
    Ok(receipt["revision"].as_u64().unwrap())
}

async fn until(host: &Host, session: &str, done: impl Fn(&HostSession) -> bool) -> HostSession {
    let mut events = host.events();
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if let Some(value) = host.fixture.find(session).await
            && done(&value)
        {
            return value;
        }
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            tokio::time::timeout(left, events.recv()).await.is_ok(),
            "session {session} never got there"
        );
    }
}

async fn core_caught_up(client: &Client, project: &HostProject, session: &str) {
    assert_eq!(create(client, "create", project).await.unwrap(), session);
}

fn checkout(project: &HostProject) -> CheckoutHold {
    CheckoutHold {
        folder: std::fs::canonicalize(&project.cwd).unwrap(),
        nested: Vec::new(),
    }
}

fn idle_after(turns: usize) -> impl Fn(&HostSession) -> bool {
    move |value| {
        value.status == SessionStatus::Idle
            && value
                .session
                .blocks
                .iter()
                .filter(|block| matches!(***block, Block::User(_)))
                .count()
                == turns
    }
}

#[tokio::test]
async fn a_branch_switch_holds_creates_and_turns_in_its_projects() {
    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let host = Host::with(harness).await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let project = host.fixture.project.clone();
    let other = add_project(&host.fixture, "other").await;
    let session = create(&client, "create", &project).await.unwrap();

    let core = host.module.core();
    let guard = core.begin_branch_switch(checkout(&project)).unwrap();
    let switching = (
        ErrorCode::Busy,
        Some("branch_switch_in_progress".to_owned()),
    );
    assert_eq!(
        refusal(send(&client, "during", &session, "Work").await),
        switching
    );
    assert_eq!(
        refusal(create(&client, "during-create", &project).await),
        switching
    );
    let again = core.begin_branch_switch(checkout(&project)).unwrap_err();
    assert_eq!((again.code, again.reason), switching);
    create(&client, "other-create", &other).await.unwrap();

    drop(guard);
    send(&client, "after", &session, "Work").await.unwrap();
    until(&host, &session, idle_after(1)).await;
    check.assert_clean();
}

#[tokio::test]
async fn a_running_turn_holds_off_a_branch_switch() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]);
    let host = Host::with(harness).await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let project = host.fixture.project.clone();
    let session = create(&client, "create", &project).await.unwrap();
    send(&client, "work", &session, "Work").await.unwrap();
    let running = until(&host, &session, |value| {
        value.status == SessionStatus::Running
    })
    .await;

    let core = host.module.core();
    let busy = core.begin_branch_switch(checkout(&project)).unwrap_err();
    let held = (ErrorCode::Busy, Some("sessions_running".to_owned()));
    assert_eq!((busy.code, busy.reason), held);

    let params = json!({ "sessionId": session, "runId": running.run_id.unwrap() });
    client
        .request(minicode_client::RawRequest {
            method: SessionsCancel::NAME.to_owned(),
            params,
            command_id: Some(CommandId("stop".to_owned())),
            env: None,
        })
        .await
        .unwrap();
    until(&host, &session, |value| value.status == SessionStatus::Idle).await;
    core_caught_up(&client, &project, &session).await;
    drop(core.begin_branch_switch(checkout(&project)).unwrap());
    check.assert_clean();
}

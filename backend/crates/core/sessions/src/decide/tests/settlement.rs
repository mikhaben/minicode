use super::*;

fn settle_with(
    current: SessionState,
    outcome: TurnOutcome,
    closing: bool,
) -> (SessionState, Vec<Effect>) {
    let mut core = state(vec![current]);
    core.closing = closing;
    let decision = settle(&core, "s1", &outcome, 9_000);
    (decision.next.unwrap(), decision.effects)
}

fn save_event(effects: &[Effect]) -> SaveEvent {
    match &effects[..2] {
        [Effect::ReleaseLease, Effect::Persist { event, .. }] => event.clone(),
        other => panic!("the settlement starts with {other:?}"),
    }
}

#[test]
fn settlement_follows_how_the_turn_ended() {
    let (current, run) = running("s1");

    let (done, effects) = settle_with(current.clone(), TurnOutcome::Completed, false);
    assert_eq!(done.value.status, SessionStatus::Idle);
    assert!(!done.value.session.busy && done.run.is_none());
    assert!(notices(&done.value).is_empty());
    assert_eq!(user(&done.value).duration_ms, Some(8_000));
    assert_eq!(effects[2..], [Effect::Publish, Effect::SchedulePark]);
    let clean = SaveEvent::Settled {
        error: None,
        cancelled: false,
    };
    assert_eq!(save_event(&effects), clean);

    let mut stopping = current.clone();
    stopping.run.as_mut().unwrap().cancelled = true;
    let (stopped, effects) = settle_with(stopping, TurnOutcome::Completed, false);
    assert!(notices(&stopped.value).is_empty());
    assert_eq!(effects[3], Effect::SchedulePark);
    let cancelled = SaveEvent::Settled {
        error: None,
        cancelled: true,
    };
    assert_eq!(save_event(&effects), cancelled);

    let failed = TurnOutcome::Failed {
        message: "provider exited".to_owned(),
        auth_required: false,
        unavailable: None,
    };
    let (broken, effects) = settle_with(current.clone(), failed.clone(), false);
    assert_eq!(
        notices(&broken.value),
        vec![("provider exited".to_owned(), Some(NoticeKind::Error))]
    );
    assert_eq!(effects[3], Effect::Park);
    assert!(!auth_marked(&broken.value));

    let signed_out = TurnOutcome::Failed {
        message: "Not logged in".to_owned(),
        auth_required: true,
        unavailable: None,
    };
    let (signed_out, _) = settle_with(current.clone(), signed_out, false);
    assert!(auth_marked(&signed_out.value));

    let start_marks = |cause: HarnessError| {
        let (settled, _) = settle_with(current.clone(), TurnOutcome::failed_by(cause), false);
        settled
            .value
            .session
            .blocks
            .iter()
            .rev()
            .find_map(|block| match &**block {
                Block::System(system) => Some((
                    system.text.clone(),
                    system.start_timed_out,
                    system.auth_required,
                )),
                _ => None,
            })
            .unwrap()
    };
    let silent = "The harness did not answer initialize".to_owned();
    assert_eq!(
        start_marks(HarnessError::StartTimedOut {
            message: silent.clone()
        }),
        (
            format!("could not start the harness: {silent}"),
            true,
            false
        )
    );
    assert_eq!(
        start_marks(HarnessError::Spawn {
            message: silent.clone()
        }),
        (
            format!("could not start the harness: {silent}"),
            false,
            false
        )
    );

    let died = event(HarnessEvent::Error {
        message: "stream died".to_owned(),
        continues: false,
        auth_required: false,
        unavailable: None,
    });
    let mut core = state(vec![current.clone()]);
    on_signal(&mut core, "s1", &run, &died, 8_500);
    let reported = core.sessions["s1"].clone();
    let (ended, effects) = settle_with(reported, TurnOutcome::Completed, false);
    assert_eq!(
        notices(&ended.value),
        vec![("stream died".to_owned(), Some(NoticeKind::Error))]
    );
    assert_eq!(effects[3], Effect::Park);
    let error = SaveEvent::Settled {
        error: Some("stream died".to_owned()),
        cancelled: false,
    };
    assert_eq!(save_event(&effects), error);

    let notice = event(HarnessEvent::Error {
        message: "a form was declined".to_owned(),
        continues: true,
        auth_required: false,
        unavailable: None,
    });
    let mut core = state(vec![current.clone()]);
    on_signal(&mut core, "s1", &run, &notice, 8_500);
    let went_on = core.sessions["s1"].clone();
    assert_eq!(went_on.value.status, SessionStatus::Running);
    let (kept, effects) = settle_with(went_on, TurnOutcome::Completed, false);
    assert_eq!(effects[3], Effect::SchedulePark);
    assert_eq!(save_event(&effects), clean);
    assert_eq!(notices(&kept.value).len(), 1);

    let (closed, effects) = settle_with(current.clone(), failed, true);
    assert_eq!(closed.value.status, SessionStatus::Interrupted);
    assert_eq!(
        notices(&closed.value),
        vec![(
            BACKEND_INTERRUPT_MESSAGE.to_owned(),
            Some(NoticeKind::Interrupt)
        )]
    );
    assert_eq!(effects[3], Effect::Park);

    let mut lost = current;
    lost.run.as_mut().unwrap().storage_failed = true;
    let (interrupted, _) = settle_with(lost, TurnOutcome::Completed, false);
    assert_eq!(interrupted.value.status, SessionStatus::Interrupted);
    assert_eq!(
        notices(&interrupted.value),
        vec![(STORAGE_FAILED_MESSAGE.to_owned(), Some(NoticeKind::Error))]
    );
}

#[test]
fn a_failure_the_turns_reply_already_says_shows_once() {
    const MODEL_ERROR: &str = "There's an issue with the selected model (nonexistent-model-xyz). It may not exist or you may not have access to it. Run --model to pick a different model.";
    let (current, run) = running("s1");
    let mut core = state(vec![current]);
    let reply = event(HarnessEvent::MessageSnapshot {
        text: MODEL_ERROR.to_owned(),
    });
    on_signal(&mut core, "s1", &run, &reply, 2);
    let replied = core.sessions["s1"].clone();
    let failed = |message: &str, auth_required: bool| TurnOutcome::Failed {
        message: message.to_owned(),
        auth_required,
        unavailable: None,
    };

    let (once, _) = settle_with(replied.clone(), failed(MODEL_ERROR, false), false);
    assert!(notices(&once.value).is_empty());
    assert_eq!(
        user(&once.value).turn.unwrap().error.as_deref(),
        Some(MODEL_ERROR)
    );
    let (other, _) = settle_with(replied.clone(), failed("provider exited", false), false);
    assert_eq!(notices(&other.value).len(), 1);
    let (sign_in, _) = settle_with(replied.clone(), failed(MODEL_ERROR, true), false);
    assert!(auth_marked(&sign_in.value));

    let line = event(HarnessEvent::Error {
        message: MODEL_ERROR.to_owned(),
        continues: false,
        auth_required: false,
        unavailable: None,
    });
    on_signal(&mut core, "s1", &run, &line, 3);
    assert!(notices(&core.sessions["s1"].value).is_empty());
}

#[test]
fn a_turn_refused_for_usage_settles_paused_not_failed() {
    let (current, run) = running("s1");
    let mut core = state(vec![current]);
    let line = event(HarnessEvent::Error {
        message: "You've hit your usage limit.".to_owned(),
        continues: false,
        auth_required: false,
        unavailable: None,
    });
    on_signal(&mut core, "s1", &run, &line, 2);
    let failing = core.sessions["s1"].clone();
    let limit = event(HarnessEvent::UsageLimited {
        resets_at: Some(9_000),
        window: None,
    });
    on_signal(&mut core, "s1", &run, &limit, 3);
    let limited = core.sessions["s1"].clone();
    let failed = |auth_required: bool| TurnOutcome::Failed {
        message: "You've hit your usage limit.".to_owned(),
        auth_required,
        unavailable: None,
    };

    let (paused, effects) = settle_with(limited.clone(), failed(false), false);
    assert_eq!(paused.value.status, SessionStatus::Idle);
    assert_eq!(user(&paused.value).turn.unwrap().error, None);
    assert!(paused.value.session.usage_limit.is_some());
    assert_eq!(
        save_event(&effects),
        SaveEvent::Settled {
            error: None,
            cancelled: false
        }
    );
    let (sign_in, _) = settle_with(limited, failed(true), false);
    assert!(user(&sign_in.value).turn.unwrap().error.is_some());
    let (plain, _) = settle_with(failing, failed(false), false);
    assert!(user(&plain.value).turn.unwrap().error.is_some());
}

#[test]
fn a_turn_the_account_refused_keeps_the_providers_reason_and_its_block() {
    let (current, run) = running("s1");
    let mut core = state(vec![current]);
    let refusal = "Quota exceeded. Check your plan and billing details.";
    let line = event(HarnessEvent::Error {
        message: refusal.to_owned(),
        continues: false,
        auth_required: false,
        unavailable: Some(FallbackReason::Billing),
    });
    on_signal(&mut core, "s1", &run, &line, 2);
    on_signal(
        &mut core,
        "s1",
        &run,
        &event(HarnessEvent::AccountBlocked {
            reason: minicode_protocol::accounts::UsageFailureReason::CreditsExhausted,
        }),
        3,
    );
    assert_eq!(
        core.sessions["s1"]
            .run
            .as_ref()
            .and_then(|run| run.unavailable),
        Some(FallbackReason::Billing)
    );
    let failed = TurnOutcome::Failed {
        message: refusal.to_owned(),
        auth_required: false,
        unavailable: Some(FallbackReason::Billing),
    };
    let (blocked, _) = settle_with(core.sessions["s1"].clone(), failed, false);
    let turn = user(&blocked.value).turn.unwrap();
    assert_eq!(turn.error.as_deref(), Some(refusal));
    assert_eq!(
        turn.quota,
        Some(minicode_protocol::sessions::TurnQuota {
            reason: minicode_protocol::sessions::TurnQuotaReason::AccountBlocked,
            account_id: None,
            window: None,
            resets_at: None,
            resume_at_reset: Some(false),
            account_block: Some(minicode_protocol::accounts::UsageFailureReason::CreditsExhausted),
        })
    );
    assert!(
        blocked
            .value
            .session
            .usage_limit
            .is_some_and(|limit| limit.account_block
                == Some(minicode_protocol::accounts::UsageFailureReason::CreditsExhausted)
                && limit.resets_at.is_none())
    );
}

#[test]
fn background_work_keeps_the_process_past_a_failed_or_switched_turn() {
    for native in [false, true] {
        let (mut current, _) = running("s1");
        if native {
            current.native_jobs = 1;
        } else {
            current.value.session.background_tasks = vec!["npm test".to_owned()];
        }
        let failed = TurnOutcome::Failed {
            message: "overloaded".to_owned(),
            auth_required: false,
            unavailable: None,
        };
        let (_, effects) = settle_with(current.clone(), failed.clone(), false);
        assert_eq!(effects[3], Effect::SchedulePark);

        let mut switched = current.clone();
        switched.value.session.harness = codex::ID;
        let (_, effects) = settle_with(switched, TurnOutcome::Completed, false);
        assert_eq!(effects[3], Effect::SchedulePark);

        let (_, effects) = settle_with(current.clone(), failed, true);
        assert_eq!(effects[3], Effect::Park);
        let mut lost = current;
        lost.run.as_mut().unwrap().storage_failed = true;
        let (_, effects) = settle_with(lost, TurnOutcome::Completed, false);
        assert_eq!(effects[3], Effect::Park);
    }
}

fn stop(core: &mut CoreState) {
    core.sessions
        .get_mut("s1")
        .unwrap()
        .run
        .as_mut()
        .unwrap()
        .cancelled = true;
}

#[test]
fn a_stopped_or_failed_turn_ends_its_open_tool_rows() {
    let (current, run) = running("s1");
    let mut core = state(vec![current]);
    on_signal(
        &mut core,
        "s1",
        &run,
        &tool_started("call_sleep", "sleep 30", "in_progress", false),
        2,
    );
    on_signal(
        &mut core,
        "s1",
        &run,
        &tool_started("call_bg", "npm run dev", "in_progress", true),
        3,
    );
    let open = core.sessions["s1"].clone();
    stop(&mut core);
    let decision = settle(&core, "s1", &TurnOutcome::Cancelled, 4);
    core.sessions
        .insert("s1".to_owned(), decision.next.unwrap());
    let stopped = &core.sessions["s1"].value;
    let sleep = tool_row(stopped, "call_sleep");
    assert_eq!(
        (sleep.status.as_deref(), sleep.streaming),
        (Some("cancelled"), false)
    );
    assert_eq!(
        tool_row(stopped, "call_bg").status.as_deref(),
        Some("in_progress")
    );

    let late = event(HarnessEvent::ToolUpdated {
        call_id: "call_sleep".to_owned(),
        title: None,
        kind: None,
        status: Some("failed".to_owned()),
        detail: Some("interrupted".to_owned()),
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    });
    on_signal(&mut core, "s1", &run, &late, 5);
    let sleep = tool_row(&core.sessions["s1"].value, "call_sleep");
    assert_eq!(
        (
            sleep.status.as_deref(),
            sleep.streaming,
            sleep.detail.as_deref()
        ),
        (Some("cancelled"), false, Some("interrupted"))
    );

    let failed = TurnOutcome::Failed {
        message: "the harness process ended during the turn".to_owned(),
        auth_required: false,
        unavailable: None,
    };
    let (broken, _) = settle_with(open, failed, false);
    assert_eq!(
        tool_row(&broken.value, "call_sleep").status.as_deref(),
        Some("failed")
    );
}

#[test]
fn a_stop_cancels_the_waiting_permission_and_ends_its_row() {
    let (current, run) = running("s1");
    let mut core = state(vec![current]);
    on_signal(
        &mut core,
        "s1",
        &run,
        &tool_started("call_d376", "exec", "running", false),
        2,
    );
    let asked = |request: &str, call: &str| {
        event(HarnessEvent::ApprovalRequested {
            request_id: RequestId(request.to_owned()),
            title: "exec".to_owned(),
            kind: None,
            call_id: Some(call.to_owned()),
            preview: None,
        })
    };
    on_signal(&mut core, "s1", &run, &asked("ui-1", "call_d376"), 3);
    let denied_by_user = admit_json(
        &core,
        SessionsApprove::NAME,
        "a1",
        json!({ "sessionId": "s1", "runId": run, "requestId": "ui-1", "decision": "deny" }),
        4,
    )
    .unwrap();
    let mut user_denied = core.clone();
    user_denied.sessions.get_mut("s1").unwrap().value = denied_by_user.next;

    let refused = |request: &str| {
        event(HarnessEvent::ApprovalResolved {
            request_id: RequestId(request.to_owned()),
            decision: ApprovalDecision::Deny,
        })
    };
    stop(&mut core);
    on_signal(&mut core, "s1", &run, &refused("ui-1"), 5);
    let decision = settle(&core, "s1", &TurnOutcome::Cancelled, 6);
    let row = tool_row(&decision.next.unwrap().value, "call_d376");
    assert_eq!(row.status.as_deref(), Some("cancelled"));
    assert_eq!(
        row.approval.and_then(|approval| approval.decided),
        Some(ApprovalDecision::Cancelled)
    );

    stop(&mut user_denied);
    on_signal(&mut user_denied, "s1", &run, &refused("ui-1"), 5);
    let row = tool_row(&user_denied.sessions["s1"].value, "call_d376");
    assert_eq!(
        row.approval.and_then(|approval| approval.decided),
        Some(ApprovalDecision::Deny)
    );
}

#[test]
fn a_background_subagents_steps_reach_its_row_after_the_turn() {
    let calls = [
        "toolu_01Eip6Pf5yeTsbJV56gw2Rp6",
        "ses_ebeb8eba4ffe7puRrAX03R3c4M:call_daf28fd2986f48519b6af7ff",
    ];
    let step = |call: &str, id: &str, kind: AgentStepKind, text: &str| {
        event(HarnessEvent::AgentStep {
            call_id: call.to_owned(),
            step_id: id.to_owned(),
            kind,
            text: text.to_owned(),
            tool_kind: None,
            status: None,
            detail: None,
            preview: None,
            agent_name: None,
            agent_type: Some("general-purpose".to_owned()),
        })
    };
    for call in calls {
        let (current, run) = running("s1");
        let mut core = state(vec![current]);
        let agent = event(HarnessEvent::ToolStarted {
            call_id: call.to_owned(),
            title: "Background sleep subagent".to_owned(),
            kind: Some("agent".to_owned()),
            status: Some("in_progress".to_owned()),
            background: true,
            preview: None,
            paths: Vec::new(),
            agent_model: None,
        });
        on_signal(&mut core, "s1", &run, &agent, 2);
        let decision = settle(&core, "s1", &TurnOutcome::Completed, 3);
        core.sessions
            .insert("s1".to_owned(), decision.next.unwrap());

        let sleep = step(
            call,
            "toolu_01BXE4rTdPfNZSAiJBhhdW4C",
            AgentStepKind::Tool,
            "sleep 10",
        );
        assert!(!unchanged(&on_signal(&mut core, "s1", &run, &sleep, 4)));
        let reply = step(
            call,
            "msg_assistant_text",
            AgentStepKind::Message,
            "bg sub ok",
        );
        on_signal(&mut core, "s1", &run, &reply, 5);
        let stray = step("toolu_unknown", "s9", AgentStepKind::Message, "lost");
        assert!(unchanged(&on_signal(&mut core, "s1", &run, &stray, 6)));

        let row = tool_row(&core.sessions["s1"].value, call);
        let texts: Vec<&str> = row
            .agent_run
            .as_ref()
            .map(|run| run.steps.iter().map(|step| step.text.as_str()).collect())
            .unwrap_or_default();
        assert_eq!(texts, ["sleep 10", "bg sub ok"], "{call}");
    }
}

#[test]
fn agent_stop_does_not_pause_queue_and_replacement_leads_agent_queue() {
    let (mut current, _run) = running("s1");
    current.value.session.queued_messages = vec![QueuedMessage {
        id: "earlier".into(),
        text: "Earlier agent follow-up".into(),
        agent_messages: vec![AgentMessage {
            version: 1,
            kind: AgentMessageKind::Message,
            from: "parent".into(),
            to: "s1".into(),
            body: "Earlier agent follow-up".into(),
            ..AgentMessage::default()
        }],
        ..QueuedMessage::default()
    }];
    current.value.session.queue_status = Some(QueueStatus::Active);

    let mut user_stopped = current.clone();
    let user_snapshot = user_stopped.clone();
    stamp_stopped_by(
        &mut user_stopped.value.session,
        &user_snapshot,
        Actor::user(),
    );
    user_stopped.run.as_mut().unwrap().cancelled = true;
    let (user_settled, user_effects) = settle_with(user_stopped, TurnOutcome::Cancelled, false);
    assert_eq!(
        user_settled.value.session.queue_status,
        Some(QueueStatus::Paused)
    );
    assert_eq!(
        user_settled.value.session.queue_pause,
        Some(minicode_protocol::sessions::QueuePause::Stopped)
    );
    assert!(!user_effects.contains(&Effect::Drain));

    let mut agent_stopped = current;
    let agent_snapshot = agent_stopped.clone();
    stamp_stopped_by(
        &mut agent_stopped.value.session,
        &agent_snapshot,
        Actor::agent("parent"),
    );
    agent_stopped.run.as_mut().unwrap().cancelled = true;
    let (agent_settled, agent_effects) = settle_with(agent_stopped, TurnOutcome::Cancelled, false);
    assert_eq!(
        agent_settled.value.session.queue_status,
        Some(QueueStatus::Active)
    );
    assert_eq!(agent_settled.value.session.queue_pause, None);
    assert!(!agent_effects.contains(&Effect::Drain));

    let core = state(vec![agent_settled]);
    let command = parse_command(
        "sessions.queue",
        json!({"sessionId": "s1", "text": "Replacement", "followUp": "queue"}),
    )
    .unwrap();
    let mut replacement = CommandContext::system(CommandId("replacement".into()), AppId::MINICODE);
    replacement.messages = vec![AgentMessage {
        version: 1,
        kind: AgentMessageKind::Task,
        from: "parent".into(),
        to: "s1".into(),
        body: "Replacement".into(),
        policy: Some(DeliveryPolicy::Wake),
        ..AgentMessage::default()
    }];
    let admitted = admit(&core, &command, &replacement, 10_000).unwrap();
    let ids: Vec<&str> = admitted
        .next
        .session
        .queued_messages
        .iter()
        .map(|message| message.id.as_str())
        .collect();
    assert_eq!(ids, ["replacement", "earlier"]);
    assert_eq!(
        admitted.next.session.queue_status,
        Some(QueueStatus::Active)
    );
    assert!(admitted.effects.contains(&Effect::Drain));
}

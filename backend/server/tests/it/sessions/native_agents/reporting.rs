use super::*;
use minicode_harness::api::Harness;

async fn wired(script: Vec<ScriptStep>, daemon: bool) -> (Engine, String) {
    let harness = ScriptedHarness::new(script);
    let next = ScriptedHarness::new(Vec::new());
    let mut descriptor = next.descriptor().clone();
    descriptor.id = minicode_integrations::codex::ID;
    let next = next.with_descriptor(descriptor);
    let (harness, next) = if daemon {
        (harness.with_daemon_reported_stops(), next)
    } else {
        (harness, next.with_daemon_reported_stops())
    };
    let engine = Engine::wired(
        super::super::Fixture::with_agents().await,
        harness,
        minicode_kernel::Clock::system(),
        super::super::Wiring {
            agents: Some(std::sync::Arc::new(minicode_agents::ledger::Ledger::new())),
            also: vec![next],
            ..Default::default()
        },
    )
    .await;
    let session = engine.create("create").await;
    engine.send(&session, "root", "Delegate").await.unwrap();
    (engine, session)
}

async fn message(e: &Engine, id: &str, agent: &NativeAgent, intent: &str) {
    e.command(SessionsNativeAgentsMessage::NAME,"message",json!({
        "sessionId":id,"agentId":agent.id,"executionId":execution(agent),"intent":intent,"text":"Check this"
    })).await.unwrap();
}

#[tokio::test]
async fn the_submitting_provider_owns_the_notice_even_when_the_next_harness_has_changed() {
    for daemon in [true, false] {
        let reply = Gate::default();
        let script = vec![
            submit(),
            tool("call"),
            emit(in_state(
                observed("child", "call", NativeControlProfile::DirectConversation),
                "old",
                NativeExecutionState::Settled,
            )),
            ScriptStep::Wait(reply.clone()),
            ScriptStep::Native(NativeAdmission::Delivered {
                agent_key: "child".into(),
                execution_key: Some("joined".into()),
            }),
        ];
        let (e, id) = wired(script, daemon).await;
        let ready = e
            .until(&id, "running root and settled child", |s| {
                s.session.busy && !native(s).is_empty()
            })
            .await;
        message(&e, &id, &native(&ready)[0], "start").await;
        e.calls_until("child start sent", |calls| native_calls(calls).len() == 1)
            .await;
        e.command("sessions.configure","switch",json!({"sessionId":id,"harness":"codex","model":"codex:gpt-5","runtimeMode":"supervised"})).await.unwrap();
        reply.release();
        e.until(&id, "the original operation settled", |s| {
            native(s)[0]
                .last_operation
                .as_ref()
                .is_some_and(|op| op.admission == NativeAdmissionState::Accepted)
        })
        .await;
        let notices = e
            .fixture
            .rows("SELECT messages FROM agent_batches WHERE route='native' AND policy='passive'")
            .await;
        assert_eq!(notices.len(), usize::from(daemon), "{notices:?}");
        if daemon {
            assert!(notices[0][0].as_deref().unwrap().contains("Agent child"));
        }
        e.stop().await;
    }
}

#[tokio::test]
async fn the_accepted_stop_still_has_one_notice_when_a_steer_displaces_it() {
    let reply = Gate::default();
    let script = vec![
        submit(),
        tool("call"),
        emit(running(
            observed("child", "call", NativeControlProfile::DirectConversation),
            "run",
        )),
        completed(),
        ScriptStep::Wait(reply.clone()),
        ScriptStep::Native(NativeAdmission::Accepted),
        ScriptStep::Native(NativeAdmission::Uncertain {
            message: "no receipt".into(),
        }),
    ];
    let (e, id) = wired(script, true).await;
    let ready = e
        .until(&id, "running child", |s| {
            !s.session.busy && !native(s).is_empty()
        })
        .await;
    let agent = &native(&ready)[0];
    stop(&e, "stop-child", &id, &agent.id, execution(agent))
        .await
        .unwrap();
    e.calls_until("stop sent", |calls| native_calls(calls).len() == 1)
        .await;
    message(&e, &id, agent, "steer").await;
    e.calls_until("steer sent", |calls| native_calls(calls).len() == 2)
        .await;
    let mut events = e.events();
    reply.release();
    let latest = e
        .until(&id, "later operation remains visible", |s| {
            native(s)[0].last_operation.as_ref().is_some_and(|op| {
                op.operation_id == "message" && op.admission == NativeAdmissionState::Uncertain
            })
        })
        .await;
    assert_eq!(
        native(&latest)[0].last_operation.as_ref().unwrap().action,
        NativeOperationKind::Steer
    );
    let notices=tokio::time::timeout(super::super::WAIT,async{
        loop {
            let notices=e.fixture.rows("SELECT messages FROM agent_batches WHERE route='native' AND policy='passive' AND delivery_id LIKE '%:notice:stop-child:%'").await;
            if !notices.is_empty(){break notices;}
            events.recv().await.unwrap();
        }
    }).await.expect("the displaced Stop still reports its own acceptance");
    assert_eq!(notices.len(), 1);
    assert!(notices[0][0].as_deref().unwrap().contains("Agent child"));
    e.stop().await;
}

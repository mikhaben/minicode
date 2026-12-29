use super::*;
use minicode_sessions::agents::grants::TurnGrant;

async fn wired(harness: ScriptedHarness) -> Engine {
    let fixture = Fixture::with_agents().await;
    let endpoint = AgentEndpoint {
        socket: fixture.sandbox.root().join("agent.sock"),
        cli: AgentCli::link(
            fixture.sandbox.root().join("agent-bin"),
            PathBuf::from(crate::support::HOST),
        ),
    };
    Engine::wired(
        fixture,
        harness,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            agent_endpoint: Some(endpoint),
            ..Wiring::default()
        },
    )
    .await
}

async fn start(engine: &Engine, id: &str, at: usize) -> TurnGrant {
    engine
        .send(id, &format!("work-{at}"), "Work")
        .await
        .unwrap();
    let calls = engine
        .calls_until("turn submitted", |calls| submits(calls).len() == at)
        .await;
    calls
        .iter()
        .find_map(|call| match call {
            Call::Open(request) => engine
                .core()
                .grants()
                .resolve(&request.grant.as_ref()?.token)
                .filter(|grant| grant.session_id == id),
            _ => None,
        })
        .unwrap()
}

#[tokio::test]
async fn pause_returns_queued_reports_without_holding_users_on_either_side() {
    for user_first in [false, true] {
        let done = Gate::default();
        let harness = ScriptedHarness::new(Vec::new())
            .then(vec![
                submit(),
                ScriptStep::Wait(done.clone()),
                completed(),
                submit(),
                completed(),
            ])
            .then(vec![submit(), completed()]);
        let mut descriptor = harness.descriptor().clone();
        descriptor.capabilities.steer = false;
        let engine = wired(harness.with_descriptor(descriptor)).await;
        let parent = engine.create("parent").await;
        let child = attached(&engine, &parent, 1, "child").await;
        let grant = start(&engine, &parent, 1).await;
        for user in [user_first, !user_first] {
            if user {
                engine
                    .command(
                        "sessions.queue",
                        "next",
                        json!({"sessionId":parent,"text":"Next","followUp":"queue"}),
                    )
                    .await
                    .unwrap();
            } else {
                delegate(&engine, &parent, &child, "task", "Work").await;
                engine
                    .until(&parent, "report queued", |v| {
                        v.session
                            .queued_messages
                            .iter()
                            .any(|q| !q.agent_messages.is_empty())
                    })
                    .await;
            }
        }
        engine
            .module
            .api()
            .pause_tree(grant, |_, _| Ok(()))
            .await
            .unwrap();
        let paused = engine.fixture.find(&parent).await.unwrap();
        assert_eq!(paused.session.queued_messages.len(), 1);
        assert_eq!(paused.session.queued_messages[0].text, "Next");
        assert_eq!(
            outcome_policies(&engine).await[0][3].as_deref(),
            Some("pending")
        );
        done.release();
        engine
            .until(&parent, "user received report", |v| {
                !v.session.busy && !messages(v).is_empty()
            })
            .await;
        let calls = engine.harness.calls();
        let inputs = submits(&calls);
        assert_eq!(inputs.len(), 3);
        assert!(inputs[2].text.ends_with("Next"));
        assert!(inputs[2].text.contains("outcome"));
        engine.stop().await;
    }
}

async fn held(engine: &Engine) -> Vec<Vec<Option<String>>> {
    engine.fixture.rows("SELECT id, json_extract(body, '$.stopHold.pauses') FROM sessions WHERE json_array_length(body, '$.stopHold.pauses')>0 ORDER BY id").await
}

#[tokio::test]
async fn pause_returns_no_partial_hold_or_interrupt_on_a_failed_save() {
    let done = Gate::default();
    let mut harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        ScriptStep::Wait(done.clone()),
        completed(),
    ]);
    for _ in 0..11 {
        harness = harness.then(stopped_turn());
    }
    let engine = wired(harness).await;
    let parent = engine.create("parent").await;
    let grant = start(&engine, &parent, 1).await;
    for at in 0..11 {
        let child = attached(&engine, &parent, 1, &format!("child-{at}")).await;
        start(&engine, &child, at + 2).await;
    }
    let failed = engine
        .module
        .api()
        .pause_tree(grant.clone(), |_, _| {
            Err(minicode_platform::store::StoreError::Closed)
        })
        .await;
    assert!(failed.is_err());
    assert!(held(&engine).await.is_empty());
    assert!(
        !engine
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Interrupt { .. }))
    );
    let paused = engine
        .module
        .api()
        .pause_tree(grant, |_, _| Ok(()))
        .await
        .unwrap();
    assert_eq!(paused["stopping"].as_array().unwrap().len(), 11);
    assert_eq!(held(&engine).await.len(), 12);
    until_outcomes(&engine, "all children stopped", |rows| rows.len() == 11).await;
    done.release();
    engine
        .until(&parent, "parent done", |s| !s.session.busy)
        .await;
    barrier(&engine).await;
    let fixture = engine.stop().await;
    let restored = super::engine(fixture, ScriptedHarness::new(vec![submit(), completed()])).await;
    barrier(&restored).await;
    assert!(restored.harness.calls().is_empty());
    assert_eq!(held(&restored).await.len(), 12);
    restored.send(&parent, "return", "Continue").await.unwrap();
    let resumed = restored
        .until(&parent, "held results delivered", |v| {
            !v.session.busy && messages(v).len() == 11
        })
        .await;
    assert!(resumed.session.queued_messages.is_empty());
    assert!(held(&restored).await.is_empty());
    restored.stop().await;
}

#[tokio::test]
async fn nested_pauses_release_only_the_root_that_heard_from_the_user() {
    for parent_first in [true, false] {
        let done = Gate::default();
        let harness = ScriptedHarness::new(Vec::new())
            .then(vec![
                submit(),
                ScriptStep::Wait(done.clone()),
                completed(),
                submit(),
                completed(),
            ])
            .then([stopped_turn(), vec![submit(), completed()]].concat());
        let engine = wired(harness).await;
        let parent = engine.create("parent").await;
        let lead = attached(&engine, &parent, 1, "lead").await;
        let leaf = attached(&engine, &lead, 2, "leaf").await;
        let owner = start(&engine, &parent, 1).await;
        let nested = start(&engine, &lead, 2).await;
        let pause = engine
            .module
            .api()
            .pause_tree(nested, |_, _| Ok(()))
            .await
            .unwrap();
        assert_eq!(pause["settled"], json!([leaf]));
        engine
            .module
            .api()
            .pause_tree(owner, |_, _| Ok(()))
            .await
            .unwrap();
        engine
            .until(&lead, "lead stopped", |s| !s.session.busy)
            .await;
        done.release();
        engine
            .until(&parent, "caller done", |s| !s.session.busy)
            .await;
        let (first, second) = if parent_first {
            (&parent, &lead)
        } else {
            (&lead, &parent)
        };
        engine.send(first, "first", "Resume").await.unwrap();
        let holds = held(&engine).await;
        assert_eq!(holds.len(), if parent_first { 2 } else { 3 });
        assert!(
            holds
                .iter()
                .all(|row| row[1].as_ref() == Some(&json!([second]).to_string()))
        );
        engine.send(second, "second", "Resume").await.unwrap();
        assert!(held(&engine).await.is_empty());
        engine.stop().await;
    }
}

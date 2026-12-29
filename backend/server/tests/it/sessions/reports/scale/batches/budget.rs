use super::*;

#[tokio::test]
async fn escaped_outcome_fits_remaining_context_without_losing_its_body() {
    let fixture = Fixture::with_agents().await;
    let mut parent = fixture.session("parent", Vec::new());
    parent.session.context = Some(minicode_protocol::sessions::ContextUsage {
        used: 199_000,
        window: Some(200_000),
    });
    fixture
        .save(
            &parent,
            None,
            fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    seed_children(&fixture, "parent", 1).await;
    let body = format!("head{}tail", "<minicode>".repeat(1500));
    let report = child_report(0, &body);
    record_report(&fixture, &report, "pending").await;
    let engine = engine(fixture, turns(1)).await;
    engine.module.api().reports_ready().await;
    let ended = until_delivered(&engine, "parent", 1, settled).await;
    let calls = engine.harness.calls();
    let text = &submits(&calls)[0].text;
    assert!(text.chars().count() <= 16_000, "{}", text.chars().count());
    assert!(text.contains("head") && text.contains("tail") && text.contains("sessions read"));
    assert_eq!(messages(&ended)[0].body, body);
    engine.stop().await;
}

#[tokio::test]
async fn steering_and_context_share_the_budget_and_preserve_findings() {
    for steer in [false, true] {
        let fixture = Fixture::with_agents().await;
        let mut parent = fixture.session("parent", Vec::new());
        parent.session.context = Some(minicode_protocol::sessions::ContextUsage {
            used: 199_000,
            window: Some(200_000),
        });
        fixture
            .save(
                &parent,
                None,
                fields(),
                minicode_sessions::store::SaveEvent::Changed,
            )
            .await;
        seed_children(&fixture, "parent", 2).await;
        let body = format!("head{}tail", "<minicode>".repeat(1500));
        let report = AgentMessage {
            policy: Some(DeliveryPolicy::Passive),
            ..child_report(0, &body)
        };
        if !steer {
            record_report(&fixture, &report, "pending").await;
        }
        let mut script = vec![submit()];
        if steer {
            script.extend([
                ScriptStep::Steer(Admission::Accepted),
                ScriptStep::Steer(Admission::Accepted),
            ]);
        }
        script.push(completed());
        let engine = engine(fixture, ScriptedHarness::new(script)).await;
        let prompt = "u".repeat(6000);
        engine.send("parent", "start", &prompt).await.unwrap();
        engine
            .calls_until("submitted", |calls| !submits(calls).is_empty())
            .await;
        if steer {
            record_report(&engine.fixture, &report, "pending").await;
            engine.module.api().reports_ready().await;
            until_delivered(&engine, "parent", 1, |_| true).await;
            let finding = passive_update(1, "parent", &"f".repeat(20_000));
            record_report(&engine.fixture, &finding, "pending").await;
            engine.module.api().reports_ready().await;
        }
        let ended = until_delivered(&engine, "parent", if steer { 2 } else { 1 }, settled).await;
        let calls = engine.harness.calls();
        let text = if steer {
            assert!(taken(&calls)[1].contains(&"f".repeat(20_000)));
            taken(&calls)[0]
        } else {
            assert!(submits(&calls)[0].text.ends_with(&prompt));
            &submits(&calls)[0].text
        };
        assert!(text.chars().count() <= 16_000, "{}", text.chars().count());
        assert!(text.contains("head") && text.contains("tail") && text.contains("sessions read"));
        assert_eq!(messages(&ended)[0].body, body);
        engine.stop().await;
    }
}

use super::*;

fn catalog_context(lab: &Lab, name: &str, scenario: &Path) -> CatalogContext {
    CatalogContext {
        binary: fake_harness(),
        env: lab.env(scenario, &lab.log(name)),
        cwd: lab.root().to_owned(),
        guard: guard(),
        state_dir: lab.state_dir(),
    }
}

#[tokio::test]
async fn the_catalog_lists_models_from_a_bare_child() {
    let lab = Lab::new();
    let models = harness()
        .catalog(catalog_context(&lab, "catalog", &scenario_path("catalog")))
        .await
        .expect("catalog");
    let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["anthropic/claude-haiku-4-5", "openai/gpt-5"]);
    assert_eq!(models[1].settings[0].id, "thinking");
    let defaults: Vec<bool> = models.iter().map(|model| model.default).collect();
    assert_eq!(defaults, [false, true]);
    assert_eq!(
        &lab.starts("catalog")[0].0,
        &["--mode", "rpc", "--no-session"]
    );
    for pid in scenario::logged_pids(&lab.records("catalog")) {
        assert!(
            !process_alive(pid).await.expect("ps"),
            "{pid} outlived the probe"
        );
    }
}

#[tokio::test]
async fn skills_come_from_a_sessionless_child_that_refuses_dialogs() {
    let lab = Lab::new();
    let harness = harness();
    let commands = harness.commands().expect("Pi lists commands");
    let skills = commands
        .discover(catalog_context(&lab, "skills", &scenario_path("commands")))
        .await
        .expect("skills");
    assert_eq!(
        skills,
        [NativeCommand {
            name: "skill:architect".into(),
            description: Some("Plans the change".into()),
            hint: None,
        }]
    );
    let args = &lab.starts("skills")[0].0;
    assert_eq!(args, &["--mode", "rpc", "--no-session"]);
}

#[tokio::test]
async fn a_text_run_streams_from_an_isolated_pi() {
    let lab = Lab::new();
    let harness = harness();
    let runner = harness.text_runner().expect("Pi runs text");
    let (signals, mut received) = mpsc::channel(64);
    let request = lab.text_request("text", &scenario_path("text-run"));
    let collected = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some(TextRunSignal::Event(event)) = received.recv().await {
            seen.push(event);
        }
        seen
    });
    let text = runner.run(request, signals).await.expect("the run's text");
    assert_eq!(text, "Partial answer");
    let seen = collected.await.expect("collected");
    assert!(seen.contains(&HarnessEvent::ReasoningDelta {
        text: "Checking".into()
    }));
    assert!(seen.contains(&HarnessEvent::MessageDelta {
        text: "Partial answer".into()
    }));
    let starts = lab.starts("text");
    assert!(
        scenario::args_contain(
            &starts[0].0,
            &["--model".into(), "anthropic/claude-haiku-4-5".into()]
        ),
        "{starts:?}"
    );
    for pid in scenario::logged_pids(&lab.records("text")) {
        assert!(
            !process_alive(pid).await.expect("ps"),
            "{pid} outlived the run"
        );
    }
}

async fn held_text_run_ends(timed_out: bool) {
    let lab = Lab::new();
    let request = lab.text_request("text", &scenario_path("text-held"));
    let cancel = request.cancel.clone();
    let harness = harness();
    let runner = harness.text_runner().expect("Pi runs text");
    let (signals, mut received) = mpsc::channel(1);
    let watch = async move {
        let first = received.recv().await.expect("positive mid-turn signal");
        assert_eq!(
            first,
            TextRunSignal::Event(HarnessEvent::MessageDelta {
                text: "partial".into()
            })
        );
        if timed_out {
            tokio::time::pause();
            tokio::time::advance(TIMEOUT).await;
            tokio::time::resume();
        } else {
            cancel.cancel();
        }
        while received.recv().await.is_some() {}
    };
    let (outcome, ()) = tokio::time::timeout(TIMEOUT + TIMEOUT, async {
        tokio::join!(runner.run(request, signals), watch)
    })
    .await
    .expect("text run and cleanup returned");
    let expected = if timed_out {
        HarnessError::TimedOut {
            what: "Pi's text run",
            after: TIMEOUT,
        }
    } else {
        HarnessError::Cancelled
    };
    assert_eq!(outcome, Err(expected));
    let pids = scenario::logged_pids(&lab.records("text"));
    assert_eq!(pids.len(), 2, "Pi and its detached grandchild");
    for pid in pids {
        assert!(
            !process_alive(pid).await.expect("process lookup"),
            "{pid} outlived the run"
        );
    }
}

#[tokio::test]
async fn a_cancelled_text_run_returns_once_pi_is_gone() {
    held_text_run_ends(false).await;
}

#[tokio::test]
async fn a_text_run_past_its_time_returns_once_pi_is_gone() {
    held_text_run_ends(true).await;
}

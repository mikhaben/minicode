use super::*;

#[tokio::test]
async fn a_text_run_answers_on_a_server_of_its_own() {
    let run = run(Setup::turn("01-plain-turn").whole_suite()).await;
    assert_eq!(
        run.recorded.text_outcome,
        Some(Ok("A title".into())),
        "{:?}",
        run.recorded.text_signals
    );
    let streamed = run
        .recorded
        .text_signals
        .iter()
        .filter_map(|signal| match signal {
            TextRunSignal::Event(HarnessEvent::MessageDelta { text }) => Some(text.as_str()),
            _ => None,
        })
        .fold(String::new(), |existing, incoming| {
            join_stream_text(&existing, incoming)
        });
    assert_eq!(streamed, "A title", "{:?}", run.recorded.text_signals);
    let text_log = &run.logs[8];
    assert!(
        matches!(starts_of(text_log).as_slice(), [true]),
        "the text run's server didn't start as a text run: {text_log:?}"
    );
}

#[tokio::test]
async fn text_runs_delete_only_their_created_session_on_success_failure_and_cancel() {
    for outcome in ["success", "failure", "cancel"] {
        let lab = Lab::new();
        let fixture = lab.text_run();
        let mut req = fixture.request;
        let binary = lab.path("opencode");
        std::os::unix::fs::symlink(FAKE, &binary).expect("unique generation fixture");
        req.binary = binary;
        let source = PathBuf::from(
            req.env
                .0
                .get(std::ffi::OsStr::new(SCENARIO_ENV))
                .expect("scenario"),
        );
        let text = std::fs::read_to_string(&source).expect("read fixture");
        let lines: Vec<_> = text.lines().collect();
        let create = lines
            .iter()
            .position(|line| {
                line.contains("expect_http")
                    && line.contains(&format!("\"path\": \"{CREATE_PATH}\""))
            })
            .expect("create");
        let cleanup = lines
            .iter()
            .position(|line| line.contains("expect_http") && line.contains(ABORT_PATH))
            .expect("cleanup");
        if outcome != "success" {
            let mut script: Vec<String> = lines[..=create]
                .iter()
                .map(|line| (*line).to_owned())
                .collect();
            if outcome == "cancel" {
                script.push(r#"{"pause":"opencode.text.creation"}"#.into());
            }
            script.push(lines[create + 1].into());
            if outcome == "failure" {
                script.push(lines[create + 2].into());
                script.push(
                    r#"{"http_respond":{"status":503,"body":{"error":"fixture setup refusal"}}}"#
                        .into(),
                );
            }
            script.extend(lines[cleanup..].iter().map(|line| (*line).to_owned()));
            std::fs::write(&source, script.join("\n")).expect("scenario variant");
        }
        let cancel = req.cancel.clone();
        if outcome == "cancel" {
            req.env.0.insert(
                "MINICODE_TEST_PAUSE".into(),
                "opencode.text.creation".into(),
            );
        }
        let (tx, mut rx) = mpsc::channel(16);
        let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let task = tokio::spawn(async move {
            let harness = minicode_integrations::opencode::harness();
            harness.text_runner().expect("runner").run(req, tx).await
        });
        if outcome == "cancel" {
            let reached = lab.path("pause/opencode.text.creation.reached");
            tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
                .await
                .expect("creation reached");
            cancel.cancel();
            std::fs::write(lab.path("pause/opencode.text.creation.release"), b"")
                .expect("release creation");
        }
        let answer = tokio::time::timeout(TIMEOUT, task)
            .await
            .expect("bounded text run")
            .expect("runner task");
        match outcome {
            "success" => assert_eq!(
                answer,
                Ok("A title".into()),
                "{outcome}, {:?}",
                scenario::read_log(&lab.path("text.log"))
            ),
            "failure" => assert!(matches!(answer, Err(HarnessError::Failed { .. }))),
            _ => assert!(matches!(answer, Err(HarnessError::Cancelled))),
        }
        drain.await.expect("signal drain");
        let log = scenario::read_log(&lab.path("text.log")).expect("log");
        let requests = requests(&log);
        let deletes: Vec<_> = requests
            .iter()
            .filter(|r| r.method == "DELETE")
            .map(|r| r.path.as_str())
            .collect();
        assert_eq!(deletes, [format!("{CREATE_PATH}/ses_1")]);
        assert!(
            requests
                .iter()
                .any(|r| r.method == "POST" && r.path == ABORT_PATH)
        );
    }
}

#[tokio::test]
async fn a_text_run_without_a_model_leaves_opencodes_default() {
    let lab = Lab::new();
    let mut req = lab.text_run().request;
    let scenario = lab.scenario("38-text-default-model");
    req.env.0.insert(SCENARIO_ENV.into(), scenario.into());
    req.model = None;
    let (tx, mut rx) = mpsc::channel(16);
    let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let harness = minicode_integrations::opencode::harness();
    let runner = harness.text_runner().expect("runner");
    let answer = tokio::time::timeout(TIMEOUT, runner.run(req, tx))
        .await
        .expect("bounded text run");
    assert_eq!(
        answer,
        Ok("A title".into()),
        "{:?}",
        scenario::read_log(&lab.path("text.log"))
    );
    drain.await.expect("signal drain");
}

fn starts_of(log: &[FakeLogRecord]) -> Vec<bool> {
    log.iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started { text_run, .. } => Some(*text_run),
            _ => None,
        })
        .collect()
}

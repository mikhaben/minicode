use super::*;

struct Nudging {
    inner: Box<dyn Harness>,
}

#[async_trait]
impl Harness for Nudging {
    fn descriptor(&self) -> &HarnessDescriptor {
        self.inner.descriptor()
    }

    async fn open(&self, req: OpenRequest) -> Result<OpenedSession, HarnessError> {
        let opened = self.inner.open(req).await?;
        Ok(OpenedSession {
            session: Arc::new(Nudged {
                inner: opened.session,
            }),
            ..opened
        })
    }

    fn text_runner(&self) -> Option<&dyn TextRunner> {
        self.inner.text_runner()
    }
}

struct Nudged {
    inner: Arc<dyn HarnessSession>,
}

#[async_trait]
impl HarnessSession for Nudged {
    async fn submit(&self, input: TurnInput) -> Admission {
        self.inner.submit(input).await
    }
    async fn steer(&self, input: SteerInput) -> Result<SteerOutcome, HarnessError> {
        self.inner.steer(input).await
    }
    async fn interrupt(&self) -> Result<(), HarnessError> {
        self.inner.interrupt().await
    }
    async fn respond(
        &self,
        request: RequestId,
        reply: InteractionReply,
    ) -> Result<(), HarnessError> {
        self.inner.respond(request, reply).await
    }
    async fn control(&self, op: SessionControl) -> Result<ControlOutcome, HarnessError> {
        let rewind = matches!(op, SessionControl::Rewind { .. });
        let outcome = self.inner.control(op).await;
        if rewind && outcome.is_err() {
            let steer = SteerInput {
                text: "the rewind was refused".into(),
                attachments: Vec::new(),
            };
            let _ = self.inner.steer(steer).await;
        }
        outcome
    }
    async fn park(&self) -> ParkReceipt {
        self.inner.park().await
    }
    async fn close(&self) -> ExitReceipt {
        self.inner.close().await
    }
}

fn flood(lab: &Lab) -> Fixture {
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    lines.extend([
        r#"{"expect_stdin": {"type": "prompt"}}"#.to_owned(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "prompt", "success": true, "data": {"disposition": "started"}}}"#.to_owned(),
        r#"{"ignore_sigterm": {}}"#.to_owned(),
        r#"{"spawn_grandchild": {"setsid": true}}"#.to_owned(),
    ]);
    for n in 0..minicode_harness::api::SIGNAL_CHANNEL_CAPACITY + 100 {
        lines.push(
            json!({"emit": {"type": "message_update",
                "assistantMessageEvent": {"type": "text_delta", "delta": format!("token {n} ")}}})
            .to_string(),
        );
    }
    let path = lab.scenario("flood", &lines);
    lab.fixture("flood", &path, config())
}

fn config_case(lab: &Lab) -> ConfigFixture {
    const OPUS: &str = "anthropic/claude-opus-5";
    let mut first = state_lines("pi-s1", MODEL, "medium").to_vec();
    first.extend(turn_lines("contract config 0"));
    first.extend([
        r#"{"expect_stdin": {"type": "set_model", "provider": "anthropic", "modelId": "claude-opus-5"}}"#.to_owned(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "set_model", "success": true, "data": {"contextWindow": 400000}}}"#.to_owned(),
    ]);
    first.extend(turn_lines("contract config 1"));
    first.extend([
        r#"{"expect_stdin": {"type": "set_thinking_level", "level": "high"}}"#.to_owned(),
        r#"{"emit": {"type": "thinking_level_changed", "level": "high"}}"#.to_owned(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "set_thinking_level", "success": true}}"#.to_owned(),
    ]);
    first.extend(turn_lines("contract config 2"));
    let respawn = |number: usize, args: &[&str]| {
        let mut lines = vec![expect_args(args)];
        lines.extend(state_lines("pi-s1", OPUS, "high"));
        lines.extend(turn_lines(&format!("contract config {number}")));
        lines
    };
    let dir = lab.scenarios(
        "config-turns",
        &[
            first,
            respawn(3, &["--session", "pi-s1"]),
            respawn(4, &["--append-system-prompt", "Operator context"]),
        ],
    );
    let opus = TurnConfig {
        model: Some(OPUS.into()),
        ..config()
    };
    let thinking = TurnConfig {
        model_settings: [("thinking".to_owned(), "high".to_owned())].into(),
        ..opus.clone()
    };
    let edits = TurnConfig {
        runtime_mode: RuntimeMode::AutoAcceptEdits,
        ..thinking.clone()
    };
    ConfigFixture {
        fixture: lab.fixture("config", &dir, config()),
        turns: vec![
            (opus, None),
            (thinking, None),
            (edits.clone(), None),
            (edits, Some("Operator context".to_owned())),
        ],
    }
}

fn every_case(lab: &Lab) -> ContractFixtures {
    let fixture =
        |name: &str, scenario: &str| lab.fixture(name, &scenario_path(scenario), config());
    let mut resume = fixture("resume", "resume");
    resume.request.resume = Some(ResumeRef("pi-old".into()));
    let mut lost = fixture("lost", "resume-lost");
    lost.request.resume = Some(ResumeRef("pi-gone".into()));
    let mut environment = lab.fixture("environment", &scenario_path("turn"), full_access());
    foreign_environment(
        &mut environment,
        &[(MODE_ENV, "supervised")],
        agent_grant(|name| lab.path(name)),
    );
    ContractFixtures {
        turn: fixture("turn", "turn"),
        crash: fixture("crash", "crash"),
        flood: flood(lab),
        unacknowledged: Some(fixture("unacknowledged", "unacknowledged")),
        steer: Some(fixture("steer", "steer")),
        compact: Some(fixture("compact", "compact")),
        question: Some(fixture("question", "question")),
        rewind: Some(fixture("rewind", "rewind")),
        text_run: Some(TextRunFixture {
            request: lab.text_request("text", &scenario_path("text-run")),
            fake_log: Some(lab.log("text")),
        }),
        park: Some(fixture("park", "turn")),
        resume: Some(resume),
        lost_resume: Some(lost),
        config: Some(config_case(lab)),
        environment: Some(environment),
        timeout: TIMEOUT,
    }
}

#[tokio::test]
async fn every_case_holds() {
    let lab = Lab::new();
    let harness = Nudging { inner: harness() };
    let report = contract::run(&harness, every_case(&lab))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let skipped = skips(&report);
    assert_eq!(
        skipped,
        [(Case::Environment, Invariant::AccountApplied)],
        "{:?}",
        report.skipped
    );
    assert_checked(
        &report,
        &[
            Invariant::WriteIsNotAcceptance,
            Invariant::UnknownNotResent,
            Invariant::SteerAddsNoTurn,
            Invariant::CompactIsOneTurn,
            Invariant::RewindOnlyWhileIdle,
            Invariant::TextRunEnds,
            Invariant::ParkLeavesNoDescendant,
            Invariant::NoSettleOnResume,
            Invariant::LostResumeNotice,
            Invariant::ContinuityReported,
            Invariant::InPlaceKeepsProcess,
            Invariant::ReopenNotInPlace,
            Invariant::EnvScrubbed,
        ],
    );
    let starts = lab.starts("config");
    let modes: Vec<Option<&str>> = starts
        .iter()
        .map(|(_, env)| env.get(MODE_ENV).map(String::as_str))
        .collect();
    assert_eq!(
        modes,
        [
            Some("supervised"),
            Some("auto-accept-edits"),
            Some("auto-accept-edits")
        ]
    );
    for (args, _) in &starts {
        assert!(
            scenario::args_contain(args, &["--extension".to_owned()]),
            "{args:?}"
        );
    }
    let environment = lab.starts("environment");
    assert_eq!(environment.len(), 1);
    assert!(!environment[0].1.contains_key(MODE_ENV), "{environment:?}");
    assert!(
        !scenario::args_contain(&environment[0].0, &["--extension".to_owned()]),
        "{environment:?}"
    );
    let left: Vec<PathBuf> = std::fs::read_dir(lab.state_dir())
        .expect("state folder")
        .map(|entry| entry.expect("entry").path())
        .collect();
    assert_eq!(left, Vec::<PathBuf>::new());
}

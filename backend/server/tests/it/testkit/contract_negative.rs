use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use crate::support::requests::{open_request, text_request};
use minicode_harness::api::{
    Admission, ControlOutcome, FreshReason, GeneratedImage, Harness, HarnessError, HarnessEvent,
    HarnessSignal, OpenRequest, QuestionDecision, RestoreState, ResumeRef, TextRunRequest,
    TextRunSignal, TextRunSpec, TurnConfig, TurnOutcome,
};
use minicode_kernel::EnvMap;
use minicode_kernel::GuardConfig;
use minicode_protocol::sessions::{
    AgentStepKind, ApprovalDecision, RequestId, RuntimeMode, UserQuestion,
};
use minicode_testkit::contract::{
    self, ContractError, ContractFixtures, Fixture, Invariant, TextRunFixture,
};
use minicode_testkit::scenario::SCENARIO_ENV;
use minicode_testkit::{ScriptStep, ScriptedHarness, TextStep};

fn missing_guard() -> GuardConfig {
    GuardConfig {
        guard_exe: PathBuf::from("/nonexistent/guard"),
        admission: None,
    }
}

fn fixture(scenario: &str) -> Fixture {
    let mut env = EnvMap::default();
    env.0.insert(SCENARIO_ENV.into(), scenario.into());
    Fixture {
        request: OpenRequest {
            new_session_id: Some(format!("native-{scenario}")),
            user_hooks: true,
            guard: missing_guard(),
            ..open_request(
                &format!("session-{scenario}"),
                PathBuf::from("/nonexistent"),
                PathBuf::from("scripted"),
                env,
                TurnConfig::default(),
                PathBuf::from("/nonexistent/state"),
            )
        },
        fake_log: None,
    }
}

fn text_run() -> TextRunFixture {
    TextRunFixture {
        request: TextRunRequest {
            guard: missing_guard(),
            ..text_request(
                PathBuf::from("/nonexistent"),
                PathBuf::from("scripted"),
                Default::default(),
                "contract text run",
                None,
                Duration::from_secs(5),
                PathBuf::from("/nonexistent/state"),
            )
        },
        fake_log: None,
    }
}

fn resumed(scenario: &str) -> Fixture {
    let mut fixture = fixture(scenario);
    fixture.request.resume = Some(ResumeRef(format!("native-{scenario}")));
    fixture.request.new_session_id = None;
    fixture.request.restore = Some(RestoreState::default());
    fixture
}

fn fixtures() -> ContractFixtures {
    ContractFixtures {
        turn: fixture("turn"),
        crash: fixture("crash"),
        flood: fixture("flood"),
        unacknowledged: Some(fixture("unacknowledged")),
        steer: Some(fixture("steer")),
        compact: Some(fixture("compact")),
        question: Some(fixture("question")),
        rewind: Some(fixture("rewind")),
        text_run: Some(text_run()),
        park: Some(fixture("park")),
        resume: Some(resumed("resume")),
        lost_resume: Some(resumed("lost")),
        config: None,
        environment: None,
        timeout: Duration::from_secs(5),
    }
}

fn emit(event: HarnessEvent) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(event))
}

fn settled() -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::TurnSettled {
        outcome: TurnOutcome::Completed,
    })
}

fn request(id: &str) -> RequestId {
    RequestId(id.into())
}

fn tool_started(call: &str) -> ScriptStep {
    emit(HarnessEvent::ToolStarted {
        call_id: call.into(),
        title: "Review".into(),
        kind: Some("agent".into()),
        status: Some("in_progress".into()),
        background: false,
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    })
}

fn agent_step(call: &str) -> ScriptStep {
    emit(HarnessEvent::AgentStep {
        call_id: call.into(),
        step_id: "step-1".into(),
        kind: AgentStepKind::Message,
        text: "Looking.".into(),
        tool_kind: None,
        status: None,
        detail: None,
        preview: None,
        agent_name: None,
        agent_type: None,
    })
}

fn approval_resolved(id: &str) -> ScriptStep {
    emit(HarnessEvent::ApprovalResolved {
        request_id: request(id),
        decision: ApprovalDecision::Cancelled,
    })
}

fn turn_started(id: &str) -> ScriptStep {
    emit(HarnessEvent::TurnStarted {
        provider_turn_id: id.into(),
    })
}

fn status(text: &str) -> ScriptStep {
    emit(HarnessEvent::Status { text: text.into() })
}

fn turn(body: Vec<ScriptStep>, settlements: usize) -> Vec<ScriptStep> {
    let mut steps = vec![
        ScriptStep::Submit(Admission::Accepted),
        emit(HarnessEvent::MessageDelta { text: "hel".into() }),
    ];
    steps.extend(body);
    steps.push(emit(HarnessEvent::MessageCompleted));
    steps.extend((0..settlements).map(|_| settled()));
    steps
}

fn full_turn() -> Vec<ScriptStep> {
    turn(
        vec![
            turn_started("native-turn-1"),
            tool_started("t1"),
            emit(HarnessEvent::ToolUpdated {
                call_id: "t1".into(),
                title: Some("Review the diff".into()),
                kind: None,
                status: Some("completed".into()),
                detail: Some("done".into()),
                preview: None,
                paths: Vec::new(),
                agent_model: None,
            }),
            agent_step("t1"),
            emit(HarnessEvent::ApprovalRequested {
                request_id: request("r1"),
                title: "ls".into(),
                kind: Some("execute".into()),
                call_id: None,
                preview: None,
            }),
            approval_resolved("r1"),
        ],
        1,
    )
}

fn steer(settlements: usize) -> Vec<ScriptStep> {
    turn(vec![ScriptStep::Steer(Admission::Accepted)], settlements)
}

fn compact(settlements: usize) -> Vec<ScriptStep> {
    let mut steps = vec![ScriptStep::Control(Ok(ControlOutcome::Compaction(
        Admission::Accepted,
    )))];
    steps.push(status("Compacted context"));
    steps.extend((0..settlements).map(|_| settled()));
    steps
}

fn question() -> Vec<ScriptStep> {
    turn(
        vec![
            emit(HarnessEvent::QuestionAsked {
                request_id: request("q1"),
                title: Some("Which file?".into()),
                questions: vec![UserQuestion {
                    id: "file".into(),
                    header: None,
                    prompt: "Which file?".into(),
                    multi_select: false,
                    allow_custom: true,
                    options: Vec::new(),
                }],
                call_id: Some("toolu_q".into()),
                auto_resolve_at: None,
            }),
            emit(HarnessEvent::QuestionUpdated {
                request_id: request("q1"),
                auto_resolve_at: Some(1_800_000_000_000),
            }),
            ScriptStep::Respond,
            emit(HarnessEvent::QuestionResolved {
                request_id: request("q1"),
                decision: QuestionDecision::Skipped,
            }),
        ],
        1,
    )
}

fn rewind(while_running: Result<ControlOutcome, HarnessError>) -> Vec<ScriptStep> {
    vec![
        ScriptStep::Submit(Admission::Accepted),
        turn_started("native-turn-1"),
        ScriptStep::Control(while_running),
        settled(),
        ScriptStep::Control(Ok(ControlOutcome::Rewound { resume: None })),
    ]
}

fn lost_resume(notice: bool) -> Vec<ScriptStep> {
    let mut steps = vec![ScriptStep::LoseResume(FreshReason::ConversationMissing)];
    if notice {
        steps.push(emit(HarnessEvent::Error {
            message: "The conversation was lost, so a new one started.".into(),
            continues: true,
            auth_required: false,
            unavailable: None,
        }));
    }
    steps.extend(turn(Vec::new(), 1));
    steps
}

fn running_turn() -> Result<ControlOutcome, HarnessError> {
    Err(HarnessError::Protocol {
        message: "a turn is running".into(),
    })
}

fn harness() -> ScriptedHarness {
    ScriptedHarness::new(Vec::new())
        .scenario("turn", full_turn())
        .scenario(
            "crash",
            vec![
                ScriptStep::Submit(Admission::Accepted),
                status("working"),
                ScriptStep::Exit {
                    code: Some(1),
                    signal: None,
                },
            ],
        )
        .scenario(
            "flood",
            vec![ScriptStep::Submit(Admission::Accepted), ScriptStep::Flood],
        )
        .scenario(
            "unacknowledged",
            vec![ScriptStep::Submit(Admission::Unknown {
                reason: "no acknowledgement".into(),
            })],
        )
        .scenario("steer", steer(1))
        .scenario("compact", compact(1))
        .scenario("question", question())
        .scenario("rewind", rewind(running_turn()))
        .scenario("park", turn(Vec::new(), 1))
        .scenario("resume", turn(Vec::new(), 1))
        .scenario("lost", lost_resume(true))
        .with_text_runs(
            TextRunSpec {
                timeout: Duration::from_secs(5),
                threads: false,
                default_model: None,
                borrowable: true,
                model_pick: None,
            },
            vec![
                TextStep::Emit(TextRunSignal::Event(HarnessEvent::MessageDelta {
                    text: "hello".into(),
                })),
                TextStep::Return(Ok("hello".into())),
            ],
        )
}

fn pi_shaped(harness: ScriptedHarness, fallback: bool) -> ScriptedHarness {
    let mut descriptor = harness.descriptor().clone();
    descriptor.capabilities.access_modes = vec![
        RuntimeMode::Supervised,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::FullAccess,
    ];
    descriptor.access_fallbacks = if fallback {
        vec![(RuntimeMode::Auto, RuntimeMode::Supervised)]
    } else {
        Vec::new()
    };
    harness.with_descriptor(descriptor)
}

async fn broken(harness: ScriptedHarness, invariant: Invariant) {
    broken_with(&harness, fixtures(), invariant).await;
}

async fn broken_with(harness: &dyn Harness, fixtures: ContractFixtures, invariant: Invariant) {
    let error = contract::run(harness, fixtures)
        .await
        .expect_err("the broken harness fails the suite");
    assert!(
        matches!(&error, ContractError::Violation { invariant: got, .. } if *got == invariant),
        "expected a {invariant:?} violation, got {error}"
    );
}

#[tokio::test]
async fn correct_harness_passes() {
    let report = contract::run(&harness(), fixtures())
        .await
        .expect("a correct harness passes");
    assert_eq!(
        report.checked,
        BTreeSet::from([
            Invariant::BoundFirst,
            Invariant::NoSettleOnOpen,
            Invariant::TurnSettlesOnce,
            Invariant::ExitedLast,
            Invariant::DeathFailsTurn,
            Invariant::WriteIsNotAcceptance,
            Invariant::SteerAddsNoTurn,
            Invariant::RequestsSettle,
            Invariant::SubagentParentKnown,
            Invariant::CompactIsOneTurn,
            Invariant::TurnStartedOncePerTurn,
            Invariant::DeadlineOnlyForOpenQuestion,
            Invariant::RewindOnlyWhileIdle,
            Invariant::AccessEnforced,
            Invariant::NoSettleOnResume,
            Invariant::LostResumeNotice,
            Invariant::ContinuityReported,
            Invariant::ImageSaved,
        ])
    );
    let skipped: BTreeSet<Invariant> = report.skipped.iter().map(|s| s.invariant).collect();
    assert_eq!(
        skipped,
        BTreeSet::from([
            Invariant::UnknownNotResent,
            Invariant::TerminateWhileFull,
            Invariant::CloseLeavesNoDescendant,
            Invariant::TextRunEnds,
            Invariant::ParkLeavesNoDescendant,
            Invariant::InPlaceKeepsProcess,
            Invariant::ReopenNotInPlace,
            Invariant::EnvScrubbed,
            Invariant::GrantReachesChild,
            Invariant::AccountApplied,
        ]),
        "a scripted harness has no process to watch: {:?}",
        report.skipped
    );
}

#[tokio::test]
async fn a_resumed_session_that_settles_twice_fails() {
    let harness = harness().scenario("resume", turn(Vec::new(), 2));
    broken(harness, Invariant::NoSettleOnResume).await;
}

#[tokio::test]
async fn a_lost_resume_without_its_notice_fails() {
    broken(
        harness().scenario("lost", lost_resume(false)),
        Invariant::LostResumeNotice,
    )
    .await;
}

#[tokio::test]
async fn a_lost_resume_reported_as_resumed_fails() {
    let mut steps = lost_resume(true);
    steps.remove(0);
    broken(
        harness().scenario("lost", steps),
        Invariant::ContinuityReported,
    )
    .await;
}

#[tokio::test]
async fn a_resume_reported_as_fresh_fails() {
    let mut steps = vec![ScriptStep::LoseResume(FreshReason::OtherConversation)];
    steps.extend(turn(Vec::new(), 1));
    broken(
        harness().scenario("resume", steps),
        Invariant::ContinuityReported,
    )
    .await;
}

#[tokio::test]
async fn an_unsaved_generated_image_fails() {
    let image = emit(HarnessEvent::ImageGenerated {
        item_id: "img-1".into(),
        name: "chart".into(),
        alt: None,
        image: GeneratedImage::Inline {
            data: "iVBORw0KGgo=".into(),
        },
    });
    broken(
        harness().scenario("turn", turn(vec![image], 1)),
        Invariant::ImageSaved,
    )
    .await;
}

#[tokio::test]
async fn a_saved_generated_image_passes() {
    let image = emit(HarnessEvent::ImageGenerated {
        item_id: "img-1".into(),
        name: "chart".into(),
        alt: None,
        image: GeneratedImage::Saved {
            blob_id: "0b0e7d6c-1f7c-4a5e-9a59-2f4f3c8a1d2e".into(),
            mime_type: "image/png".into(),
            size: 8,
        },
    });
    let report = contract::run(
        &harness().scenario("turn", turn(vec![image], 1)),
        fixtures(),
    )
    .await
    .expect("a saved image passes");
    assert!(report.checked.contains(&Invariant::ImageSaved));
}

#[tokio::test]
async fn turn_settled_twice_fails() {
    let harness = harness().scenario("turn", turn(Vec::new(), 2));
    broken(harness, Invariant::TurnSettlesOnce).await;
}

#[tokio::test]
async fn output_after_the_settle_fails() {
    let mut late = turn(Vec::new(), 1);
    late.push(status("still going"));
    broken(harness().scenario("turn", late), Invariant::TurnSettlesOnce).await;
}

#[tokio::test]
async fn settling_during_open_fails() {
    let mut opening = vec![settled()];
    opening.extend(turn(Vec::new(), 1));
    broken(
        harness().scenario("turn", opening),
        Invariant::NoSettleOnOpen,
    )
    .await;
}

#[tokio::test]
async fn a_second_bound_after_events_passes() {
    let rebound = turn(
        vec![ScriptStep::Emit(HarnessSignal::Bound {
            resume: ResumeRef("native-turn-forked".into()),
            model: None,
            transcript: None,
        })],
        1,
    );
    let report = contract::run(&harness().scenario("turn", rebound), fixtures())
        .await
        .expect("a repeated Bound passes");
    assert!(report.checked.contains(&Invariant::BoundFirst));
}

#[tokio::test]
async fn never_exited_fails() {
    broken(harness().without_exited(), Invariant::ExitedLast).await;
}

#[tokio::test]
async fn steer_with_a_second_settle_fails() {
    broken(
        harness().scenario("steer", steer(2)),
        Invariant::SteerAddsNoTurn,
    )
    .await;
}

#[tokio::test]
async fn resolving_an_unknown_request_fails() {
    let harness = harness().scenario("turn", turn(vec![approval_resolved("nope")], 1));
    broken(harness, Invariant::RequestsSettle).await;
}

#[tokio::test]
async fn agent_step_under_an_unknown_call_fails() {
    let harness = harness().scenario("turn", turn(vec![agent_step("ghost")], 1));
    broken(harness, Invariant::SubagentParentKnown).await;
}

#[tokio::test]
async fn compaction_settled_twice_fails() {
    broken(
        harness().scenario("compact", compact(2)),
        Invariant::CompactIsOneTurn,
    )
    .await;
}

#[tokio::test]
async fn two_turn_ids_in_one_turn_fail() {
    let harness = harness().scenario("turn", turn(vec![turn_started("a"), turn_started("b")], 1));
    broken(harness, Invariant::TurnStartedOncePerTurn).await;
}

#[tokio::test]
async fn a_deadline_for_an_unknown_question_fails() {
    let deadline = emit(HarnessEvent::QuestionUpdated {
        request_id: request("ghost"),
        auto_resolve_at: Some(1_800_000_000_000),
    });
    let harness = harness().scenario("turn", turn(vec![deadline], 1));
    broken(harness, Invariant::DeadlineOnlyForOpenQuestion).await;
}

#[tokio::test]
async fn a_rewind_accepted_mid_turn_fails() {
    let harness = harness().scenario(
        "rewind",
        rewind(Ok(ControlOutcome::Rewound { resume: None })),
    );
    broken(harness, Invariant::RewindOnlyWhileIdle).await;
}

#[tokio::test]
async fn a_text_run_that_keeps_sending_fails() {
    let harness = harness().then_text(vec![TextStep::Linger, TextStep::Return(Ok("hello".into()))]);
    broken(harness, Invariant::TextRunEnds).await;
}

#[tokio::test]
async fn access_fallbacks_missing_auto_fail() {
    broken(pi_shaped(harness(), false), Invariant::AccessEnforced).await;
}

#[tokio::test]
async fn a_fixture_opened_with_an_unenforced_mode_fails() {
    let mut fixtures = fixtures();
    fixtures.turn.request.config.runtime_mode = RuntimeMode::Auto;
    broken_with(
        &pi_shaped(harness(), true),
        fixtures,
        Invariant::AccessEnforced,
    )
    .await;
}

#[tokio::test]
async fn pi_shape_with_its_fallback_passes() {
    let report = contract::run(&pi_shaped(harness(), true), fixtures())
        .await
        .expect("Pi's shape passes");
    assert!(report.checked.contains(&Invariant::AccessEnforced));
}

mod parking {

    use std::sync::Arc;

    use async_trait::async_trait;
    use minicode_harness::api::{
        ExitReceipt, HarnessDescriptor, HarnessSession, InteractionReply, OpenedSession,
        ParkReceipt, SessionControl, SteerInput, SteerOutcome, TextRunner, TurnInput,
    };
    use minicode_platform::process::{CommandSpec, SupervisedChild};
    use minicode_testkit::scenario::LOG_ENV;

    use super::*;
    use crate::support::FAKE;
    use crate::support::sandbox::Sandbox;

    struct Parking {
        inner: ScriptedHarness,
        sandbox: Sandbox,
        leak: bool,
    }

    impl Parking {
        fn new(leak: bool) -> Self {
            let sandbox = Sandbox::new();
            std::fs::write(
                sandbox.root().join("park.jsonl"),
                r#"{"spawn_grandchild": {"setsid": true}}"#,
            )
            .expect("write the park scenario");
            Self {
                inner: harness(),
                sandbox,
                leak,
            }
        }

        fn log(&self) -> PathBuf {
            self.sandbox.root().join("park.log")
        }

        fn fixtures(&self) -> ContractFixtures {
            let mut fixtures = fixtures();
            fixtures.park = Some(Fixture {
                fake_log: Some(self.log()),
                ..fixture("park")
            });
            fixtures
        }
    }

    #[async_trait]
    impl Harness for Parking {
        fn descriptor(&self) -> &HarnessDescriptor {
            self.inner.descriptor()
        }

        fn text_runner(&self) -> Option<&dyn TextRunner> {
            self.inner.text_runner()
        }

        async fn open(&self, req: OpenRequest) -> Result<OpenedSession, HarnessError> {
            let parked = req.env.0.get(std::ffi::OsStr::new(SCENARIO_ENV))
                == Some(&std::ffi::OsString::from("park"));
            let opened = self.inner.open(req).await?;
            if !parked {
                return Ok(opened);
            }
            let mut env = self.sandbox.env();
            env.0.insert(
                SCENARIO_ENV.into(),
                self.sandbox.root().join("park.jsonl").into(),
            );
            env.0.insert(LOG_ENV.into(), self.log().into());
            let spec = CommandSpec {
                program: FAKE.into(),
                args: Vec::new(),
                cwd: self.sandbox.root().to_owned(),
                env,
            };
            let guard = crate::support::guard();
            let child = minicode_platform::process::spawn(spec, &guard).map_err(|e| {
                HarnessError::Spawn {
                    message: e.to_string(),
                }
            })?;
            let process = Some(child.identity().clone());
            Ok(OpenedSession {
                session: Arc::new(Parked {
                    inner: opened.session,
                    child: tokio::sync::Mutex::new(Some(child)),
                    leak: self.leak,
                }),
                signals: opened.signals,
                process,
                continuity: opened.continuity,
            })
        }
    }

    struct Parked {
        inner: Arc<dyn HarnessSession>,
        child: tokio::sync::Mutex<Option<SupervisedChild>>,
        leak: bool,
    }

    impl Parked {
        async fn terminate(&self) {
            if let Some(mut child) = self.child.lock().await.take() {
                child.terminate().await;
            }
        }
    }

    #[async_trait]
    impl HarnessSession for Parked {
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
            self.inner.control(op).await
        }
        async fn close(&self) -> ExitReceipt {
            self.terminate().await;
            self.inner.close().await
        }
        async fn park(&self) -> ParkReceipt {
            if !self.leak {
                self.terminate().await;
            }
            ParkReceipt {
                exit: self.inner.close().await,
                resume: None,
                empty: false,
            }
        }
    }

    #[tokio::test]
    async fn parking_that_ends_the_tree_passes() {
        let harness = Parking::new(false);
        let report = contract::run(&harness, harness.fixtures())
            .await
            .expect("a park that ends the tree passes");
        assert!(
            report.checked.contains(&Invariant::ParkLeavesNoDescendant),
            "{report:?}"
        );
    }

    #[tokio::test]
    async fn parking_that_leaves_the_tree_fails() {
        let harness = Parking::new(true);
        broken_with(
            &harness,
            harness.fixtures(),
            Invariant::ParkLeavesNoDescendant,
        )
        .await;
    }
}

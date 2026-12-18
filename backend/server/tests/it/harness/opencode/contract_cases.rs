use super::*;

fn every_case(lab: &Lab) -> ContractFixtures {
    let fixture = |slot: Slot| {
        let mut scenario = lab.scenario(slot.default());
        if slot.prompt() != "contract turn" {
            scenario = lab.prompting(&scenario, slot.prompt());
        }
        lab.slot_fixture(slot, &scenario, model(), Start::Fresh)
    };
    let resume = lab.prompting(&lab.scenario("16-resume-adopt"), "contract resume");
    let lost = lab.prompting(&lab.scenario("18-resume-gone"), "contract lost resume");
    let config = lab.scenario("25-config");
    let environment = lab.prompting(&lab.scenario("01-plain-turn"), "contract environment");
    let newer = TurnConfig {
        model: Some("openai/gpt-5.5".into()),
        ..model()
    };
    let variant = TurnConfig {
        model_settings: [("variant".to_owned(), "high".to_owned())].into(),
        ..newer.clone()
    };
    let edits = TurnConfig {
        runtime_mode: RuntimeMode::AutoAcceptEdits,
        ..variant.clone()
    };
    let turns = vec![
        (newer, None),
        (variant, None),
        (edits.clone(), None),
        (edits, Some("Operator context".to_owned())),
    ];
    let mut environment = lab.fixture("environment", &environment, model(), Start::Fresh);
    foreign_environment(
        &mut environment,
        &[("OPENCODE_PASSWORD", "inherited")],
        agent_grant(|name| lab.path(name)),
    );
    let unacknowledged = lab.scenario("03-unacknowledged");
    ContractFixtures {
        turn: fixture(Slot::Turn),
        crash: lab.crash(),
        flood: lab.flood(),
        unacknowledged: Some(lab.fixture("unacknowledged", &unacknowledged, model(), Start::Fresh)),
        steer: Some(fixture(Slot::Steer)),
        compact: Some(fixture(Slot::Compact)),
        question: Some(fixture(Slot::Question)),
        rewind: Some(fixture(Slot::Rewind)),
        text_run: Some(lab.text_run()),
        park: Some(fixture(Slot::Park)),
        resume: Some(lab.fixture("resume", &resume, model(), Start::Resume("ses_old"))),
        lost_resume: Some(lab.fixture("lost", &lost, model(), Start::Resume("ses_old"))),
        config: Some(ConfigFixture {
            fixture: lab.fixture("config", &config, model(), Start::Fresh),
            turns,
        }),
        environment: Some(environment),
        timeout: TIMEOUT,
    }
}

#[tokio::test]
async fn the_contract_rejects_an_http_resend_of_an_unknown_submit() {
    let lab = Lab::new();
    let mut harness = Driven::new(&lab, "unacknowledged", Action::Watch);
    harness.resend_unknown = true;
    let error = contract::run(&harness, every_case(&lab))
        .await
        .expect_err("HTTP resend rejected");
    assert!(
        matches!(
            error,
            ContractError::Violation {
                invariant: Invariant::UnknownNotResent,
                ..
            }
        ),
        "{error:?}"
    );
    let deliveries = requests(&scenario::read_log(&lab.path("unacknowledged.log")).expect("log"))
        .iter()
        .filter(|r| r.body.to_string().contains("contract unacknowledged"))
        .count();
    assert_eq!(
        deliveries, 2,
        "both HTTP deliveries actually reached the fake"
    );
}

#[tokio::test]
async fn every_case_holds() {
    let lab = Lab::new();
    let harness = Driven::new(&lab, "none", Action::Watch);
    let report = contract::run(&harness, every_case(&lab))
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_full_report(&report);
    let skipped = skips(&report);
    assert_eq!(
        skipped,
        [
            (Case::Config, Invariant::ReopenNotInPlace),
            (Case::Environment, Invariant::AccountApplied),
        ],
        "{:?}",
        report.skipped
    );
    assert_checked(
        &report,
        &[
            Invariant::NoSettleOnResume,
            Invariant::LostResumeNotice,
            Invariant::ContinuityReported,
            Invariant::InPlaceKeepsProcess,
            Invariant::EnvScrubbed,
        ],
    );
    let config = scenario::read_log(&lab.path("config.log")).expect("config log");
    assert_eq!(starts(&config).len(), 1, "a config turn started a server");
    let environment = scenario::read_log(&lab.path("environment.log")).expect("environment log");
    for (_, env) in starts(&environment) {
        assert_ne!(
            env.get("OPENCODE_PASSWORD").map(String::as_str),
            Some("inherited")
        );
    }
}

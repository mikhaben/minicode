use std::sync::Arc;

use async_trait::async_trait;
use minicode_harness::api::{
    AccountEnv, Admission, ControlOutcome, ExitReceipt, Harness, HarnessDescriptor, HarnessError,
    HarnessSession, InteractionReply, OpenRequest, OpenedSession, ParkReceipt, SessionControl,
    SteerInput, SteerOutcome, TextRunner, TurnConfig, TurnInput,
};
use minicode_protocol::sessions::RequestId;
use minicode_testkit::contract::{self, ContractError, ContractFixtures, Invariant};

use super::claude::{Lab, every_case};

#[derive(Clone, Copy)]
enum Break {
    Nothing,
    DropAccount,
    DropGrant,
    IgnoreTurnConfig,
}

struct Broken {
    inner: Box<dyn Harness>,
    descriptor: HarnessDescriptor,
    broken: Break,
}

impl Broken {
    fn new(broken: Break) -> Self {
        let inner = minicode_integrations::claude::harness();
        let descriptor = inner.descriptor().clone();
        Self {
            inner,
            descriptor,
            broken,
        }
    }
}

#[async_trait]
impl Harness for Broken {
    fn descriptor(&self) -> &HarnessDescriptor {
        &self.descriptor
    }

    fn text_runner(&self) -> Option<&dyn TextRunner> {
        self.inner.text_runner()
    }

    fn account_env(&self) -> Option<&dyn AccountEnv> {
        self.inner.account_env()
    }

    async fn open(&self, mut req: OpenRequest) -> Result<OpenedSession, HarnessError> {
        match self.broken {
            Break::DropAccount => req.account = None,
            Break::DropGrant => req.grant = None,
            Break::Nothing | Break::IgnoreTurnConfig => {}
        }
        let config = req.config.clone();
        let instructions = req.instructions.clone();
        let opened = self.inner.open(req).await?;
        if !matches!(self.broken, Break::IgnoreTurnConfig) {
            return Ok(opened);
        }
        Ok(OpenedSession {
            session: Arc::new(Stale {
                inner: opened.session,
                config,
                instructions,
            }),
            ..opened
        })
    }
}

struct Stale {
    inner: Arc<dyn HarnessSession>,
    config: TurnConfig,
    instructions: Option<String>,
}

#[async_trait]
impl HarnessSession for Stale {
    async fn submit(&self, input: TurnInput) -> Admission {
        self.inner
            .submit(TurnInput {
                config: self.config.clone(),
                instructions: self.instructions.clone(),
                ..input
            })
            .await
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
    async fn park(&self) -> ParkReceipt {
        self.inner.park().await
    }
    async fn close(&self) -> ExitReceipt {
        self.inner.close().await
    }
}

enum Keep {
    Config,
    Environment,
}

fn only(lab: &Lab, keep: Keep) -> ContractFixtures {
    let mut fixtures = every_case(lab);
    fixtures.steer = None;
    fixtures.compact = None;
    fixtures.question = None;
    fixtures.text_run = None;
    fixtures.park = None;
    fixtures.resume = None;
    fixtures.lost_resume = None;
    match keep {
        Keep::Config => fixtures.environment = None,
        Keep::Environment => fixtures.config = None,
    }
    fixtures
}

async fn fails(harness: &dyn Harness, fixtures: ContractFixtures, invariant: Invariant) {
    let error = contract::run(harness, fixtures)
        .await
        .expect_err("the broken harness fails the suite");
    assert!(
        matches!(&error, ContractError::Violation { invariant: got, .. } if *got == invariant),
        "expected a {invariant:?} violation, got {error}"
    );
}

#[tokio::test]
async fn a_model_said_to_change_in_place_that_restarts_fails() {
    let lab = Lab::new();
    let mut harness = Broken::new(Break::Nothing);
    harness.descriptor.in_place.model = true;
    fails(
        &harness,
        only(&lab, Keep::Config),
        Invariant::InPlaceKeepsProcess,
    )
    .await;
}

#[tokio::test]
async fn a_reopen_change_applied_in_place_fails() {
    let lab = Lab::new();
    let harness = Broken::new(Break::IgnoreTurnConfig);
    fails(
        &harness,
        only(&lab, Keep::Config),
        Invariant::ReopenNotInPlace,
    )
    .await;
}

#[tokio::test]
async fn an_inherited_herdr_variable_fails() {
    let lab = Lab::new();
    let harness = Broken::new(Break::Nothing);
    let mut fixtures = only(&lab, Keep::Environment);
    let environment = fixtures.environment.as_mut().expect("the environment case");
    environment
        .request
        .env
        .0
        .insert("HERDR_PANE_ID".into(), "pane-1".into());
    fails(&harness, fixtures, Invariant::EnvScrubbed).await;
}

#[tokio::test]
async fn a_dropped_grant_fails() {
    let lab = Lab::new();
    let harness = Broken::new(Break::DropGrant);
    fails(
        &harness,
        only(&lab, Keep::Environment),
        Invariant::GrantReachesChild,
    )
    .await;
}

#[tokio::test]
async fn an_ignored_account_place_fails() {
    let lab = Lab::new();
    let harness = Broken::new(Break::DropAccount);
    fails(
        &harness,
        only(&lab, Keep::Environment),
        Invariant::AccountApplied,
    )
    .await;
}

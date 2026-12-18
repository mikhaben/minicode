use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_harness::admission::OccupantOwner;
use minicode_harness::api::{
    AccountBinding, Admission, ControlOutcome, FreshReason, Harness, HarnessError, HarnessEvent,
    HarnessSignal, OpenRequest, ResumeRef, SessionControl, TurnOutcome,
};
use minicode_kernel::Clock;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::sessions::{
    Block, Compaction, CompactionOrigin, HandoffReason, HostSession, NoticeKind, QueuePause,
    QueueStatus, RequestId, RuntimeMode, Session, SessionStatus, SessionsCancel, SessionsCompact,
    SessionsConfigure, SessionsCreate, SessionsDraft, SessionsEditLastTurn,
    SessionsKeepQuestionOpen, SessionsQueueResume, SessionsRemoveDraft, SessionsSend, TurnState,
    UserBlock, UserQuestion,
};
use minicode_protocol::{HarnessId, Method};
use minicode_sessions::core::SessionLauncher;
use minicode_sessions::core::configure::AppliedConfig;
use minicode_testkit::{Call, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Engine, Fixture, Launcher, start_with};
use super::{ask_approval, awaits_approval, completed, opens, refused, run, submits};

mod configure;
mod edit_recovery;
mod edits;
mod handoffs;
mod messages;

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn emit(event: HarnessEvent) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(event))
}

fn controls(calls: &[Call]) -> Vec<&SessionControl> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Control { op, .. } => Some(op),
            _ => None,
        })
        .collect()
}

fn idle(value: &HostSession) -> bool {
    value.status == SessionStatus::Idle
}

fn users(value: &HostSession) -> Vec<UserBlock> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(user.clone()),
            _ => None,
        })
        .collect()
}

fn texts(value: &HostSession) -> Vec<String> {
    value
        .session
        .blocks
        .iter()
        .map(|block| match &**block {
            Block::User(user) => user.text.clone(),
            Block::Assistant(assistant) => assistant.text.clone(),
            Block::System(system) => system.text.clone(),
            other => format!("{other:?}"),
        })
        .collect()
}

struct Harnesses {
    scripted: Vec<ScriptedHarness>,
    account: Arc<Mutex<Option<String>>>,
    base: Launcher,
}

impl Harnesses {
    fn account(&self) -> Option<String> {
        self.account
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl SessionLauncher for Harnesses {
    fn harness(&self, id: HarnessId) -> Option<Arc<dyn Harness>> {
        let scripted = self
            .scripted
            .iter()
            .find(|harness| harness.descriptor().id == id)?;
        Some(Arc::new(scripted.clone()))
    }

    fn registered(&self) -> Vec<Arc<dyn Harness>> {
        self.scripted
            .iter()
            .map(|harness| Arc::new(harness.clone()) as Arc<dyn Harness>)
            .collect()
    }

    fn open_request(
        &self,
        session: &Session,
        resume: Option<ResumeRef>,
        owner: OccupantOwner,
    ) -> BoxFuture<'_, Result<OpenRequest, BackendError>> {
        let account = self.account();
        let request = self.base.open_request(session, resume, owner);
        async move {
            let mut request = request.await?;
            request.account = account.map(|place_id| AccountBinding {
                account_id: None,
                resume: None,
                usage: None,
                place_id,
                folder: None,
                oauth_token: None,
            });
            Ok(request)
        }
        .boxed()
    }

    fn applied_config(
        &self,
        session: &Session,
    ) -> BoxFuture<'_, Result<AppliedConfig, BackendError>> {
        let account = self.account();
        let applied = self.base.applied_config(session);
        async move {
            Ok(AppliedConfig {
                account,
                ..applied.await?
            })
        }
        .boxed()
    }
}

async fn boot(harnesses: Vec<ScriptedHarness>) -> (Engine, Arc<Mutex<Option<String>>>) {
    let fixture = Fixture::new().await;
    let account = Arc::new(Mutex::new(None));
    let launcher = Arc::new(Harnesses {
        scripted: harnesses.clone(),
        account: Arc::clone(&account),
        base: Launcher {
            harness: harnesses[0].clone(),
            also: Vec::new(),
            state_dir: fixture.sandbox.root().join("harness"),
        },
    });
    let started = start_with(&fixture, launcher, Clock::system(), Default::default()).await;
    let engine = Engine {
        fixture,
        fence: started.fence,
        clients: started.clients,
        paths: started.paths,
        harness: harnesses[0].clone(),
        module: started.module,
        organization: started.organization,
        workers: started.workers,
    };
    (engine, account)
}

fn scripted(id: HarnessId, script: Vec<ScriptStep>) -> ScriptedHarness {
    let harness = ScriptedHarness::new(script);
    let mut descriptor = harness.descriptor().clone();
    descriptor.id = id;
    harness.with_descriptor(descriptor)
}

async fn approve(engine: &Engine, session: &str, request: &str) {
    let run = engine.fixture.find(session).await.unwrap().run_id.unwrap();
    let params = json!({ "sessionId": session, "runId": run, "requestId": request,
        "decision": "allow" });
    engine
        .command("sessions.approve", &format!("approve-{request}"), params)
        .await
        .unwrap();
}

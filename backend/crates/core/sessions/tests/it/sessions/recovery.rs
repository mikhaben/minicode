use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_harness::admission::OccupantOwner;
use minicode_harness::api::{Admission, Harness, OpenRequest, ResumeRef};
use minicode_kernel::Clock;
use minicode_kernel::ManualClock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::sessions::{
    Block, HostSession, NoticeKind, QueueStatus, QueuedMessage, Session, SessionStatus,
    SessionsCancel, TurnState, UserBlock,
};
use minicode_protocol::{HarnessId, Method};
use minicode_runtime::{ReserveOutcome, WorkFence};
use minicode_sessions::core::SessionLauncher;
use minicode_sessions::core::configure::AppliedConfig;
use minicode_sessions::store::SaveEvent;
use minicode_sessions::text_runs::TextRunPlace;
use minicode_testkit::{Call, ScriptStep, ScriptedHarness};
use serde_json::json;
use tokio::sync::Notify;

use super::{Engine, Fixture, Launcher, fields, start_with};
use super::{completed, submits};

mod boot;
mod continues;
mod rejections;
mod steers;

const INTERRUPTED: &str = "Turn interrupted when the backend stopped.";
const CONTINUE: &str = "Continue from where you left off.";

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn first_user(value: &HostSession) -> UserBlock {
    match &*value.session.blocks[0] {
        Block::User(user) => user.clone(),
        other => panic!("expected the user block first, got {other:?}"),
    }
}

async fn boot_settled(engine: &Engine, session: &str) {
    let params = json!({ "sessionId": session, "runId": "none" });
    let probe = engine.command(SessionsCancel::NAME, "probe", params).await;
    assert_eq!(probe.unwrap_err().code, ErrorCode::Conflict);
}

async fn crashed(fixture: &Fixture, id: &str, conversation: Option<&str>) {
    let saved_at = minicode_kernel::now_ms();
    let mut value = fixture.session(
        id,
        vec![Block::User(UserBlock {
            id: format!("{id}-user"),
            text: "Work".to_owned(),
            attachments: Vec::new(),
            started_at: Some(saved_at - 2_000),
            duration_ms: None,
            turn_model: None,
            provider_turn_id: None,
            turn_metrics: None,
            ..UserBlock::default()
        })],
    );
    value.status = SessionStatus::Running;
    value.run_id = Some("crashed".to_owned());
    value.session.busy = true;
    value.updated_at = saved_at;
    value.session.provider_session_id = conversation.map(str::to_owned);
    fixture
        .save(&value, None, fields(), SaveEvent::Changed)
        .await;
}

struct HeldOpen {
    base: Launcher,
    held: Mutex<String>,
    entered: Notify,
    release: Notify,
}

impl SessionLauncher for HeldOpen {
    fn harness(&self, id: HarnessId) -> Option<Arc<dyn Harness>> {
        self.base.harness(id)
    }

    fn registered(&self) -> Vec<Arc<dyn Harness>> {
        self.base.registered()
    }

    fn open_request(
        &self,
        session: &Session,
        resume: Option<ResumeRef>,
        owner: OccupantOwner,
    ) -> BoxFuture<'_, Result<OpenRequest, BackendError>> {
        let held = *self.held.lock().unwrap_or_else(PoisonError::into_inner) == session.id;
        let request = self.base.open_request(session, resume, owner);
        async move {
            if held {
                self.entered.notify_one();
                self.release.notified().await;
            }
            request.await
        }
        .boxed()
    }

    fn applied_config(
        &self,
        session: &Session,
    ) -> BoxFuture<'_, Result<AppliedConfig, BackendError>> {
        self.base.applied_config(session)
    }

    fn text_run_place(&self, id: HarnessId) -> BoxFuture<'_, Result<TextRunPlace, BackendError>> {
        self.base.text_run_place(id)
    }
}

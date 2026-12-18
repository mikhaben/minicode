use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use minicode_harness::api::{
    Continuity, HarnessError, HarnessSession, HarnessSignal, InteractionReply, OpenedSession,
    SIGNAL_CHANNEL_CAPACITY, SessionControl, SteerInput, TextRunRequest, TextRunSignal, TextRunner,
    UserQuestionReply,
};
use minicode_kernel::ProcessIdentity;
use minicode_protocol::sessions::RequestId;
use tokio::sync::mpsc;

#[derive(Default)]
pub(super) struct Recorded {
    pub(super) signals: Vec<HarnessSignal>,
    pub(super) process: Option<ProcessIdentity>,
    pub(super) continuity: Option<Continuity>,
    pub(super) calls: Vec<String>,
    pub(super) text_signals: Vec<TextRunSignal>,
    pub(super) text_outcome: Option<Result<String, HarnessError>>,
}

#[derive(Clone, Default)]
pub(super) struct Recorder(Arc<Mutex<Recorded>>);

impl Recorder {
    pub(super) fn lock(&self) -> MutexGuard<'_, Recorded> {
        self.0.lock().expect("recorded")
    }

    pub(super) fn take(&self) -> Recorded {
        std::mem::take(&mut *self.lock())
    }

    pub(super) fn opened<F, Fut>(&self, opened: OpenedSession, forward: F) -> OpenedSession
    where
        F: FnOnce(mpsc::Receiver<HarnessSignal>, mpsc::Sender<HarnessSignal>) -> Fut,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.lock().process = opened.process.clone();
        self.lock().continuity = Some(opened.continuity);
        let (outer, signals) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
        let mut inner = opened.signals;
        while let Ok(signal) = inner.try_recv() {
            self.lock().signals.push(signal.clone());
            let _ = outer.try_send(signal);
        }
        tokio::spawn(forward(inner, outer));
        OpenedSession {
            session: opened.session,
            signals,
            process: opened.process,
            continuity: opened.continuity,
        }
    }

    pub(super) async fn text_run(
        &self,
        runner: &dyn TextRunner,
        req: TextRunRequest,
        signals: mpsc::Sender<TextRunSignal>,
    ) -> Result<String, HarnessError> {
        let (inner, mut received) = mpsc::channel::<TextRunSignal>(SIGNAL_CHANNEL_CAPACITY);
        let recorded = self.clone();
        let forward = async move {
            while let Some(signal) = received.recv().await {
                recorded.lock().text_signals.push(signal.clone());
                let _ = signals.send(signal).await;
            }
        };
        let (outcome, ()) = tokio::join!(runner.run(req, inner), forward);
        self.lock().text_outcome = Some(outcome.clone());
        outcome
    }
}

pub(super) enum Call {
    Respond(RequestId, InteractionReply),
    RespondThenSteer(RequestId, InteractionReply),
    KeepOpenThenReply(RequestId, UserQuestionReply),
    Interrupt,
}

async fn perform(session: Arc<dyn HarnessSession>, call: Call) -> Vec<String> {
    let mut results = Vec::new();
    match call {
        Call::Respond(request, reply) => {
            results.push(format!(
                "respond: {:?}",
                session.respond(request, reply).await
            ));
        }
        Call::RespondThenSteer(request, reply) => {
            results.push(format!(
                "respond: {:?}",
                session.respond(request, reply).await
            ));
            let steer = SteerInput {
                text: "after the withdrawal".into(),
                attachments: Vec::new(),
            };
            results.push(format!("steer: {:?}", session.steer(steer).await));
        }
        Call::KeepOpenThenReply(request, reply) => {
            let keep = SessionControl::KeepQuestionOpen {
                request_id: request.clone(),
            };
            results.push(format!("keep: {:?}", session.control(keep).await));
            let reply = InteractionReply::Answer(reply);
            results.push(format!(
                "respond: {:?}",
                session.respond(request, reply).await
            ));
        }
        Call::Interrupt => {
            results.push(format!("interrupt: {:?}", session.interrupt().await));
        }
    }
    results
}

pub(super) struct Relay {
    pub(super) hold_settled: bool,
    pub(super) interrupt_in_line: bool,
}

pub(super) async fn relay(
    mut inner: mpsc::Receiver<HarnessSignal>,
    outer: mpsc::Sender<HarnessSignal>,
    session: Weak<dyn HarnessSession>,
    recorded: Recorder,
    relay: Relay,
    mut pick: impl FnMut(&HarnessSignal) -> Option<Call>,
) {
    let mut held = None;
    while let Some(signal) = inner.recv().await {
        recorded.lock().signals.push(signal.clone());
        if let (Some(call), Some(session)) = (pick(&signal), session.upgrade()) {
            if relay.interrupt_in_line && matches!(call, Call::Interrupt) {
                let results = perform(session, call).await;
                recorded.lock().calls.extend(results);
            } else {
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    let results = perform(session, call).await;
                    recorded.lock().calls.extend(results);
                });
            }
        }
        if relay.hold_settled && matches!(signal, HarnessSignal::TurnSettled { .. }) {
            held = Some(signal);
            continue;
        }
        for signal in held.take().into_iter().chain([signal]) {
            if outer.send(signal).await.is_err() {
                return;
            }
        }
    }
    if let Some(signal) = held {
        let _ = outer.send(signal).await;
    }
}

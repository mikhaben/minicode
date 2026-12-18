use std::future::Future;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::api::stream_text::join_stream_text;
use crate::api::{
    Admission, HarnessError, HarnessEvent, HarnessSession, HarnessSignal, TextRunSignal,
    TurnConfig, TurnInput, TurnOutcome,
};

pub async fn bounded<T>(
    timeout: Duration,
    cancel: &CancellationToken,
    what: &'static str,
    work: impl Future<Output = Result<T, HarnessError>>,
) -> Result<T, HarnessError> {
    let mut work = std::pin::pin!(work);
    let outcome = match tokio::time::timeout(timeout, &mut work).await {
        Ok(outcome) => outcome,
        Err(_) => {
            cancel.cancel();
            let _ = work.await;
            return Err(HarnessError::TimedOut {
                what,
                after: timeout,
            });
        }
    };
    if cancel.is_cancelled() {
        return Err(HarnessError::Cancelled);
    }
    outcome
}

const TURN_ID: &str = "text-run";

pub async fn one_turn<F, Fut>(
    session: &dyn HarnessSession,
    signals: &mut mpsc::Receiver<HarnessSignal>,
    prompt: String,
    config: TurnConfig,
    out: &mpsc::Sender<TextRunSignal>,
    report_thread: bool,
    policy: F,
) -> Result<String, HarnessError>
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = Result<String, HarnessError>>,
{
    let input = TurnInput {
        run_id: TURN_ID.into(),
        text: prompt,
        attachments: Vec::new(),
        config,
        instructions: None,
        objectives: None,
    };
    let outcome = match session.submit(input).await {
        Admission::Accepted => match collect(signals, out, report_thread).await {
            Ok(text) => policy(text).await,
            Err(error) => Err(error),
        },
        Admission::Rejected {
            cause: Some(cause), ..
        } => Err(cause),
        Admission::Rejected { reason, .. } | Admission::Unknown { reason } => {
            Err(HarnessError::Failed { message: reason })
        }
    };
    session.close().await;
    outcome
}

async fn collect(
    signals: &mut mpsc::Receiver<HarnessSignal>,
    out: &mpsc::Sender<TextRunSignal>,
    report_thread: bool,
) -> Result<String, HarnessError> {
    let mut text = String::new();
    while let Some(signal) = signals.recv().await {
        match signal {
            HarnessSignal::Bound { resume, .. } if report_thread => {
                let _ = out.send(TextRunSignal::Thread(resume.0)).await;
            }
            HarnessSignal::Event(event) => {
                if let HarnessEvent::MessageDelta { text: delta } = &event {
                    text = join_stream_text(&text, delta);
                }
                let _ = out.send(TextRunSignal::Event(event)).await;
            }
            HarnessSignal::TurnSettled { outcome } => {
                return match outcome {
                    TurnOutcome::Completed => Ok(text),
                    TurnOutcome::Cancelled => Err(HarnessError::Cancelled),
                    TurnOutcome::Failed {
                        message,
                        auth_required: true,
                        ..
                    } => Err(HarnessError::NotAuthenticated { hint: message }),
                    TurnOutcome::Failed { message, .. } => Err(HarnessError::Failed { message }),
                    TurnOutcome::FailedBy { cause, .. } => Err(cause),
                };
            }
            HarnessSignal::Exited { .. } => break,
            HarnessSignal::Bound { .. }
            | HarnessSignal::InputLifecycle { .. }
            | HarnessSignal::InputCapability { .. }
            | HarnessSignal::TurnStarted { .. }
            | HarnessSignal::BackgroundFinished { .. }
            | HarnessSignal::NativeAgent(_)
            | HarnessSignal::ExecutionState { .. } => {}
        }
    }
    Err(HarnessError::Closed)
}

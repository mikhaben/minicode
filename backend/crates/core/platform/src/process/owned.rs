use std::io;
use std::sync::{Arc, Mutex, PoisonError};

use futures::future::BoxFuture;
use tokio::net::unix::pipe::Receiver;
use tokio::sync::{mpsc, watch};
use tracing::Instrument;

use super::{ExitInfo, startup, unix};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{LogCause, ProcessIdentity, SpawnRetention, StopSpawn};

#[derive(Clone)]
pub(super) struct Liveness(Arc<Mutex<Option<io::PipeWriter>>>);

impl Liveness {
    pub(super) fn close(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
    }
}

pub(super) struct GuardedCore {
    identity: ProcessIdentity,
    child: tokio::process::Child,
    exit: Option<ExitInfo>,
    parent: Liveness,
    done: Receiver,
    receipt: Vec<u8>,
}

impl GuardedCore {
    pub(super) fn new(
        child: tokio::process::Child,
        identity: ProcessIdentity,
        parent: io::PipeWriter,
        done: Receiver,
    ) -> GuardedCore {
        GuardedCore {
            identity,
            child,
            exit: None,
            parent: Liveness(Arc::new(Mutex::new(Some(parent)))),
            done,
            receipt: Vec::new(),
        }
    }

    pub(super) fn liveness(&self) -> Liveness {
        self.parent.clone()
    }

    pub(super) async fn wait_checked(&mut self) -> io::Result<ExitInfo> {
        if let Some(exit) = self.exit {
            return Ok(exit);
        }
        let observed = unix::wait_unreaped(self.identity.pid).await;
        let receipt = match &observed {
            Ok(()) => startup::receive_done(&mut self.done, &mut self.receipt).await,
            Err(_) => Ok(()),
        };
        let cleanup = if observed.is_ok() {
            unix::settle_group_signal(unix::signal_checked(
                self.identity.pgid,
                true,
                crate::SIGKILL,
            ))
            .await
        } else {
            self.parent.close();
            Ok(())
        };
        let reaped = self.child.wait().await.map(unix::exit_info);
        self.exit = Some(reaped.as_ref().copied().unwrap_or_default());
        observed.and(receipt).and(cleanup).and(reaped)
    }

    pub(super) async fn terminate_checked(
        &mut self,
        escalate: impl Future<Output = ()>,
    ) -> io::Result<ExitInfo> {
        let stopped = if self.exit.is_none() {
            unix::stop_checked(&self.identity, || self.parent.close(), escalate).await
        } else {
            Ok(())
        };
        self.finish(stopped).await
    }

    pub(super) async fn kill_checked(&mut self) -> io::Result<ExitInfo> {
        let killed = if self.exit.is_none() {
            unix::kill_checked(&self.identity, || self.parent.close())
        } else {
            Ok(())
        };
        self.finish(killed).await
    }

    async fn finish(&mut self, stopped: io::Result<()>) -> io::Result<ExitInfo> {
        if stopped.is_err() {
            self.parent.close();
        }
        let reaped = self.wait_checked().await;
        stopped.and(reaped)
    }
}

impl Drop for GuardedCore {
    fn drop(&mut self) {
        if self.exit.is_none() {
            unix::drop_checked(&self.identity);
        }
        self.parent.close();
    }
}

pub(super) enum Control {
    Terminate,
    Kill,
}

#[derive(Clone)]
pub(super) struct Outcome {
    pub(super) exit: ExitInfo,
    pub(super) failure: Option<Arc<io::Error>>,
}

pub(super) type Done = watch::Receiver<Option<Outcome>>;

pub(super) fn start(
    core: GuardedCore,
    mut retention: Option<Box<dyn SpawnRetention>>,
    launch_id: String,
    noted: bool,
) -> (mpsc::UnboundedSender<Control>, Done) {
    let (controls, inbox) = mpsc::unbounded_channel();
    let (done, outcome) = watch::channel(None);
    if let Some(retention) = &mut retention {
        let stop = stop_spawn(core.identity.pid, controls.clone(), outcome.clone());
        retention.started(core.identity.clone(), stop);
    }
    let span = tracing::info_span!("launch", launch_id = launch_id.as_str());
    let started = tokio::time::Instant::now();
    tokio::spawn(
        own(core, inbox, retention, done, move |ended| {
            exited(ended, noted, started)
        })
        .instrument(span),
    );
    (controls, outcome)
}

pub(super) async fn completion(outcome: &mut Done) -> Option<Outcome> {
    match outcome.wait_for(Option::is_some).await {
        Ok(value) => value.clone(),
        Err(_) => None,
    }
}

struct Ended {
    pid: u32,
    exit: ExitInfo,
    by: &'static str,
    confirmed: bool,
}

fn exited(ended: &Ended, noted: bool, started: tokio::time::Instant) {
    let exit_class = match (ended.confirmed, ended.exit.code, ended.exit.signal) {
        (false, _, _) => "unconfirmed",
        (true, Some(0), _) => "ok",
        (true, Some(_), _) => "code",
        (true, None, Some(_)) => "signal",
        (true, None, None) => "unknown",
    };
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if noted {
        tracing::info!(
            event = "process.exited",
            outcome = exit_class,
            pid = ended.pid,
            exit_class,
            exit_code = ended.exit.code,
            signal = ended.exit.signal,
            ended_by = ended.by,
            duration_ms
        );
    } else {
        tracing::debug!(
            event = "process.exited",
            outcome = exit_class,
            pid = ended.pid,
            exit_class,
            exit_code = ended.exit.code,
            signal = ended.exit.signal,
            ended_by = ended.by,
            duration_ms
        );
    }
}

async fn own(
    mut core: GuardedCore,
    mut inbox: mpsc::UnboundedReceiver<Control>,
    retention: Option<Box<dyn SpawnRetention>>,
    done: watch::Sender<Option<Outcome>>,
    record: impl FnOnce(&Ended),
) {
    let observed = unix::wait_unreaped(core.identity.pid);
    tokio::pin!(observed);
    let mut listening = true;
    let mut by = "exit";
    let checked = loop {
        tokio::select! {
            _ = &mut observed => break core.wait_checked().await,
            control = inbox.recv(), if listening => match control {
                Some(Control::Terminate) => {
                    by = "terminate";
                    break core.terminate_checked(escalation(&mut inbox)).await;
                }
                Some(Control::Kill) => {
                    by = "kill";
                    break core.kill_checked().await;
                }
                None => {
                    listening = false;
                    core.parent.close();
                }
            },
        }
    };
    let failure = match checked {
        Ok(_) => {
            if let Some(retention) = retention {
                retention.exited();
            }
            None
        }
        Err(error) => {
            tracing::warn!(
                event = "process.unconfirmed",
                subsystem = "process",
                outcome = "failed",
                pid = core.identity.pid,
                error_kind = %error.cause(),
                "cannot confirm that the guarded process tree is gone; what it holds stays held \
                 until the daemon restarts: {error}"
            );
            Some(Arc::new(error))
        }
    };
    let ended = Ended {
        pid: core.identity.pid,
        exit: core.exit.unwrap_or_default(),
        by,
        confirmed: failure.is_none(),
    };
    record(&ended);
    done.send_replace(Some(Outcome {
        exit: core.exit.unwrap_or_default(),
        failure,
    }));
}

async fn escalation(inbox: &mut mpsc::UnboundedReceiver<Control>) {
    loop {
        match inbox.recv().await {
            Some(Control::Kill) => return,
            Some(Control::Terminate) => {}
            None => std::future::pending().await,
        }
    }
}

fn stop_spawn(pid: u32, controls: mpsc::UnboundedSender<Control>, outcome: Done) -> StopSpawn {
    Arc::new(move || -> BoxFuture<'static, Result<(), BackendError>> {
        let _ = controls.send(Control::Terminate);
        let mut outcome = outcome.clone();
        Box::pin(async move {
            match completion(&mut outcome).await {
                Some(Outcome { failure: None, .. }) => Ok(()),
                Some(Outcome {
                    failure: Some(error),
                    ..
                }) => Err(unconfirmed(pid, &error.to_string())),
                None => Err(unconfirmed(
                    pid,
                    "its owner ended before the exit was checked",
                )),
            }
        })
    })
}

fn unconfirmed(pid: u32, detail: &str) -> BackendError {
    BackendError::new(
        ErrorCode::Internal,
        format!("cannot confirm that process {pid} stopped: {detail}"),
    )
}

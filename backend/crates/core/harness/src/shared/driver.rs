use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;

use tokio::process::ChildStderr;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::jsonl::{HARNESS_LINE_BYTES, LineReader};
use super::line_client::CallError;
use super::output_tail::Tail;
use crate::api::{ExitReceipt, HarnessError, HarnessSignal};
use minicode_platform::process::{ExitInfo, SupervisedHandle};

pub async fn wait_exit(exit: &watch::Receiver<Option<ExitReceipt>>) -> ExitReceipt {
    let mut exit = exit.clone();
    exit.wait_for(Option::is_some)
        .await
        .ok()
        .and_then(|exit| *exit)
        .unwrap_or(ExitReceipt {
            code: None,
            signal: None,
        })
}

pub async fn end(
    exit: &watch::Sender<Option<ExitReceipt>>,
    signals: &mpsc::Sender<HarnessSignal>,
    receipt: ExitReceipt,
) {
    exit.send_replace(Some(receipt));
    let _ = signals
        .send(HarnessSignal::Exited {
            code: receipt.code,
            signal: receipt.signal,
        })
        .await;
}

pub trait Codec: Send {
    type Input: Send;

    fn next(&mut self) -> impl Future<Output = Option<Self::Input>> + Send;

    fn writer_failure(&self) -> Pin<Box<dyn Future<Output = CallError> + Send>> {
        Box::pin(std::future::pending())
    }

    fn failed(&mut self, error: HarnessError);

    fn watches_exit(&self) -> bool {
        false
    }

    fn handle(
        &mut self,
        input: Self::Input,
        out: &mut Outlet<'_>,
    ) -> impl Future<Output = bool> + Send;

    fn reaping(&mut self) {}

    fn draining(&mut self) -> impl Future<Output = ()> + Send {
        async {}
    }

    fn exited(&mut self, exit: ExitInfo, stopped: bool, tail: &Tail) -> Option<Vec<HarnessSignal>>;
}

pub struct Driven {
    pub handle: SupervisedHandle,
    pub stderr: ChildStderr,
    pub stop: CancellationToken,
    pub signals: mpsc::Sender<HarnessSignal>,
    pub tail: Tail,
}

pub struct Outlet<'a> {
    signals: &'a mpsc::Sender<HarnessSignal>,
    stop: &'a CancellationToken,
    unsent: &'a mut VecDeque<HarnessSignal>,
    pub tail: &'a mut Tail,
}

impl Outlet<'_> {
    pub async fn send(&mut self, signals: impl IntoIterator<Item = HarnessSignal>) -> bool {
        let mut signals = signals.into_iter();
        while let Some(signal) = signals.next() {
            let permit = tokio::select! {
                biased;
                () = self.stop.cancelled() => None,
                permit = self.signals.reserve() => match permit {
                    Ok(permit) => Some(permit),
                    Err(_) => return false,
                },
            };
            let Some(permit) = permit else {
                self.unsent.push_back(signal);
                self.unsent.extend(signals);
                return false;
            };
            permit.send(signal);
        }
        true
    }
}

pub async fn drive<C: Codec>(driven: Driven, mut codec: C) {
    let Driven {
        mut handle,
        stderr,
        stop,
        signals,
        mut tail,
    } = driven;
    let mut unsent = VecDeque::new();
    let end = {
        let mut out = Outlet {
            signals: &signals,
            stop: &stop,
            unsent: &mut unsent,
            tail: &mut tail,
        };
        pump(&mut codec, stderr, &stop, &mut out, &mut handle).await
    };
    codec.reaping();
    let mut stopped = matches!(end, PumpEnd::Stopped);
    let exit = if let PumpEnd::Exited(exit) = end {
        exit
    } else if stopped {
        handle.terminate().await
    } else {
        let waited = tokio::select! {
            biased;
            () = stop.cancelled() => None,
            exit = handle.wait() => Some(exit),
        };
        match waited {
            Some(exit) => exit,
            None => {
                stopped = true;
                handle.terminate().await
            }
        }
    };
    codec.draining().await;
    let Some(last) = codec.exited(exit, stopped, &tail) else {
        return;
    };
    let exited = HarnessSignal::Exited {
        code: exit.code,
        signal: exit.signal,
    };
    for signal in unsent.into_iter().chain(last).chain([exited]) {
        if signals.send(signal).await.is_err() {
            return;
        }
    }
}

enum PumpEnd {
    Stopped,
    Closed,
    Exited(ExitInfo),
}

async fn pump<C: Codec>(
    codec: &mut C,
    stderr: ChildStderr,
    stop: &CancellationToken,
    out: &mut Outlet<'_>,
    handle: &mut SupervisedHandle,
) -> PumpEnd {
    let mut stderr = LineReader::new(stderr, HARNESS_LINE_BYTES);
    let (mut codec_open, mut stderr_open) = (true, true);
    while codec_open || stderr_open {
        let failure = codec.writer_failure();
        let watches_exit = codec.watches_exit();
        let input = tokio::select! {
            biased;
            () = stop.cancelled() => return PumpEnd::Stopped,
            error = failure => {
                codec.failed(write_error(error));
                return PumpEnd::Stopped;
            },
            input = codec.next(), if codec_open => match input {
                Some(input) => Some(input),
                None => {
                    codec_open = false;
                    None
                }
            },
            line = stderr.next_line(), if stderr_open => {
                match line {
                    Ok(Some(Ok(line))) => out.tail.push(&String::from_utf8_lossy(line.bytes)),
                    Ok(Some(Err(too_long))) => out.tail.push(&format!("stderr {too_long}")),
                    Ok(None) | Err(_) => stderr_open = false,
                }
                None
            },
            exit = handle.wait(), if watches_exit => return PumpEnd::Exited(exit),
        };
        if let Some(input) = input
            && !codec.handle(input, out).await
        {
            return PumpEnd::Stopped;
        }
    }
    PumpEnd::Closed
}

pub fn write_error(error: CallError) -> HarnessError {
    match error {
        CallError::QueueFull(limit) | CallError::LimitExceeded(limit) => {
            HarnessError::LimitExceeded(limit)
        }
        other => HarnessError::Protocol {
            message: other.to_string(),
        },
    }
}

pub async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

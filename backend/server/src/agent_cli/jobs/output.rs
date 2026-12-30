use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_client::{CallError, Client};
use minicode_platform::process::relay::OutputTap;
use minicode_protocol::jobs::{JobLogAppendParams, JobsLogAppend};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;

use super::connect::{ConnectFailure, ConnectionTarget, connect_once};
use super::{RETRY_MAX, RETRY_START};

const CHUNK_BYTES: usize = 256 * 1024;
const BUFFER_BYTES: usize = 8 * 1024 * 1024;
const GATHER_WINDOW: Duration = Duration::from_millis(100);
const DRAIN_WINDOW: Duration = Duration::from_secs(5);

pub(super) struct OutputRecorder {
    tap: Arc<OutputTap>,
    buffer: Arc<OutputBuffer>,
    read_all: oneshot::Receiver<()>,
    sender: JoinHandle<()>,
}

impl OutputRecorder {
    pub(super) fn start(
        target: ConnectionTarget,
        job_id: String,
        tap: OutputTap,
    ) -> OutputRecorder {
        let tap = Arc::new(tap);
        let buffer = Arc::new(OutputBuffer::new(BUFFER_BYTES));
        let (read_all_tx, read_all) = oneshot::channel();
        let read_tap = Arc::clone(&tap);
        let read_buffer = Arc::clone(&buffer);
        std::thread::spawn(move || {
            let mut bytes = vec![0_u8; 64 * 1024];
            loop {
                match read_tap.read(&mut bytes) {
                    Ok(0) => break,
                    Ok(read) => read_buffer.push(&bytes[..read]),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            read_buffer.close();
            let _ = read_all_tx.send(());
        });
        let sender = tokio::spawn(send_output(target, job_id, Arc::clone(&buffer)));
        OutputRecorder {
            tap,
            buffer,
            read_all,
            sender,
        }
    }

    pub(super) async fn finish(self) {
        let OutputRecorder {
            tap,
            buffer,
            read_all,
            sender,
        } = self;
        tap.command_ended();
        let settled = async {
            let _ = read_all.await;
            let _ = sender.await;
        };
        if tokio::time::timeout(DRAIN_WINDOW, settled).await.is_err() && buffer.is_unsent() {
            let _ = writeln!(
                io::stderr(),
                "minicode: the job log is missing the end of this output; the daemon did not take it within {}s",
                DRAIN_WINDOW.as_secs()
            );
        }
    }
}

async fn send_output(target: ConnectionTarget, job_id: String, buffer: Arc<OutputBuffer>) {
    let mut client: Option<Client> = None;
    let mut offset = 0_u64;
    while let Some(chunk) = buffer.next().await {
        let params = JobLogAppendParams {
            app: None,
            job_id: job_id.clone(),
            offset,
            data_base64: BASE64.encode(&chunk),
        };
        match append(&target, &mut client, &params).await {
            Ok(()) => offset += chunk.len() as u64,
            Err(refusal) => {
                buffer.abandon();
                if let Some(message) = refusal {
                    let _ = writeln!(
                        io::stderr(),
                        "minicode: no more output goes to the job log: {message}"
                    );
                }
                return;
            }
        }
        buffer.sent();
        buffer.gather(GATHER_WINDOW).await;
    }
}

async fn append(
    target: &ConnectionTarget,
    client: &mut Option<Client>,
    params: &JobLogAppendParams,
) -> Result<(), Option<String>> {
    let mut backoff = RETRY_START;
    loop {
        if client.is_none() {
            match connect_once(target).await {
                Ok(connected) => *client = Some(connected),
                Err(ConnectFailure::Fatal(message)) => return Err(Some(message)),
                Err(ConnectFailure::Transient(_)) => {}
            }
        }
        if let Some(connected) = client.as_ref() {
            match connected.call::<JobsLogAppend>(params.clone()).await {
                Ok(_) => return Ok(()),
                Err(CallError::Server(error)) => {
                    let ended = error.reason.as_deref() == Some("job_not_running");
                    return Err((!ended).then_some(error.message));
                }
                Err(_) => *client = None,
            }
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(RETRY_MAX);
    }
}

struct OutputBuffer {
    limit: usize,
    state: Mutex<BufferState>,
    changed: Notify,
}

#[derive(Default)]
struct BufferState {
    pending: VecDeque<u8>,
    dropped: u64,
    sending: bool,
    closed: bool,
    abandoned: bool,
}

impl BufferState {
    fn take(&mut self) -> Option<Vec<u8>> {
        let chunk = if self.dropped > 0 {
            let dropped = std::mem::take(&mut self.dropped);
            format!("\n[minicode: {dropped} bytes of output are missing here; the job log could not keep up]\n").into_bytes()
        } else if self.pending.is_empty() {
            return None;
        } else {
            let take = self.pending.len().min(CHUNK_BYTES);
            self.pending.drain(..take).collect()
        };
        self.sending = true;
        Some(chunk)
    }
}

impl OutputBuffer {
    fn new(limit: usize) -> OutputBuffer {
        OutputBuffer {
            limit,
            state: Mutex::default(),
            changed: Notify::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, BufferState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, bytes: &[u8]) {
        {
            let mut state = self.state();
            if state.abandoned {
                return;
            }
            state.pending.extend(bytes);
            let excess = state.pending.len().saturating_sub(self.limit);
            state.pending.drain(..excess);
            state.dropped += excess as u64;
        }
        self.changed.notify_one();
    }

    fn close(&self) {
        self.state().closed = true;
        self.changed.notify_one();
    }

    fn abandon(&self) {
        let mut state = self.state();
        *state = BufferState {
            abandoned: true,
            ..BufferState::default()
        };
    }

    fn sent(&self) {
        self.state().sending = false;
    }

    fn is_unsent(&self) -> bool {
        let state = self.state();
        state.sending || state.dropped > 0 || !state.pending.is_empty()
    }

    async fn next(&self) -> Option<Vec<u8>> {
        loop {
            {
                let mut state = self.state();
                if let Some(chunk) = state.take() {
                    return Some(chunk);
                }
                if state.closed {
                    return None;
                }
            }
            self.changed.notified().await;
        }
    }

    async fn gather(&self, window: Duration) {
        let full = async {
            loop {
                {
                    let state = self.state();
                    if state.closed || state.pending.len() >= CHUNK_BYTES {
                        return;
                    }
                }
                self.changed.notified().await;
            }
        };
        let _ = tokio::time::timeout(window, full).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_full_buffer_keeps_the_newest_output_and_says_how_much_is_missing() {
        let buffer = OutputBuffer::new(4);
        buffer.push(b"abcdef");
        buffer.push(b"g");
        buffer.close();
        let marker = String::from_utf8(buffer.next().await.unwrap()).unwrap();
        assert!(marker.contains("3 bytes of output are missing"), "{marker}");
        assert_eq!(buffer.next().await.unwrap(), b"defg");
        assert_eq!(buffer.next().await, None);
    }

    #[tokio::test]
    async fn output_counts_as_unsent_until_the_daemon_has_it() {
        let buffer = OutputBuffer::new(64);
        buffer.push(b"end");
        assert_eq!(buffer.next().await.unwrap(), b"end");
        assert!(buffer.is_unsent());
        buffer.sent();
        assert!(!buffer.is_unsent());
    }
}

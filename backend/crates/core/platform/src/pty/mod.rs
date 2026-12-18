use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::oneshot;

use minicode_kernel::LimitExceeded;
use minicode_kernel::lock;

mod batch;
mod unix;

use batch::Batcher;
pub use unix::{PtyMaster, PtySlave};

const READ_CHUNK_BYTES: usize = 8192;
pub const OUTPUT_BATCH_BYTES: usize = 32 * 1024;
pub const OUTPUT_BATCH_DELAY: Duration = Duration::from_millis(8);
pub const MAX_PENDING_INPUT_BYTES: usize = 4 * 1024 * 1024;

const PENDING_INPUT_LIMIT: &str = "terminal_input_pending_bytes";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtySize {
    pub cols: u16,
    pub rows: u16,
}

impl PtySize {
    fn pack(self) -> u32 {
        (u32::from(self.cols) << 16) | u32::from(self.rows)
    }

    fn unpack(packed: u32) -> PtySize {
        PtySize {
            cols: (packed >> 16) as u16,
            rows: packed as u16,
        }
    }

    fn to_portable(self) -> portable_pty::PtySize {
        portable_pty::PtySize {
            rows: self.rows,
            cols: self.cols,
            pixel_width: 0,
            pixel_height: 0,
        }
    }
}

pub fn open(size: PtySize) -> Result<PtyPair, PtyError> {
    unix::open(size)
}

pub fn probe() -> Result<(), PtyError> {
    open(PtySize { cols: 80, rows: 24 }).map(drop)
}

pub struct PtyPair {
    pub master: PtyMaster,
    pub slave: PtySlave,
}

pub type OutputFn = Box<dyn FnMut(&[u8]) + Send>;

pub struct PtyEvents {
    pub output: OutputFn,
    pub closed: Box<dyn FnOnce(Option<std::io::Error>) + Send>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InputRefused {
    #[error("{0}")]
    Full(LimitExceeded),
    #[error("the terminal no longer takes input")]
    Closed,
}

#[derive(Debug, thiserror::Error)]
pub enum PtyError {
    #[error("PTY unavailable: {0}")]
    Unavailable(String),
    #[error("{what}: {source}")]
    Io {
        what: &'static str,
        source: std::io::Error,
    },
    #[error("the PTY slave has no name")]
    SlaveName,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeOutcome {
    Applied,
    Superseded,
}

#[derive(Debug, thiserror::Error)]
pub enum ResizeError {
    #[error("the terminal is closed")]
    Closed,
    #[error("cannot resize the terminal: {0}")]
    Io(std::io::Error),
}

#[derive(Default)]
struct ResizeQueue {
    pending: Option<(PtySize, oneshot::Sender<Result<ResizeOutcome, ResizeError>>)>,
    closed: bool,
}

#[derive(Clone)]
pub struct PtyHandle {
    owner: Arc<Owner>,
}

impl PtyHandle {
    pub fn write(&self, bytes: Bytes) -> Result<(), InputRefused> {
        let state = &self.owner.state;
        state.input.admit(bytes)?;
        state.sys.wake_input();
        Ok(())
    }

    pub fn resize(&self, size: PtySize) -> oneshot::Receiver<Result<ResizeOutcome, ResizeError>> {
        let state = &self.owner.state;
        let (tx, rx) = oneshot::channel();
        let mut queue = lock(&state.resize);
        if queue.closed || state.shutdown_requested() {
            let _ = tx.send(Err(ResizeError::Closed));
            return rx;
        }
        if let Some((_, previous)) = queue.pending.replace((size, tx)) {
            let _ = previous.send(Ok(ResizeOutcome::Superseded));
        }
        state.size.store(size.pack(), Ordering::Release);
        drop(queue);
        state.sys.wake_actor();
        rx
    }

    pub fn size(&self) -> PtySize {
        PtySize::unpack(self.owner.state.size.load(Ordering::Acquire))
    }

    pub fn applied_size(&self) -> PtySize {
        PtySize::unpack(self.owner.state.applied_size.load(Ordering::Acquire))
    }

    pub fn pending_input_bytes(&self) -> usize {
        self.owner.state.input.pending.load(Ordering::Acquire)
    }

    pub fn resizes_applied(&self) -> u64 {
        self.owner.state.resizes_applied.load(Ordering::Acquire)
    }

    pub fn foreground_pgid(&self) -> Option<u32> {
        self.owner.state.sys.foreground_pgid()
    }

    pub fn shutdown(&self) {
        self.owner.state.request_shutdown();
        let Some(thread) = lock(&self.owner.thread).take() else {
            return;
        };
        if thread.thread().id() == std::thread::current().id() {
            return;
        }
        if let Err(panic) = thread.join() {
            std::panic::resume_unwind(panic);
        }
    }

    fn new(state: Arc<State>, thread: JoinHandle<()>) -> PtyHandle {
        PtyHandle {
            owner: Arc::new(Owner {
                state,
                thread: Mutex::new(Some(thread)),
            }),
        }
    }
}

struct Owner {
    state: Arc<State>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.state.request_shutdown();
    }
}

struct State {
    input: Input,
    resize: Mutex<ResizeQueue>,
    size: AtomicU32,
    applied_size: AtomicU32,
    resizes_applied: AtomicU64,
    shutdown: AtomicBool,
    sys: unix::Shared,
}

impl State {
    fn new(size: PtySize, sys: unix::Shared) -> State {
        State {
            input: Input::default(),
            resize: Mutex::new(ResizeQueue::default()),
            size: AtomicU32::new(size.pack()),
            applied_size: AtomicU32::new(size.pack()),
            resizes_applied: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
            sys,
        }
    }

    fn request_shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.sys.wake_actor();
    }

    fn shutdown_requested(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }
}

#[derive(Default)]
struct Input {
    queue: Mutex<InputQueue>,
    pending: AtomicUsize,
}

#[derive(Default)]
struct InputQueue {
    entries: VecDeque<Bytes>,
    closed: bool,
}

impl Input {
    fn admit(&self, bytes: Bytes) -> Result<(), InputRefused> {
        let mut queue = lock(&self.queue);
        if queue.closed {
            return Err(InputRefused::Closed);
        }
        let len = bytes.len();
        self.pending
            .try_update(Ordering::AcqRel, Ordering::Acquire, |pending| {
                pending
                    .checked_add(len)
                    .filter(|total| *total <= MAX_PENDING_INPUT_BYTES)
            })
            .map_err(|pending| {
                InputRefused::Full(LimitExceeded {
                    name: PENDING_INPUT_LIMIT,
                    limit: MAX_PENDING_INPUT_BYTES as u64,
                    actual: pending.saturating_add(len) as u64,
                })
            })?;
        if !bytes.is_empty() {
            queue.entries.push_back(bytes);
        }
        Ok(())
    }

    fn take_all(&self) -> VecDeque<Bytes> {
        std::mem::take(&mut lock(&self.queue).entries)
    }

    fn release(&self, bytes: usize) {
        if bytes > 0 {
            self.pending.fetch_sub(bytes, Ordering::AcqRel);
        }
    }

    fn close(&self) {
        let dropped: usize = {
            let mut queue = lock(&self.queue);
            queue.closed = true;
            queue.entries.drain(..).map(|e| e.len()).sum()
        };
        self.release(dropped);
    }
}

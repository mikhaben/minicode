use minicode_kernel::LogCause;
use std::collections::{HashMap, VecDeque};
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::extract::ws::{CloseFrame, Message};
use flate2::{Compression, write::DeflateEncoder};
use futures::{Sink, SinkExt};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use minicode_kernel::error::BackendError;
use minicode_protocol::binary::KIND_DEFLATE_TEXT;
use minicode_protocol::{EndReason, MAX_FRAME_BYTES, ServerFrame, TopicKind, parts, relay};
use minicode_runtime::relay::{Credit, encode};

pub(crate) const SUBSCRIBER_BYTES: usize = 16 * 1024 * 1024;

pub(crate) const STREAM_WINDOW_BYTES: usize = 256 * 1024;

pub const MULTIPLEXED_PART_BYTES: usize = 512 * 1024;
const CONTROL_BYTES: usize = 64 * 1024;

const DEFLATE_THRESHOLD: usize = 1024;

const DEFLATE_LEVEL: u32 = 3;

const DEFLATE_OFFLOAD_BYTES: usize = 16 * 1024;

#[derive(Default)]
pub struct SubState {
    queued: AtomicUsize,
    frames: AtomicUsize,
    room: Notify,
    skip: AtomicBool,
    done: AtomicBool,
    position: Mutex<Option<String>>,
    last_written: Mutex<Option<String>>,
}

impl SubState {
    pub fn queued(&self) -> usize {
        self.queued.load(Ordering::Acquire)
    }

    pub(crate) fn position(&self) -> MutexGuard<'_, Option<String>> {
        self.position.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn finished(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    pub(crate) async fn room(&self, kind: TopicKind) {
        loop {
            let changed = self.room.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let available = match kind {
                TopicKind::Value | TopicKind::Delta => self.frames.load(Ordering::Acquire) == 0,
                TopicKind::Stream => self.queued() < STREAM_WINDOW_BYTES,
            };
            if available {
                return;
            }
            changed.await;
        }
    }

    pub(crate) fn finish(&self) -> bool {
        !self.done.swap(true, Ordering::AcqRel)
    }

    pub fn skip_queued(&self) {
        self.skip.store(true, Ordering::Release);
    }

    fn last_written(&self) -> MutexGuard<'_, Option<String>> {
        self.last_written
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn release(&self, bytes: usize) {
        self.queued.fetch_sub(bytes, Ordering::AcqRel);
        self.frames.fetch_sub(1, Ordering::AcqRel);
        self.room.notify_one();
    }
}

pub enum SubFrame {
    Text {
        text: String,
        cursor: String,
    },
    Binary {
        frame: Vec<u8>,
        cursor: Option<String>,
        credit: Option<Credit>,
    },
    Piece {
        text: String,
        cursor: Option<String>,
        credit: Credit,
    },
    End {
        id: u64,
        reason: EndReason,
        resume: Resume,
        error: Option<BackendError>,
    },
}

pub enum Resume {
    None,
    Cursor(String),
    LastWritten,
}

enum Out {
    Text { text: String, request: Option<u64> },
    Piece { text: String, request: u64 },
    Sub { sub: Arc<SubState>, frame: SubFrame },
    Close { bye: String, code: u16 },
}

#[derive(Clone)]
pub struct Outbound {
    tx: mpsc::UnboundedSender<Queued>,
    ping: Arc<Notify>,
    waiting: Arc<AtomicUsize>,
    sent: Arc<Sent>,
}

#[derive(Default)]
struct Sent {
    frames: AtomicU64,
    bytes: AtomicU64,
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Traffic {
    pub frames_in: u64,
    pub bytes_in: u64,
    pub frames_out: u64,
    pub bytes_out: u64,
}

impl Traffic {
    pub(crate) fn received(&mut self, message: &Message) {
        let bytes = match message {
            Message::Text(text) => text.len(),
            Message::Binary(bytes) | Message::Ping(bytes) | Message::Pong(bytes) => bytes.len(),
            Message::Close(frame) => frame.as_ref().map_or(0, |frame| 2 + frame.reason.len()),
        };
        self.frames_in += 1;
        self.bytes_in += bytes as u64;
    }
}

struct Socket<S> {
    sink: S,
    closed: CancellationToken,
    deflate: bool,
    sent: Arc<Sent>,
}

impl Outbound {
    pub fn start<S>(
        sink: S,
        closed: CancellationToken,
        multiplexed: bool,
        deflate: bool,
    ) -> (Outbound, tokio::task::JoinHandle<()>)
    where
        S: Sink<Message> + Unpin + Send + 'static,
    {
        let (tx, rx) = mpsc::unbounded_channel();
        let ping = Arc::new(Notify::new());
        let sent = Arc::new(Sent::default());
        let socket = Socket {
            sink,
            closed,
            deflate,
            sent: Arc::clone(&sent),
        };
        let waiting = Arc::new(AtomicUsize::new(0));
        (
            Outbound {
                tx,
                ping: Arc::clone(&ping),
                waiting,
                sent,
            },
            tokio::spawn(write(socket, rx, ping, multiplexed)),
        )
    }

    pub(crate) fn ping(&self) {
        self.ping.notify_one();
    }

    pub fn frame(&self, frame: &ServerFrame) {
        let request = match frame {
            ServerFrame::Res { id, .. } => Some(*id),
            _ => None,
        };
        self.queue(
            Out::Text {
                text: encode(frame),
                request,
            },
            None,
            0,
        );
    }

    pub fn piece(&self, request: u64, text: String) {
        self.queue(Out::Piece { text, request }, None, 0);
    }

    pub fn sub(&self, sub: &Arc<SubState>, frame: SubFrame) {
        let bytes = sub_bytes(&frame);
        sub.queued.fetch_add(bytes, Ordering::AcqRel);
        sub.frames.fetch_add(1, Ordering::AcqRel);
        self.queue(
            Out::Sub {
                sub: Arc::clone(sub),
                frame,
            },
            Some(Arc::clone(sub)),
            bytes,
        );
    }

    pub(crate) fn close(&self, bye: &ServerFrame, code: u16) {
        self.queue(
            Out::Close {
                bye: encode(bye),
                code,
            },
            None,
            0,
        );
    }

    pub(crate) fn waiting(&self) -> bool {
        self.waiting.load(Ordering::Acquire) != 0
    }

    pub(crate) fn traffic(&self, received: Traffic) -> Traffic {
        Traffic {
            frames_out: self.sent.frames.load(Ordering::Acquire),
            bytes_out: self.sent.bytes.load(Ordering::Acquire),
            ..received
        }
    }

    fn queue(&self, out: Out, sub: Option<Arc<SubState>>, bytes: usize) {
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let _ = self.tx.send(Queued {
            out,
            completion: Completion {
                waiting: Arc::clone(&self.waiting),
                sub,
                bytes,
                cursor: None,
                credit: None,
            },
        });
    }
}

fn sub_bytes(frame: &SubFrame) -> usize {
    match frame {
        SubFrame::Text { text, .. } => text.len(),
        SubFrame::Binary {
            frame,
            credit: None,
            ..
        } => frame.len(),
        SubFrame::Binary {
            credit: Some(_), ..
        }
        | SubFrame::Piece { .. }
        | SubFrame::End { .. } => 0,
    }
}

struct Queued {
    out: Out,
    completion: Completion,
}

struct Completion {
    waiting: Arc<AtomicUsize>,
    sub: Option<Arc<SubState>>,
    bytes: usize,
    cursor: Option<String>,
    credit: Option<Credit>,
}

impl Completion {
    fn written(mut self) {
        if let (Some(sub), Some(cursor)) = (&self.sub, self.cursor.take()) {
            *sub.last_written() = Some(cursor);
        }
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        if let Some(sub) = &self.sub {
            sub.release(self.bytes);
        }
        self.waiting.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Group {
    Request(u64),
    Subscription(usize),
}

struct Item {
    messages: VecDeque<Message>,
    end: Option<SubFrame>,
    completion: Completion,
    started: bool,
    close: bool,
}

#[derive(Default)]
struct Queue {
    control: VecDeque<Item>,
    groups: HashMap<Group, VecDeque<Item>>,
    turns: VecDeque<Group>,
}

impl Queue {
    fn add(&mut self, queued: Queued, multiplexed: bool) {
        let Queued {
            out,
            mut completion,
        } = queued;
        let mut end = None;
        let mut close = false;
        let (group, messages) = match out {
            Out::Text { text, request } => {
                let group = request
                    .map(Group::Request)
                    .filter(|group| text.len() > CONTROL_BYTES || self.groups.contains_key(group));
                (group, text_messages(text, multiplexed))
            }
            Out::Piece { text, request } => (
                Some(Group::Request(request)),
                [Message::Text(text.into())].into(),
            ),
            Out::Sub { sub, frame } => {
                let group = Some(Group::Subscription(Arc::as_ptr(&sub) as usize));
                let messages = match frame {
                    SubFrame::Text { text, cursor } => {
                        completion.cursor = Some(cursor);
                        text_messages(text, multiplexed)
                    }
                    SubFrame::Piece {
                        text,
                        cursor,
                        credit,
                    } => {
                        completion.cursor = cursor;
                        completion.credit = Some(credit);
                        [Message::Text(text.into())].into()
                    }
                    SubFrame::Binary {
                        frame,
                        cursor,
                        credit,
                    } => {
                        completion.cursor = cursor;
                        completion.credit = credit;
                        [Message::Binary(frame.into())].into()
                    }
                    frame @ SubFrame::End { .. } => {
                        end = Some(frame);
                        VecDeque::new()
                    }
                };
                (group, messages)
            }
            Out::Close { bye, code } => {
                close = true;
                (
                    None,
                    [
                        Message::Text(bye.into()),
                        Message::Close(Some(CloseFrame {
                            code,
                            reason: "".into(),
                        })),
                    ]
                    .into(),
                )
            }
        };
        let item = Item {
            messages,
            end,
            completion,
            started: false,
            close,
        };
        match group {
            None => self.control.push_back(item),
            Some(group) => {
                if !self.groups.contains_key(&group) {
                    self.turns.push_back(group);
                }
                self.groups.entry(group).or_default().push_back(item);
            }
        }
    }

    fn next(&mut self) -> Option<(Option<Group>, Item)> {
        if let Some(item) = self.control.pop_front() {
            return Some((None, item));
        }
        let group = self.turns.pop_front()?;
        let items = self.groups.get_mut(&group)?;
        let item = items.pop_front()?;
        Some((Some(group), item))
    }

    fn after(&mut self, group: Option<Group>, unfinished: Option<Item>) {
        if let Some(group) = group {
            if let Some(items) = self.groups.get_mut(&group) {
                if let Some(item) = unfinished {
                    items.push_front(item);
                }
                if items.is_empty() {
                    self.groups.remove(&group);
                } else {
                    self.turns.push_back(group);
                }
            }
        } else if let Some(item) = unfinished {
            self.control.push_front(item);
        }
    }
}

fn text_messages(text: String, multiplexed: bool) -> VecDeque<Message> {
    let maximum = if multiplexed {
        MULTIPLEXED_PART_BYTES
    } else {
        MAX_FRAME_BYTES
    };
    if text.len() <= maximum {
        return [Message::Text(text.into())].into();
    }
    let id = multiplexed
        .then(|| relay::head(&text).map(|head| head.id))
        .flatten();
    parts::split_for(&text, maximum, id)
        .expect("a locally serialized server frame has complete JSON escapes")
        .into_iter()
        .map(|part| Message::Text(encode(&part).into()))
        .collect()
}

async fn write<S: Sink<Message> + Unpin>(
    mut socket: Socket<S>,
    mut rx: mpsc::UnboundedReceiver<Queued>,
    ping: Arc<Notify>,
    multiplexed: bool,
) {
    let mut queue = Queue::default();
    let mut flushed = Vec::new();
    loop {
        while let Ok(out) = rx.try_recv() {
            queue.add(out, multiplexed);
        }
        if futures::poll!(std::pin::pin!(ping.notified())).is_ready()
            && !socket.feed(Message::Ping(Default::default())).await
        {
            return;
        }
        let Some((group, mut item)) = queue.next() else {
            if !socket.flush(&mut flushed).await {
                return;
            }
            tokio::select! {
                biased;
                () = socket.closed.cancelled() => return,
                () = ping.notified() => { if !socket.feed(Message::Ping(Default::default())).await { return; } }
                out = rx.recv() => match out {
                    Some(out) => queue.add(out, multiplexed),
                    None => return,
                }
            }
            continue;
        };
        if !item.started
            && item.end.is_none()
            && item
                .completion
                .sub
                .as_ref()
                .is_some_and(|sub| sub.skip.load(Ordering::Acquire))
        {
            queue.after(group, None);
            continue;
        }
        item.started = true;
        if let Some(SubFrame::End {
            id,
            reason,
            resume,
            error,
        }) = item.end.take()
        {
            if !socket.flush(&mut flushed).await {
                return;
            }
            let resume_cursor = match resume {
                Resume::None => None,
                Resume::Cursor(cursor) => Some(cursor),
                Resume::LastWritten => item
                    .completion
                    .sub
                    .as_ref()
                    .and_then(|sub| sub.last_written().clone()),
            };
            item.messages = text_messages(
                encode(&ServerFrame::End {
                    id,
                    reason,
                    resume_cursor,
                    error,
                }),
                multiplexed,
            );
        }
        while let Some(message) = item.messages.pop_front() {
            if !socket.feed(message).await {
                return;
            }
            if multiplexed && !item.close {
                break;
            }
        }
        if item.messages.is_empty() {
            let close = item.close;
            flushed.push(item.completion);
            queue.after(group, None);
            if close {
                socket.flush(&mut flushed).await;
                return;
            }
        } else {
            queue.after(group, Some(item));
        }
    }
}

fn deflated(text: &str) -> std::io::Result<Vec<u8>> {
    let mut envelope = vec![KIND_DEFLATE_TEXT];
    envelope.extend_from_slice(&(text.len() as u32).to_be_bytes());
    let mut encoder = DeflateEncoder::new(envelope, Compression::new(DEFLATE_LEVEL));
    encoder.write_all(text.as_bytes())?;
    encoder.finish()
}

impl<S: Sink<Message> + Unpin> Socket<S> {
    async fn feed(&mut self, message: Message) -> bool {
        let message = match message {
            Message::Text(text) if self.deflate && text.len() >= DEFLATE_THRESHOLD => {
                let encoded = if text.len() >= DEFLATE_OFFLOAD_BYTES {
                    tokio::task::spawn_blocking(move || deflated(&text))
                        .await
                        .unwrap_or_else(|joined| Err(std::io::Error::other(joined)))
                } else {
                    deflated(&text)
                };
                match encoded {
                    Ok(bytes) => Message::Binary(bytes.into()),
                    Err(error) => {
                        tracing::warn!(
                            event = "connection.compress_failed",
                            error_kind = %error.cause(),
                            "cannot compress an outbound text message"
                        );
                        self.closed.cancel();
                        return false;
                    }
                }
            }
            other => other,
        };
        let bytes = match &message {
            Message::Text(text) => Some(text.len()),
            Message::Binary(bytes) => Some(bytes.len()),
            _ => None,
        };
        let result = tokio::select! {
            biased;
            () = self.closed.cancelled() => return false,
            result = self.sink.feed(message) => result,
        };
        if result.is_err() {
            self.closed.cancel();
            return false;
        }
        if let Some(bytes) = bytes {
            self.sent.frames.fetch_add(1, Ordering::AcqRel);
            self.sent.bytes.fetch_add(bytes as u64, Ordering::AcqRel);
        }
        true
    }

    async fn flush(&mut self, completions: &mut Vec<Completion>) -> bool {
        let result = tokio::select! {
            biased;
            () = self.closed.cancelled() => return false,
            result = self.sink.flush() => result,
        };
        if result.is_err() {
            self.closed.cancel();
            return false;
        }
        for completion in completions.drain(..) {
            completion.written();
        }
        true
    }
}

#[path = "outbound_queue.rs"]
mod queue;

use minicode_kernel::LogCause;
use std::collections::VecDeque;
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::extract::ws::Message;
use flate2::{Compression, write::DeflateEncoder};
use futures::{Sink, SinkExt};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use self::queue::{Queue, Tier};
use minicode_kernel::error::BackendError;
use minicode_protocol::binary::KIND_DEFLATE_TEXT;
use minicode_protocol::{
    ClientKind, EndReason, MAX_FRAME_BYTES, ServerFrame, TopicKind, parts, relay,
};
use minicode_runtime::relay::{Credit, encode};

pub(crate) const SUBSCRIBER_BYTES: usize = 16 * 1024 * 1024;

pub(crate) const STREAM_WINDOW_BYTES: usize = 256 * 1024;

pub const MULTIPLEXED_PART_BYTES: usize = 512 * 1024;
pub const MOBILE_MULTIPLEXED_PART_BYTES: usize = 64 * 1024;
const CONTROL_BYTES: usize = 64 * 1024;

pub(crate) fn part_bytes_for(kind: ClientKind) -> usize {
    if kind == ClientKind::Mobile {
        MOBILE_MULTIPLEXED_PART_BYTES
    } else {
        MULTIPLEXED_PART_BYTES
    }
}

const DEFLATE_THRESHOLD: usize = 1024;

const DEFLATE_LEVEL: u32 = 3;

const DEFLATE_OFFLOAD_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Priority {
    P0 = 0,
    P1 = 1,
    P2 = 2,
    P3 = 3,
}

impl Priority {
    const COUNT: usize = 4;

    fn index(self) -> usize {
        self as usize
    }

    fn from_index(index: usize) -> Priority {
        match index {
            0 => Priority::P0,
            1 => Priority::P1,
            2 => Priority::P2,
            _ => Priority::P3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameLane {
    ControlOrP0,
    Priority(Priority),
}

impl FrameLane {
    pub(crate) fn priority(self) -> Priority {
        match self {
            FrameLane::ControlOrP0 => Priority::P0,
            FrameLane::Priority(priority) => priority,
        }
    }
}

pub(crate) fn topic_priority(topic: &str) -> Priority {
    match topic {
        "session" => Priority::P0,
        "projects" | "sessions.list" | "pins" | "client.requests" | "backend.status" => {
            Priority::P1
        }
        "accounts" | "usage" => Priority::P3,
        _ => Priority::P2,
    }
}

fn default_frame_lane(frame: &ServerFrame) -> FrameLane {
    match frame {
        ServerFrame::Res { .. } => FrameLane::Priority(Priority::P2),
        _ => FrameLane::ControlOrP0,
    }
}

pub struct SubState {
    priority: Priority,
    queued: AtomicUsize,
    frames: AtomicUsize,
    room: Notify,
    skip: AtomicBool,
    done: AtomicBool,
    position: Mutex<Option<String>>,
    last_written: Mutex<Option<String>>,
}

impl Default for SubState {
    fn default() -> Self {
        Self::new(Priority::P2)
    }
}

impl SubState {
    pub(crate) fn new(priority: Priority) -> Self {
        Self {
            priority,
            queued: AtomicUsize::new(0),
            frames: AtomicUsize::new(0),
            room: Notify::new(),
            skip: AtomicBool::new(false),
            done: AtomicBool::new(false),
            position: Mutex::new(None),
            last_written: Mutex::new(None),
        }
    }

    pub(crate) fn priority(&self) -> Priority {
        self.priority
    }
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
    Prepared {
        messages: VecDeque<Message>,
        bytes: usize,
        cursor: Option<String>,
        credit: Option<Credit>,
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
    Text {
        text: String,
        request: Option<u64>,
        lane: FrameLane,
    },
    Prepared {
        messages: VecDeque<Message>,
        raw_bytes: usize,
        request: Option<u64>,
        lane: FrameLane,
    },
    Piece {
        text: String,
        request: u64,
        priority: Priority,
    },
    Sub {
        sub: Arc<SubState>,
        frame: SubFrame,
    },
    Close {
        bye: String,
        code: u16,
    },
}

#[derive(Clone)]
pub struct Outbound {
    tx: mpsc::UnboundedSender<Queued>,
    ping: Arc<Notify>,
    waiting: Arc<AtomicUsize>,
    sent: Arc<Sent>,
    closed: CancellationToken,
    multiplexed: bool,
    part_bytes: usize,
    deflate: bool,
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
        Self::start_with_part_bytes(sink, closed, multiplexed, MULTIPLEXED_PART_BYTES, deflate)
    }

    pub(crate) fn start_with_part_bytes<S>(
        sink: S,
        closed: CancellationToken,
        multiplexed: bool,
        part_bytes: usize,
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
            closed: closed.clone(),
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
                closed,
                multiplexed,
                part_bytes,
                deflate,
            },
            tokio::spawn(write(socket, rx, ping, multiplexed, part_bytes)),
        )
    }

    pub(crate) fn ping(&self) {
        self.ping.notify_one();
    }

    pub fn frame(&self, frame: &ServerFrame) {
        self.frame_at(frame, default_frame_lane(frame));
    }

    pub(crate) fn frame_at(&self, frame: &ServerFrame, lane: FrameLane) {
        let request = match frame {
            ServerFrame::Res { id, .. } => Some(*id),
            _ => None,
        };
        self.queue(
            Out::Text {
                text: encode(frame),
                request,
                lane,
            },
            None,
            0,
        );
    }

    pub(crate) async fn prepare_text(&self, text: String) -> Option<VecDeque<Message>> {
        let texts = split_text(text, self.multiplexed, self.part_bytes);
        match prepare_messages(texts, self.deflate).await {
            Ok(messages) => Some(messages),
            Err(error) => {
                self.compression_failed(&error);
                None
            }
        }
    }

    pub(crate) async fn prepare_pieces(&self, pieces: Vec<String>) -> Option<Vec<Message>> {
        match prepare_messages(pieces.into(), self.deflate).await {
            Ok(messages) => Some(messages.into()),
            Err(error) => {
                self.compression_failed(&error);
                None
            }
        }
    }

    fn compression_failed(&self, error: &std::io::Error) {
        tracing::warn!(
            event = "connection.compress_failed",
            error_kind = %error.cause(),
            "cannot compress an outbound text message"
        );
        self.closed.cancel();
    }

    pub(crate) fn frame_prepared(
        &self,
        request: Option<u64>,
        lane: FrameLane,
        raw_bytes: usize,
        messages: VecDeque<Message>,
    ) {
        self.queue(
            Out::Prepared {
                messages,
                raw_bytes,
                request,
                lane,
            },
            None,
            0,
        );
    }

    pub fn piece(&self, request: u64, text: String) {
        self.piece_at(request, text, Priority::P2);
    }

    pub(crate) fn piece_at(&self, request: u64, text: String, priority: Priority) {
        self.queue(
            Out::Piece {
                text,
                request,
                priority,
            },
            None,
            0,
        );
    }

    pub(crate) fn piece_prepared(&self, request: u64, message: Message, priority: Priority) {
        self.queue(
            Out::Prepared {
                messages: [message].into(),
                raw_bytes: 0,
                request: Some(request),
                lane: FrameLane::Priority(priority),
            },
            None,
            0,
        );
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
        SubFrame::Prepared {
            bytes,
            credit: None,
            ..
        } => *bytes,
        SubFrame::Binary {
            frame,
            credit: None,
            ..
        } => frame.len(),
        SubFrame::Prepared {
            credit: Some(_), ..
        }
        | SubFrame::Binary {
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

fn split_text(text: String, multiplexed: bool, part_bytes: usize) -> VecDeque<String> {
    let maximum = if multiplexed {
        part_bytes
    } else {
        MAX_FRAME_BYTES
    };
    if text.len() <= maximum {
        return [text].into();
    }
    let id = multiplexed
        .then(|| relay::head(&text).map(|head| head.id))
        .flatten();
    parts::split_for(&text, maximum, id)
        .expect("a locally serialized server frame has complete JSON escapes")
        .into_iter()
        .map(|part| encode(&part))
        .collect()
}

fn text_messages(text: String, multiplexed: bool, part_bytes: usize) -> VecDeque<Message> {
    split_text(text, multiplexed, part_bytes)
        .into_iter()
        .map(|part| Message::Text(part.into()))
        .collect()
}

fn compress_text(text: String, deflate: bool) -> std::io::Result<Message> {
    if deflate && text.len() >= DEFLATE_THRESHOLD {
        deflated(&text).map(|bytes| Message::Binary(bytes.into()))
    } else {
        Ok(Message::Text(text.into()))
    }
}

async fn prepare_messages(
    texts: VecDeque<String>,
    deflate: bool,
) -> std::io::Result<VecDeque<Message>> {
    if !deflate {
        return Ok(texts
            .into_iter()
            .map(|text| Message::Text(text.into()))
            .collect());
    }
    let compressible: usize = texts
        .iter()
        .filter(|text| text.len() >= DEFLATE_THRESHOLD)
        .map(String::len)
        .sum();
    if compressible >= DEFLATE_OFFLOAD_BYTES {
        tokio::task::spawn_blocking(move || {
            texts
                .into_iter()
                .map(|text| compress_text(text, true))
                .collect::<std::io::Result<VecDeque<Message>>>()
        })
        .await
        .unwrap_or_else(|joined| Err(std::io::Error::other(joined)))
    } else {
        texts
            .into_iter()
            .map(|text| compress_text(text, true))
            .collect()
    }
}

async fn write<S: Sink<Message> + Unpin>(
    mut socket: Socket<S>,
    mut rx: mpsc::UnboundedReceiver<Queued>,
    ping: Arc<Notify>,
    multiplexed: bool,
    part_bytes: usize,
) {
    let mut queue = Queue::default();
    let mut flushed = Vec::new();
    loop {
        while let Ok(out) = rx.try_recv() {
            queue.add(out, multiplexed, part_bytes);
        }
        if futures::poll!(std::pin::pin!(ping.notified())).is_ready()
            && (!socket.feed(Message::Ping(Default::default())).await
                || !socket.flush(&mut flushed).await)
        {
            return;
        }
        let Some((slot, mut item)) = queue.next() else {
            if !socket.flush(&mut flushed).await {
                return;
            }
            tokio::select! {
                biased;
                () = socket.closed.cancelled() => return,
                () = ping.notified() => {
                    if !socket.feed(Message::Ping(Default::default())).await
                        || !socket.flush(&mut flushed).await
                    {
                        return;
                    }
                }
                out = rx.recv() => match out {
                    Some(out) => queue.add(out, multiplexed, part_bytes),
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
            queue.after(slot, None);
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
                part_bytes,
            );
        }
        let tier = slot.map_or(Tier::Control, |(_, priority)| Tier::Priority(priority));
        let mut sent_any = false;
        while let Some(message) = item.messages.pop_front() {
            if !socket.feed(message).await {
                return;
            }
            sent_any = true;
            if multiplexed && !item.close {
                break;
            }
        }
        let has_more_parts = !item.messages.is_empty();
        if !has_more_parts {
            let close = item.close;
            flushed.push(item.completion);
            queue.after(slot, None);
            if close {
                socket.flush(&mut flushed).await;
                return;
            }
        } else {
            queue.after(slot, Some(item));
        }
        if sent_any {
            while let Ok(out) = rx.try_recv() {
                queue.add(out, multiplexed, part_bytes);
            }
            let next_tier = queue.peek_tier();
            let immediate = matches!(
                tier,
                Tier::Control | Tier::Priority(Priority::P0 | Priority::P1)
            );
            let tier_dropped = next_tier.is_none_or(|next| next > tier);
            if (immediate || has_more_parts || tier_dropped) && !socket.flush(&mut flushed).await {
                return;
            }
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

#[cfg(test)]
#[path = "outbound_tests.rs"]
mod tests;

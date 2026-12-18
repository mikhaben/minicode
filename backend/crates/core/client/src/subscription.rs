use std::collections::VecDeque;
use std::fmt;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bytes::Bytes;
use serde_json::Value;
use tokio::sync::{Notify, oneshot};

use super::connection::{CallError, Inner, RawPiece};
use minicode_kernel::error::BackendError;
use minicode_protocol::binary::InputKind;
use minicode_protocol::{EndReason, Part, Topic};

pub const QUEUE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct RawSubscribe {
    pub topic: String,
    pub params: Value,
    pub cursor: Option<String>,
    pub env: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RawStep {
    Snapshot {
        data: Value,
        cursor: String,
    },
    Event {
        data: Value,
        cursor: String,
    },
    Bytes {
        offset: u64,
        bytes: Bytes,
    },
    Replay {
        bytes: Bytes,
    },
    End {
        reason: EndReason,
        resume_cursor: Option<String>,
        error: Option<BackendError>,
    },
    Error {
        error: CallError,
    },
}

pub enum Step<T: Topic> {
    Snapshot {
        data: T::Snapshot,
        cursor: String,
    },
    Event {
        data: T::Event,
        cursor: String,
    },
    Bytes {
        offset: u64,
        bytes: Bytes,
    },
    Replay {
        bytes: Bytes,
    },
    End {
        reason: EndReason,
        resume_cursor: Option<String>,
        error: Option<BackendError>,
    },
}

impl<T: Topic> fmt::Debug for Step<T>
where
    T::Snapshot: fmt::Debug,
    T::Event: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Step::Snapshot { data, cursor } => f
                .debug_struct("Snapshot")
                .field("data", data)
                .field("cursor", cursor)
                .finish(),
            Step::Event { data, cursor } => f
                .debug_struct("Event")
                .field("data", data)
                .field("cursor", cursor)
                .finish(),
            Step::Bytes { offset, bytes } => f
                .debug_struct("Bytes")
                .field("offset", offset)
                .field("bytes", bytes)
                .finish(),
            Step::Replay { bytes } => f.debug_struct("Replay").field("bytes", bytes).finish(),
            Step::End {
                reason,
                resume_cursor,
                error,
            } => f
                .debug_struct("End")
                .field("reason", reason)
                .field("resume_cursor", resume_cursor)
                .field("error", error)
                .finish(),
        }
    }
}

pub struct RawSubscription {
    inner: Arc<Inner>,
    shared: Arc<SubShared>,
}

impl RawSubscription {
    pub(crate) fn new(inner: Arc<Inner>, shared: Arc<SubShared>) -> RawSubscription {
        RawSubscription { inner, shared }
    }

    pub async fn next(&mut self) -> Option<RawStep> {
        loop {
            match self.shared.pop() {
                Pop::Item(step) => return Some(step),
                Pop::Closed => return None,
                Pop::Empty => self.shared.notify.notified().await,
            }
        }
    }

    pub async fn input(&self, bytes: Bytes, kind: InputKind) -> Result<(), CallError> {
        self.inner.send_input(&self.shared, &bytes, kind)
    }
}

impl Drop for RawSubscription {
    fn drop(&mut self) {
        self.inner.unsubscribe(&self.shared);
    }
}

pub struct Subscription<T: Topic> {
    raw: RawSubscription,
    topic: PhantomData<fn() -> T>,
}

impl<T: Topic> Subscription<T> {
    pub(crate) fn new(raw: RawSubscription) -> Subscription<T> {
        Subscription {
            raw,
            topic: PhantomData,
        }
    }

    pub async fn next(&mut self) -> Option<Result<Step<T>, CallError>> {
        let step = match self.raw.next().await? {
            RawStep::Snapshot { data, cursor } => serde_json::from_value(data)
                .map(|data| Step::Snapshot { data, cursor })
                .map_err(|error| decode_error::<T>("snapshot", &error)),
            RawStep::Event { data, cursor } => serde_json::from_value(data)
                .map(|data| Step::Event { data, cursor })
                .map_err(|error| decode_error::<T>("event", &error)),
            RawStep::Bytes { offset, bytes } => Ok(Step::Bytes { offset, bytes }),
            RawStep::Replay { bytes } => Ok(Step::Replay { bytes }),
            RawStep::End {
                reason,
                resume_cursor,
                error,
            } => Ok(Step::End {
                reason,
                resume_cursor,
                error,
            }),
            RawStep::Error { error } => Err(error),
        };
        Some(step)
    }

    pub async fn input(&self, bytes: Bytes, kind: InputKind) -> Result<(), CallError> {
        self.raw.input(bytes, kind).await
    }
}

fn decode_error<T: Topic>(what: &str, error: &serde_json::Error) -> CallError {
    CallError::Protocol(format!("cannot decode a {} {what}: {error}", T::NAME))
}

pub(crate) struct SubShared {
    pub(crate) topic: String,
    pub(crate) params: Value,
    pub(crate) env: Option<String>,
    queue: Mutex<Queue>,
    notify: Notify,
}

struct Queue {
    wire_id: u64,
    items: VecDeque<(RawStep, usize)>,
    bytes: usize,
    cursor: Option<String>,
    ready: Option<oneshot::Sender<()>>,
    closed: bool,
}

enum Pop<T> {
    Item(T),
    Empty,
    Closed,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Pushed {
    Queued,
    Overflow,
}

impl SubShared {
    pub(crate) fn new(raw: RawSubscribe, wire_id: u64, ready: oneshot::Sender<()>) -> SubShared {
        SubShared {
            topic: raw.topic,
            params: raw.params,
            env: raw.env,
            queue: Mutex::new(Queue {
                wire_id,
                items: VecDeque::new(),
                bytes: 0,
                cursor: raw.cursor,
                ready: Some(ready),
                closed: false,
            }),
            notify: Notify::new(),
        }
    }

    pub(crate) fn wire_id(&self) -> u64 {
        self.lock().wire_id
    }

    pub(crate) fn set_wire_id(&self, wire_id: u64) {
        self.lock().wire_id = wire_id;
    }

    pub(crate) fn cursor(&self) -> Option<String> {
        self.lock().cursor.clone()
    }

    pub(crate) fn push(&self, step: RawStep, size: usize) -> Pushed {
        let mut queue = self.lock();
        if let Some(ready) = queue.ready.take() {
            let _ = ready.send(());
        }
        if queue.closed {
            return Pushed::Queued;
        }
        if queue.bytes > 0 && queue.bytes + size > QUEUE_BYTES {
            tracing::warn!(
                event = "client.subscription_overflow",
                topic = %self.topic,
                error_kind = "limit.subscription_queue_bytes",
                max = QUEUE_BYTES as u64,
                asked_for = (queue.bytes + size) as u64,
                "subscription ended: subscription_queue_bytes={QUEUE_BYTES}, asked for {}",
                queue.bytes + size
            );
            let resume_cursor = queue.cursor.clone();
            queue.items.push_back((
                RawStep::End {
                    reason: EndReason::Overflow,
                    resume_cursor,
                    error: None,
                },
                0,
            ));
            queue.closed = true;
            self.notify.notify_one();
            return Pushed::Overflow;
        }
        match &step {
            RawStep::Snapshot { cursor, .. } | RawStep::Event { cursor, .. } => {
                queue.cursor = Some(cursor.clone());
            }
            RawStep::Bytes { offset, bytes } => {
                if let Some((boot, _)) = queue
                    .cursor
                    .as_deref()
                    .and_then(|cursor| cursor.rsplit_once('.'))
                {
                    queue.cursor = Some(format!("{boot}.{}", offset + bytes.len() as u64));
                }
            }
            RawStep::Replay { .. } | RawStep::End { .. } | RawStep::Error { .. } => {}
        }
        queue.bytes += size;
        queue.items.push_back((step, size));
        self.notify.notify_one();
        Pushed::Queued
    }

    pub(crate) fn end(
        &self,
        reason: EndReason,
        resume_cursor: Option<String>,
        error: Option<BackendError>,
    ) {
        self.finish(RawStep::End {
            reason,
            resume_cursor,
            error,
        });
    }

    pub(crate) fn fail(&self, error: CallError) {
        self.finish(RawStep::Error { error });
    }

    fn finish(&self, last: RawStep) {
        let mut queue = self.lock();
        if let Some(ready) = queue.ready.take() {
            let _ = ready.send(());
        }
        if queue.closed {
            return;
        }
        queue.items.push_back((last, 0));
        queue.closed = true;
        self.notify.notify_one();
    }

    pub(crate) fn fail_if_waiting(&self) -> bool {
        let mut queue = self.lock();
        if queue.ready.take().is_none() {
            return false;
        }
        queue.closed = true;
        self.notify.notify_one();
        true
    }

    pub(crate) fn close(&self) {
        let mut queue = self.lock();
        queue.ready = None;
        queue.closed = true;
        self.notify.notify_one();
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.lock().closed
    }

    fn pop(&self) -> Pop<RawStep> {
        let mut queue = self.lock();
        match queue.items.pop_front() {
            Some((step, size)) => {
                queue.bytes -= size;
                Pop::Item(step)
            }
            None if queue.closed => Pop::Closed,
            None => Pop::Empty,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RelayStep {
    Piece(RawPiece),
    Bytes {
        offset: u64,
        bytes: Bytes,
    },
    Replay {
        bytes: Bytes,
    },
    End {
        reason: EndReason,
        resume_cursor: Option<String>,
        error: Option<BackendError>,
    },
    Overflow {
        asked: usize,
    },
}

const RELAY_HOLD_BYTES: usize = 4 * 1024 * 1024;

pub struct RelaySubscription {
    inner: Arc<Inner>,
    shared: Arc<RelayShared>,
}

impl RelaySubscription {
    pub(crate) fn new(inner: Arc<Inner>, shared: Arc<RelayShared>) -> RelaySubscription {
        RelaySubscription { inner, shared }
    }

    pub fn wire_id(&self) -> u64 {
        self.shared.wire_id
    }

    pub async fn next(&mut self) -> Option<(RelayStep, usize)> {
        loop {
            match self.shared.pop() {
                Pop::Item(step) => return Some(step),
                Pop::Closed => return None,
                Pop::Empty => self.shared.notify.notified().await,
            }
        }
    }

    pub fn handle(&self) -> RelayHandle {
        RelayHandle {
            inner: Arc::clone(&self.inner),
            shared: Arc::clone(&self.shared),
        }
    }
}

impl Drop for RelaySubscription {
    fn drop(&mut self) {
        self.inner.end_relay(&self.shared);
    }
}

#[derive(Clone)]
pub struct RelayHandle {
    inner: Arc<Inner>,
    shared: Arc<RelayShared>,
}

impl RelayHandle {
    pub fn input(&self, bytes: &[u8], kind: InputKind) -> Result<(), CallError> {
        self.inner.send_relay_input(&self.shared, bytes, kind)
    }

    pub fn transfer(&self, received: usize, queued: usize) -> Result<(), usize> {
        self.shared.account(&self.inner, received, queued)
    }

    pub fn written(&self, bytes: usize) {
        let _ = self.shared.account(&self.inner, bytes, 0);
    }

    pub fn held_since(&self) -> Option<tokio::time::Instant> {
        self.shared.lock().held_since
    }

    pub fn hold_changed(&self) -> &Notify {
        &self.shared.hold_changed
    }
}

#[derive(Debug, Default)]
pub(crate) struct Sequence(Option<(u64, u32, u32)>);

impl Sequence {
    pub(crate) fn next(&mut self, part: &Part) -> Result<bool, String> {
        let next = match self.0 {
            None if part.index == 0 && part.count > 0 => 0,
            Some((of, next, count))
                if part.of == of && part.index == next && part.count == count =>
            {
                next
            }
            _ => {
                return Err(format!(
                    "part {} of {} ({}) doesn't follow the frame being received",
                    part.index, part.count, part.of
                ));
            }
        };
        if next + 1 == part.count {
            self.0 = None;
            return Ok(true);
        }
        self.0 = Some((part.of, next + 1, part.count));
        Ok(false)
    }

    pub(crate) fn idle(&self) -> bool {
        self.0.is_none()
    }
}

pub(crate) struct RelayShared {
    pub(crate) wire_id: u64,
    queue: Mutex<RelayQueue>,
    notify: Notify,
    hold_changed: Notify,
}

struct RelayQueue {
    items: VecDeque<(RelayStep, usize)>,
    sequence: Sequence,
    closed: bool,
    unwritten: usize,
    held_since: Option<tokio::time::Instant>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Handed {
    Queued,
    Broken,
    Overflowed,
}

impl RelayShared {
    pub(crate) fn new(wire_id: u64) -> RelayShared {
        RelayShared {
            wire_id,
            queue: Mutex::new(RelayQueue {
                items: VecDeque::new(),
                sequence: Sequence::default(),
                closed: false,
                unwritten: 0,
                held_since: None,
            }),
            notify: Notify::new(),
            hold_changed: Notify::new(),
        }
    }

    pub(crate) fn push(&self, inner: &Inner, step: RelayStep, size: usize) -> Handed {
        let mut queue = self.lock();
        if queue.closed {
            return Handed::Queued;
        }
        if matches!(step, RelayStep::Piece(RawPiece::Whole(_))) && !queue.sequence.idle() {
            return Handed::Broken;
        }
        self.hand(inner, &mut queue, step, size)
    }

    pub(crate) fn push_part(&self, inner: &Inner, part: Part, size: usize) -> Handed {
        let mut queue = self.lock();
        if queue.closed {
            return Handed::Queued;
        }
        if queue.sequence.next(&part).is_err() {
            return Handed::Broken;
        }
        self.hand(
            inner,
            &mut queue,
            RelayStep::Piece(RawPiece::Part(part)),
            size,
        )
    }

    fn hand(&self, inner: &Inner, queue: &mut RelayQueue, step: RelayStep, size: usize) -> Handed {
        if queue.unwritten > 0 && queue.unwritten + size > QUEUE_BYTES {
            let asked = queue.unwritten + size;
            let dropped: usize = queue.items.drain(..).map(|(_, size)| size).sum();
            queue.unwritten -= dropped;
            queue.items.push_back((RelayStep::Overflow { asked }, 0));
            self.close(inner, queue);
            return Handed::Overflowed;
        }
        queue.unwritten += size;
        queue.items.push_back((step, size));
        self.press(inner, queue);
        self.notify.notify_one();
        Handed::Queued
    }

    fn account(&self, inner: &Inner, received: usize, queued: usize) -> Result<(), usize> {
        let mut queue = self.lock();
        queue.unwritten = queue.unwritten.saturating_sub(received) + queued;
        self.press(inner, &mut queue);
        if queue.unwritten > QUEUE_BYTES {
            return Err(queue.unwritten);
        }
        Ok(())
    }

    fn press(&self, inner: &Inner, queue: &mut RelayQueue) {
        let hold = !queue.closed && queue.unwritten >= RELAY_HOLD_BYTES;
        if hold && queue.held_since.is_none() {
            queue.held_since = Some(tokio::time::Instant::now());
            inner.hold(self.wire_id, true);
            self.hold_changed.notify_waiters();
        } else if queue.unwritten == 0 && queue.held_since.is_some() {
            self.release(inner, queue);
        }
    }

    fn close(&self, inner: &Inner, queue: &mut RelayQueue) {
        queue.closed = true;
        if queue.held_since.is_some() {
            self.release(inner, queue);
        }
        self.notify.notify_one();
    }

    fn release(&self, inner: &Inner, queue: &mut RelayQueue) {
        queue.held_since = None;
        inner.hold(self.wire_id, false);
        self.hold_changed.notify_waiters();
    }

    pub(crate) fn end(
        &self,
        inner: &Inner,
        reason: EndReason,
        resume_cursor: Option<String>,
        error: Option<BackendError>,
    ) {
        let mut queue = self.lock();
        if queue.closed {
            return;
        }
        queue.items.push_back((
            RelayStep::End {
                reason,
                resume_cursor,
                error,
            },
            0,
        ));
        self.close(inner, &mut queue);
    }

    pub(crate) fn close_quietly(&self, inner: &Inner) {
        let mut queue = self.lock();
        self.close(inner, &mut queue);
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.lock().closed
    }

    fn pop(&self) -> Pop<(RelayStep, usize)> {
        let mut queue = self.lock();
        match queue.items.pop_front() {
            Some(step) => Pop::Item(step),
            None if queue.closed => Pop::Closed,
            None => Pop::Empty,
        }
    }

    fn lock(&self) -> MutexGuard<'_, RelayQueue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn bytes(offset: u64, text: &'static [u8]) -> RawStep {
        RawStep::Bytes {
            offset,
            bytes: Bytes::from_static(text),
        }
    }

    #[test]
    fn the_resume_cursor_follows_raw_output_only() {
        let (ready, _readied) = oneshot::channel();
        let raw = RawSubscribe {
            topic: "terminal".to_owned(),
            params: json!({}),
            cursor: None,
            env: None,
        };
        let sub = SubShared::new(raw, 1, ready);
        sub.push(
            RawStep::Snapshot {
                data: json!({}),
                cursor: "boot.6".to_owned(),
            },
            10,
        );
        sub.push(
            RawStep::Replay {
                bytes: Bytes::from_static(b"replayed"),
            },
            17,
        );
        assert_eq!(sub.cursor().as_deref(), Some("boot.6"));
        sub.push(bytes(6, b"abcd"), 21);
        assert_eq!(sub.cursor().as_deref(), Some("boot.10"));
        sub.push(
            RawStep::Event {
                data: json!({ "inputRefused": { "code": "not_found" } }),
                cursor: "boot.10".to_owned(),
            },
            40,
        );
        sub.push(
            RawStep::Replay {
                bytes: Bytes::from_static(b"more"),
            },
            13,
        );
        assert_eq!(sub.cursor().as_deref(), Some("boot.10"));

        assert_eq!(sub.push(bytes(10, b"late"), QUEUE_BYTES), Pushed::Overflow);
        let mut last = None;
        while let Pop::Item(step) = sub.pop() {
            last = Some(step);
        }
        assert_eq!(
            last,
            Some(RawStep::End {
                reason: EndReason::Overflow,
                resume_cursor: Some("boot.10".to_owned()),
                error: None,
            })
        );
    }
}

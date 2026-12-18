use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use bytes::Bytes;
use serde_json::Value;
use tokio::sync::{Notify, watch};

use super::ledger::{Admission, Registration};
use super::replay;
use super::ring::{RING_BYTES, Ring};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::pty::{InputRefused, PtyHandle};
use minicode_protocol::EndReason;
use minicode_protocol::binary::{InputKind, MAX_TERMINAL_CHUNK_BYTES};
use minicode_protocol::terminals::{
    TerminalEvent, TerminalExit, TerminalInputAck, TerminalInputState, TerminalSnapshot,
};
use minicode_runtime::{TopicInput, TopicItem, TopicStep, TopicStream, stream_gap};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Running,
    Stopping,
    Exited(TerminalExit),
}

#[derive(Debug)]
struct State {
    ring: Ring,
    phase: Phase,
    cols: u16,
    rows: u16,
}

pub(crate) struct Output {
    state: Mutex<State>,
    changed: watch::Sender<u64>,
}

impl Output {
    pub(crate) fn new(cols: u16, rows: u16) -> Arc<Output> {
        Output::with_capacity(cols, rows, RING_BYTES)
    }

    pub(crate) fn with_capacity(cols: u16, rows: u16, capacity: usize) -> Arc<Output> {
        Arc::new(Output {
            state: Mutex::new(State {
                ring: Ring::new(capacity),
                phase: Phase::Running,
                cols,
                rows,
            }),
            changed: watch::Sender::new(0),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake(&self) {
        self.changed
            .send_modify(|ticks| *ticks = ticks.wrapping_add(1));
    }

    pub(crate) fn push(&self, bytes: &[u8]) {
        {
            let mut state = self.lock();
            if matches!(state.phase, Phase::Exited(_)) {
                return;
            }
            state.ring.append(bytes);
        }
        self.wake();
    }

    pub(crate) fn exited(&self, exit: TerminalExit) {
        {
            let mut state = self.lock();
            if matches!(state.phase, Phase::Exited(_)) {
                return;
            }
            state.phase = Phase::Exited(exit);
        }
        self.wake();
    }

    pub(crate) fn stop(&self) -> bool {
        let mut state = self.lock();
        if state.phase != Phase::Running {
            return false;
        }
        state.phase = Phase::Stopping;
        true
    }

    pub(crate) fn phase(&self) -> Phase {
        self.lock().phase
    }

    pub(crate) fn size(&self) -> (u16, u16) {
        let state = self.lock();
        (state.cols, state.rows)
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16) {
        let mut state = self.lock();
        state.cols = cols;
        state.rows = rows;
    }

    pub(crate) fn open(
        self: &Arc<Self>,
        cursor: Option<&str>,
        input: Arc<dyn TopicInput>,
        answers: Arc<Answers>,
        input_state: Option<TerminalInputState>,
    ) -> Result<(TopicItem, TerminalStream), BackendError> {
        let changes = self.changed.subscribe();
        let state = self.lock();
        let (end, retained, exit) = match cursor {
            None => {
                let exit = match state.phase {
                    Phase::Exited(exit) => Some(exit),
                    Phase::Running | Phase::Stopping => None,
                };
                (state.ring.end(), Some(state.ring.replayable()), exit)
            }
            Some(cursor) => {
                let offset: u64 = cursor.parse().map_err(|_| {
                    stream_gap(format!("terminal cursor {cursor:?} isn't an offset"))
                })?;
                if offset < state.ring.start() || offset > state.ring.end() {
                    return Err(stream_gap(format!(
                        "terminal offset {offset} isn't kept: the terminal keeps {}..{}",
                        state.ring.start(),
                        state.ring.end()
                    )));
                }
                let exit = match state.phase {
                    Phase::Exited(exit) if offset == state.ring.end() => Some(exit),
                    _ => None,
                };
                (offset, None, exit)
            }
        };
        let (cols, rows, truncated) = (state.cols, state.rows, state.ring.truncated());
        drop(state);
        let replay = retained.map(|raw| replay::filter(&raw)).unwrap_or_default();
        let snapshot = TerminalSnapshot {
            cols,
            rows,
            truncated,
            exit,
            end,
            replay_bytes: replay.len() as u64,
            input: input_state,
        };
        let replay: VecDeque<Bytes> = replay
            .chunks(MAX_TERMINAL_CHUNK_BYTES)
            .map(Bytes::copy_from_slice)
            .collect();
        let first = TopicItem {
            data: serde_json::to_value(snapshot)
                .expect("a terminal snapshot is plain data")
                .into(),
            cursor: end.to_string(),
        };
        let stream = TerminalStream {
            output: Arc::clone(self),
            changes,
            next: end,
            replay,
            exit_sent: exit.is_some(),
            input,
            answers,
        };
        Ok((first, stream))
    }
}

#[derive(Default)]
pub(crate) struct Answers {
    latest: Mutex<Option<TerminalEvent>>,
    ready: Notify,
}

impl Answers {
    fn put(&self, answer: TerminalEvent) {
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) = Some(answer);
        self.ready.notify_one();
    }

    fn take(&self) -> Option<TerminalEvent> {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

pub(crate) struct TerminalStream {
    output: Arc<Output>,
    changes: watch::Receiver<u64>,
    next: u64,
    replay: VecDeque<Bytes>,
    exit_sent: bool,
    input: Arc<dyn TopicInput>,
    answers: Arc<Answers>,
}

#[async_trait]
impl TopicStream for TerminalStream {
    async fn next(&mut self) -> Option<TopicStep> {
        if let Some(bytes) = self.replay.pop_front() {
            return Some(TopicStep::Replay { bytes });
        }
        let answers = Arc::clone(&self.answers);
        loop {
            let answered = answers.ready.notified();
            if let Some(answer) = answers.take() {
                return Some(self.event(answer));
            }
            if self.exit_sent {
                answered.await;
                continue;
            }
            self.changes.borrow_and_update();
            if let Some(step) = self.step() {
                return Some(step);
            }
            tokio::select! {
                () = answered => {}
                changed = self.changes.changed() => {
                    if changed.is_err() {
                        return futures::future::pending().await;
                    }
                }
            }
        }
    }

    fn input(&self) -> Option<Arc<dyn TopicInput>> {
        Some(Arc::clone(&self.input))
    }
}

impl TerminalStream {
    fn step(&mut self) -> Option<TopicStep> {
        let state = self.output.lock();
        let bytes = match state.ring.read(self.next, MAX_TERMINAL_CHUNK_BYTES) {
            Ok(bytes) => bytes,
            Err(_) => {
                return Some(TopicStep::End {
                    reason: EndReason::Gap,
                    resume_cursor: None,
                });
            }
        };
        if !bytes.is_empty() {
            let offset = self.next;
            self.next += bytes.len() as u64;
            return Some(TopicStep::Bytes {
                offset,
                bytes: Bytes::from(bytes),
            });
        }
        let Phase::Exited(exit) = state.phase else {
            return None;
        };
        self.exit_sent = true;
        drop(state);
        Some(self.event(TerminalEvent {
            exit: Some(exit),
            ..TerminalEvent::default()
        }))
    }

    fn event(&self, event: TerminalEvent) -> TopicStep {
        TopicStep::Event(TopicItem {
            data: serde_json::to_value(event)
                .expect("a terminal event is plain data")
                .into(),
            cursor: self.next.to_string(),
        })
    }
}

pub(crate) struct TerminalInput {
    pub(crate) terminal_id: String,
    pub(crate) output: Arc<Output>,
    pub(crate) pty: PtyHandle,
    pub(crate) stream: Option<Registration>,
    pub(crate) answers: Arc<Answers>,
}

impl TopicInput for TerminalInput {
    fn input(&self, bytes: Bytes, kind: InputKind) -> Result<(), BackendError> {
        let stream = self.stream.as_ref().ok_or_else(|| {
            BackendError::new(
                ErrorCode::BadRequest,
                "terminal input needs a subscription that names its `inputStream`",
            )
            .with_reason("input_stream_required")
        })?;
        match kind {
            InputKind::Unit(seq) => self.unit(stream, bytes, seq),
            InputKind::Reply => self.write(bytes),
        }
    }

    fn refusal(&self, error: &BackendError) -> Option<Value> {
        input_refusal(error)
    }
}

impl TerminalInput {
    fn write(&self, bytes: Bytes) -> Result<(), BackendError> {
        if self.output.phase() != Phase::Running {
            return Err(not_running(&self.terminal_id));
        }
        self.pty.write(bytes).map_err(|refused| match refused {
            InputRefused::Full(limit) => BackendError::limit(
                limit,
                "terminal input doesn't fit what the shell hasn't read yet:",
            ),
            InputRefused::Closed => not_running(&self.terminal_id),
        })
    }

    fn unit(&self, stream: &Registration, bytes: Bytes, seq: u64) -> Result<(), BackendError> {
        let mut ledger = stream.ledger();
        let (applied, refused) = match ledger.admit(stream.id(), seq) {
            Admission::Invalid => {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "terminal input units are numbered from 1",
                )
                .with_reason("input_sequence_invalid"));
            }
            Admission::Duplicate { applied } | Admission::Gap { applied }
                if self.output.phase() != Phase::Running =>
            {
                (applied, Some(not_running(&self.terminal_id)))
            }
            Admission::Duplicate { applied } => (applied, None),
            Admission::Gap { applied } => {
                let next = applied + 1;
                let gap = BackendError::new(
                    ErrorCode::Conflict,
                    format!("terminal input unit {seq} skips unit {next}; resend from {next}"),
                )
                .with_reason("input_gap");
                (applied, Some(gap))
            }
            Admission::Apply => match self.write(bytes) {
                Ok(()) => {
                    ledger.record(stream.id(), seq);
                    (seq, None)
                }
                Err(error) => (seq - 1, Some(error)),
            },
        };
        drop(ledger);
        self.answers.put(TerminalEvent {
            input_ack: Some(TerminalInputAck { seq, applied }),
            input_refused: refused,
            exit: None,
        });
        Ok(())
    }
}

pub(crate) fn input_refusal(error: &BackendError) -> Option<Value> {
    let event = TerminalEvent {
        input_refused: Some(error.clone()),
        ..TerminalEvent::default()
    };
    Some(serde_json::to_value(event).expect("a terminal event is plain data"))
}

pub(crate) fn not_running(terminal_id: &str) -> BackendError {
    BackendError::new(
        ErrorCode::NotFound,
        format!("terminal {terminal_id} is not running"),
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const WAIT: Duration = Duration::from_secs(10);

    struct NoInput;

    impl TopicInput for NoInput {
        fn input(&self, _bytes: Bytes, _kind: InputKind) -> Result<(), BackendError> {
            Ok(())
        }
    }

    fn open(
        output: &Arc<Output>,
        cursor: Option<&str>,
    ) -> Result<(TerminalSnapshot, String, TerminalStream), BackendError> {
        let answers = Arc::new(Answers::default());
        let (item, stream) = output.open(cursor, Arc::new(NoInput), answers, None)?;
        Ok((
            serde_json::from_value(item.data.to_value()).unwrap(),
            item.cursor,
            stream,
        ))
    }

    async fn next(stream: &mut TerminalStream) -> TopicStep {
        tokio::time::timeout(WAIT, stream.next())
            .await
            .expect("the stream answers")
            .expect("the stream goes on")
    }

    async fn quiet(stream: &mut TerminalStream) -> bool {
        futures::FutureExt::now_or_never(stream.next()).is_none()
    }

    fn exit(code: i32) -> TerminalExit {
        TerminalExit {
            code: Some(code),
            signal: None,
        }
    }

    #[tokio::test]
    async fn replay_is_filtered_and_live_output_continues_at_the_raw_end() {
        let output = Output::new(80, 24);
        output.push(b"a\x1b[6nb");
        let (snapshot, cursor, mut stream) = open(&output, None).unwrap();
        assert_eq!(
            (snapshot.end, snapshot.replay_bytes, snapshot.truncated),
            (6, 2, false)
        );
        assert_eq!(cursor, "6");
        output.push(b"c\x1b[6n");
        assert_eq!(
            next(&mut stream).await,
            TopicStep::Replay {
                bytes: Bytes::from_static(b"ab")
            }
        );
        assert_eq!(
            next(&mut stream).await,
            TopicStep::Bytes {
                offset: 6,
                bytes: Bytes::from_static(b"c\x1b[6n")
            }
        );
        assert!(quiet(&mut stream).await);
    }

    #[tokio::test]
    async fn replay_comes_in_chunks_that_add_up_to_its_count() {
        let output = Output::new(80, 24);
        let written: Vec<u8> = (0..150 * 1024).map(|i| b'a' + (i % 26) as u8).collect();
        output.push(&written);
        let (snapshot, _, mut stream) = open(&output, None).unwrap();
        assert_eq!(snapshot.replay_bytes, written.len() as u64);
        let mut replayed = Vec::new();
        while replayed.len() < written.len() {
            let TopicStep::Replay { bytes } = next(&mut stream).await else {
                panic!("expected replay");
            };
            assert!(bytes.len() <= MAX_TERMINAL_CHUNK_BYTES);
            replayed.extend_from_slice(&bytes);
        }
        assert_eq!(replayed, written);
        assert!(quiet(&mut stream).await);
    }

    #[tokio::test]
    async fn resumes_at_a_kept_offset_and_refuses_any_other() {
        let output = Output::with_capacity(80, 24, 8);
        output.push(b"abcdef");
        let (snapshot, cursor, mut stream) = open(&output, Some("2")).unwrap();
        assert_eq!((snapshot.end, snapshot.replay_bytes), (2, 0));
        assert_eq!(cursor, "2");
        assert_eq!(
            next(&mut stream).await,
            TopicStep::Bytes {
                offset: 2,
                bytes: Bytes::from_static(b"cdef")
            }
        );
        output.push(b"ghij");
        for refused in ["1", "11", "x"] {
            let error = open(&output, Some(refused)).err().unwrap();
            assert_eq!(error.reason.as_deref(), Some(minicode_runtime::STREAM_GAP));
        }
        assert!(open(&output, Some("10")).is_ok());
    }

    #[tokio::test]
    async fn a_reader_behind_the_ring_ends_gap() {
        let output = Output::new(80, 24);
        let (_, _, mut stream) = open(&output, None).unwrap();
        let flood: Vec<u8> = (0..2 * RING_BYTES)
            .map(|i| {
                if i % 80 == 79 {
                    b'\n'
                } else {
                    b'a' + (i % 26) as u8
                }
            })
            .collect();
        for chunk in flood.chunks(32 * 1024) {
            output.push(chunk);
        }
        assert_eq!(
            next(&mut stream).await,
            TopicStep::End {
                reason: EndReason::Gap,
                resume_cursor: None
            }
        );
        let (snapshot, _, mut fresh) = open(&output, None).unwrap();
        assert!(snapshot.truncated);
        assert_eq!(snapshot.end, 2 * RING_BYTES as u64);
        let newline = RING_BYTES
            + flood[RING_BYTES..]
                .iter()
                .position(|b| *b == b'\n')
                .unwrap();
        let kept = &flood[newline + 1..];
        assert_eq!(snapshot.replay_bytes, kept.len() as u64);
        let TopicStep::Replay { bytes } = next(&mut fresh).await else {
            panic!("expected replay");
        };
        assert_eq!(&bytes[..], &kept[..bytes.len()]);
    }

    #[tokio::test]
    async fn the_exit_follows_the_last_output_and_the_stream_stays_open() {
        let output = Output::new(80, 24);
        let (_, _, mut stream) = open(&output, None).unwrap();
        output.push(b"last");
        output.exited(exit(7));
        output.push(b"late");
        assert_eq!(
            next(&mut stream).await,
            TopicStep::Bytes {
                offset: 0,
                bytes: Bytes::from_static(b"last")
            }
        );
        let TopicStep::Event(item) = next(&mut stream).await else {
            panic!("expected the exit");
        };
        assert_eq!(item.cursor, "4");
        let event: TerminalEvent = serde_json::from_value(item.data.to_value()).unwrap();
        assert_eq!(event.exit, Some(exit(7)));
        assert!(quiet(&mut stream).await);

        let (snapshot, _, mut later) = open(&output, None).unwrap();
        assert_eq!(snapshot.exit, Some(exit(7)));
        assert_eq!((snapshot.end, snapshot.replay_bytes), (4, 4));
        assert!(matches!(next(&mut later).await, TopicStep::Replay { .. }));
        assert!(quiet(&mut later).await);

        let (snapshot, _, mut resumed) = open(&output, Some("2")).unwrap();
        assert_eq!(snapshot.exit, None);
        assert!(matches!(
            next(&mut resumed).await,
            TopicStep::Bytes { offset: 2, .. }
        ));
        assert!(matches!(next(&mut resumed).await, TopicStep::Event(_)));
    }

    fn answer(seq: u64, applied: u64) -> TerminalEvent {
        TerminalEvent {
            input_ack: Some(TerminalInputAck { seq, applied }),
            ..TerminalEvent::default()
        }
    }

    fn event_of(step: TopicStep) -> (TerminalEvent, String) {
        let TopicStep::Event(item) = step else {
            panic!("expected an event, got {step:?}");
        };
        (
            serde_json::from_value(item.data.to_value()).unwrap(),
            item.cursor,
        )
    }

    #[tokio::test]
    async fn answers_come_before_more_output_and_the_newest_replaces_the_rest() {
        let output = Output::new(80, 24);
        output.push(b"ab");
        let (_, _, mut stream) = open(&output, Some("0")).unwrap();
        let answers = Arc::clone(&stream.answers);
        answers.put(answer(1, 1));
        answers.put(answer(2, 2));
        assert_eq!(
            event_of(next(&mut stream).await),
            (answer(2, 2), "0".into())
        );
        assert!(matches!(
            next(&mut stream).await,
            TopicStep::Bytes { offset: 0, .. }
        ));
        assert!(quiet(&mut stream).await);

        let waiting = tokio::spawn(async move {
            let step = next(&mut stream).await;
            (step, stream)
        });
        tokio::task::yield_now().await;
        answers.put(answer(3, 3));
        let (step, mut stream) = waiting.await.unwrap();
        assert_eq!(event_of(step), (answer(3, 3), "2".into()));

        output.exited(exit(0));
        let (event, _) = event_of(next(&mut stream).await);
        assert_eq!(event.exit, Some(exit(0)));
        answers.put(answer(4, 3));
        assert_eq!(event_of(next(&mut stream).await).0, answer(4, 3));
        assert!(quiet(&mut stream).await);
    }

    #[tokio::test]
    async fn a_waiting_stream_wakes_for_new_output() {
        let output = Output::new(80, 24);
        let (_, _, mut stream) = open(&output, None).unwrap();
        let waiting = tokio::spawn(async move { next(&mut stream).await });
        tokio::task::yield_now().await;
        output.push(b"x");
        assert_eq!(
            waiting.await.unwrap(),
            TopicStep::Bytes {
                offset: 0,
                bytes: Bytes::from_static(b"x")
            }
        );
    }
}

use minicode_kernel::LogCause;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use super::connection::{Conn, SUBSCRIPTIONS};
use super::dispatch::{Name, Route, relay_step, route, stamp_app};
use super::outbound::{Resume, SUBSCRIBER_BYTES, SubFrame, SubState, topic_priority};
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode, LimitInfo};
use minicode_protocol::binary::{self, BinaryFrame, InputKind};
use minicode_protocol::relay::{self, Kind, PartRelay, RelayError};
use minicode_protocol::{EndReason, Part, ServerFrame, TopicKind};
use minicode_runtime::relay::{Credit, encode, encode_parts, rewrite_whole};
use minicode_runtime::{
    BINARY_FEATURE, CallContext, RelayFrame, RelayStream, Relayed, STREAM_GAP, TopicInput,
    TopicItem, TopicStep, TopicStream,
};

const STALL: Duration = Duration::from_secs(15);

enum Opened {
    Local(TopicItem, Box<dyn TopicStream>, TopicKind),
    Remote(Box<dyn RelayStream>),
}

pub(crate) struct SubEntry {
    state: Arc<SubState>,
    cancel: CancellationToken,
    input: Arc<Mutex<Option<Arc<dyn TopicInput>>>>,
}

struct Sub {
    conn: Arc<Conn>,
    id: u64,
    state: Arc<SubState>,
    cancel: CancellationToken,
    prefix: Option<String>,
    have: Option<String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub async fn next_local(
    state: &SubState,
    kind: TopicKind,
    stream: &mut dyn TopicStream,
) -> Option<TopicStep> {
    state.room(kind).await;
    stream.next().await
}

pub(crate) fn open(
    conn: &Arc<Conn>,
    id: u64,
    topic: String,
    params: Value,
    cursor: Option<String>,
    env: Option<String>,
    have: Option<String>,
) {
    {
        let subs = conn.subs();
        if !subs.contains_key(&id) && subs.len() >= SUBSCRIPTIONS {
            let actual = subs.len() + 1;
            drop(subs);
            conn.out.frame(&ServerFrame::End {
                id,
                reason: EndReason::LimitExceeded,
                resume_cursor: None,
                error: Some(BackendError::limit(
                    LimitExceeded {
                        name: "subscriptions",
                        limit: SUBSCRIPTIONS as u64,
                        actual: actual as u64,
                    },
                    "too many subscriptions",
                )),
            });
            return;
        }
    }
    let state = Arc::new(SubState::new(topic_priority(&topic)));
    let cancel = conn.closed.child_token();
    let input = Arc::new(Mutex::new(None));
    let entry = SubEntry {
        state: Arc::clone(&state),
        cancel: cancel.clone(),
        input: Arc::clone(&input),
    };
    if let Some(old) = conn.subs().insert(id, entry) {
        old.state.finish();
        old.state.skip_queued();
        old.cancel.cancel();
    }
    let sub = Sub {
        conn: Arc::clone(conn),
        id,
        state,
        cancel,
        prefix: None,
        have,
    };
    let span = tracing::info_span!(
        "subscription",
        connection_id = conn.connection_id.as_str(),
        sub_id = id,
    );
    tokio::spawn(sub.run(topic, params, cursor, env, input).instrument(span));
}

pub(crate) fn fail(conn: &Conn, id: u64) {
    if let Some(entry) = conn.subs().remove(&id) {
        entry.state.finish();
        entry.state.skip_queued();
        entry.cancel.cancel();
    }
    conn.out.frame(&ServerFrame::End {
        id,
        reason: EndReason::Failed,
        resume_cursor: None,
        error: Some(
            BackendError::new(ErrorCode::BadRequest, "the sub frame doesn't decode")
                .with_reason("invalid_frame"),
        ),
    });
}

pub(crate) fn unsubscribe(conn: &Conn, id: u64) {
    let Some(entry) = conn.subs().remove(&id) else {
        return;
    };
    end(
        conn,
        id,
        &entry.state,
        &entry.cancel,
        (EndReason::Unsubscribed, None),
        Resume::None,
        true,
    );
}

pub(crate) fn skip_all(conn: &Conn) {
    for entry in conn.subs().values() {
        entry.state.skip_queued();
    }
}

type InputTarget = (
    Option<Arc<dyn TopicInput>>,
    Arc<SubState>,
    CancellationToken,
);

fn input_target(conn: &Conn, id: u64) -> Option<InputTarget> {
    conn.subs().get(&id).map(|entry| {
        (
            lock(&entry.input).clone(),
            Arc::clone(&entry.state),
            entry.cancel.clone(),
        )
    })
}

pub(crate) fn input(conn: &Conn, id: u64, bytes: &[u8], kind: InputKind) {
    let Some((Some(input), state, cancel)) = input_target(conn, id) else {
        tracing::debug!(sub = id, "dropped input for a subscription that takes none");
        return;
    };
    if let Err(error) = input.input(Bytes::copy_from_slice(bytes), kind) {
        tracing::info!(
            event = "subscription.input_refused",
            sub = id,
            error_kind = %error.cause(),
            "subscription input refused: {}",
            error.message
        );
        if !report_refusal(conn, id, &state, &cancel, input.as_ref(), &error) {
            let reason = match error.code {
                ErrorCode::LimitExceeded => EndReason::LimitExceeded,
                _ => EndReason::Failed,
            };
            forget(conn, id, &state);
            end(
                conn,
                id,
                &state,
                &cancel,
                (reason, Some(error)),
                Resume::None,
                true,
            );
        }
    }
}

pub(crate) fn input_too_large(conn: &Conn, id: u64, limit: &LimitInfo) {
    let error = BackendError {
        message: format!("terminal input is too large for one frame: {limit}"),
        limit: Some(Box::new(limit.clone())),
        ..BackendError::new(ErrorCode::LimitExceeded, "")
    };
    tracing::info!(
        event = "subscription.input_refused",
        error_kind = %error.cause(),
        sub = id,
        "{}",
        error.message
    );
    if let Some((Some(input), state, cancel)) = input_target(conn, id)
        && report_refusal(conn, id, &state, &cancel, input.as_ref(), &error)
    {
        return;
    }
    let Some(entry) = conn.subs().remove(&id) else {
        return;
    };
    end(
        conn,
        id,
        &entry.state,
        &entry.cancel,
        (EndReason::LimitExceeded, Some(error)),
        Resume::None,
        true,
    );
}

fn report_refusal(
    conn: &Conn,
    id: u64,
    state: &Arc<SubState>,
    cancel: &CancellationToken,
    input: &dyn TopicInput,
    error: &BackendError,
) -> bool {
    let Some(data) = input.refusal(error) else {
        return false;
    };
    let position = state.position();
    let Some(cursor) = position.clone() else {
        return true;
    };
    if state.finished() {
        return true;
    }
    let text = encode(&ServerFrame::evt(id, data, cursor.clone()));
    if fits(conn, id, state, cancel, text.len()) {
        conn.out.sub(state, SubFrame::Text { text, cursor });
    }
    true
}

fn forget(conn: &Conn, id: u64, state: &Arc<SubState>) {
    let mut subs = conn.subs();
    if subs
        .get(&id)
        .is_some_and(|entry| Arc::ptr_eq(&entry.state, state))
    {
        subs.remove(&id);
    }
}

fn end(
    conn: &Conn,
    id: u64,
    state: &Arc<SubState>,
    cancel: &CancellationToken,
    ending: (EndReason, Option<BackendError>),
    resume: Resume,
    skip: bool,
) {
    if !state.finish() {
        return;
    }
    if skip {
        state.skip_queued();
    }
    cancel.cancel();
    conn.out.sub(
        state,
        SubFrame::End {
            id,
            reason: ending.0,
            error: ending.1,
            resume,
        },
    );
}

impl Sub {
    async fn run(
        mut self,
        topic: String,
        params: Value,
        cursor: Option<String>,
        env: Option<String>,
        input: Arc<Mutex<Option<Arc<dyn TopicInput>>>>,
    ) {
        let cancel = self.cancel.clone();
        let resumed = cursor.is_some();
        let opened = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            opened = self.open(&topic, params, cursor, env) => opened,
        };
        if opened.is_ok() {
            tracing::debug!(
                event = "subscription.opened",
                outcome = if resumed { "resumed" } else { "fresh" },
                topic = topic.as_str(),
            );
        }
        let (first, mut stream, kind) = match opened {
            Ok(Opened::Local(first, stream, kind)) => (first, stream, kind),
            Ok(Opened::Remote(stream)) => return self.relay(stream, input).await,
            Err((reason, error)) => return self.end_error(reason, Resume::None, false, error),
        };
        *lock(&input) = stream.input();
        if !self.queue_item(true, first).await {
            return;
        }
        loop {
            let step = tokio::select! {
                biased;
                () = self.cancel.cancelled() => return,
                step = next_local(&self.state, kind, stream.as_mut()) => step,
            };
            let more = match step {
                Some(TopicStep::Event(item)) => self.queue_item(false, item).await,
                Some(TopicStep::Bytes { offset, bytes }) => {
                    let cursor_at = |at: u64| Some(self.wire_cursor(at.to_string()));
                    self.push_bytes(offset, &bytes, cursor_at, None)
                }
                Some(TopicStep::Replay { bytes }) => self.push_replay(&bytes, None),
                Some(TopicStep::End {
                    reason,
                    resume_cursor,
                }) => {
                    let resume = match resume_cursor {
                        Some(cursor) => Resume::Cursor(self.wire_cursor(cursor)),
                        None => Resume::None,
                    };
                    self.end(reason, resume, false);
                    false
                }
                None => {
                    self.forget();
                    false
                }
            };
            if !more {
                return;
            }
        }
    }

    async fn open(
        &mut self,
        topic: &str,
        params: Value,
        cursor: Option<String>,
        env: Option<String>,
    ) -> Result<Opened, (EndReason, Option<BackendError>)> {
        let conn = Arc::clone(&self.conn);
        let Some(entry) = conn.shared.registry.topic_entry(topic).cloned() else {
            tracing::debug!(topic, "subscription to an unknown topic");
            return Err((
                EndReason::NotFound,
                Some(BackendError::new(
                    ErrorCode::NotFound,
                    format!("unknown topic {topic}"),
                )),
            ));
        };
        let routed = route(&conn, topic, Name::Topic, entry.attrs, env.as_deref());
        let ctx = CallContext {
            client: conn.client.clone(),
            connection: conn.connection,
            env,
            grant: conn.grant.clone(),
            command_id: None,
            cancel: self.cancel.clone(),
        };
        match routed {
            Err(error) => {
                tracing::debug!(topic, error_kind = %error.cause(), reason = ?error.reason, "subscription refused");
                let reason = match error.code {
                    ErrorCode::Unavailable => EndReason::EnvironmentOffline,
                    _ => EndReason::Forbidden,
                };
                Err((reason, Some(error)))
            }
            Ok(Route::Remote { gateway, env }) => {
                let opened = match stamp_app(&ctx.client, params) {
                    Ok(params) => gateway.subscribe(&env, ctx, topic, params, cursor).await,
                    Err(error) => Err(error),
                };
                opened.map(Opened::Remote).map_err(|error| {
                    log_open_failure(topic, &error);
                    let reason = match error.code {
                        ErrorCode::NotFound => EndReason::NotFound,
                        ErrorCode::Forbidden => EndReason::Forbidden,
                        ErrorCode::Unavailable => EndReason::EnvironmentOffline,
                        _ => EndReason::Failed,
                    };
                    (reason, Some(error))
                })
            }
            Ok(Route::Local) => {
                let boot = &conn.shared.boot_id;
                let cursor = match entry.kind {
                    TopicKind::Delta => cursor,
                    TopicKind::Value => cursor.and_then(|cursor| strip_boot(&cursor, boot)),
                    TopicKind::Stream => match cursor {
                        None => None,
                        Some(cursor) => {
                            Some(strip_boot(&cursor, boot).ok_or((EndReason::Gap, None))?)
                        }
                    },
                };
                if entry.kind != TopicKind::Delta {
                    self.prefix = Some(format!("{boot}."));
                }
                if entry.kind != TopicKind::Value {
                    self.have = None;
                }
                entry
                    .handler
                    .open(ctx, params, cursor)
                    .await
                    .map(|(first, stream)| Opened::Local(first, stream, entry.kind))
                    .map_err(|error| {
                        log_open_failure(topic, &error);
                        let reason = match error.code {
                            ErrorCode::NotFound if error.reason.as_deref() == Some(STREAM_GAP) => {
                                EndReason::Gap
                            }
                            ErrorCode::NotFound => EndReason::NotFound,
                            _ => EndReason::Failed,
                        };
                        (reason, Some(error))
                    })
            }
        }
    }

    async fn relay(
        self,
        mut stream: Box<dyn RelayStream>,
        input: Arc<Mutex<Option<Arc<dyn TopicInput>>>>,
    ) {
        let budget = stream.budget();
        let mut parts: Option<PartRelay> = None;
        let mut boot: Option<String> = None;
        *lock(&input) = stream.input();
        loop {
            let changed = budget.hold_changed().notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let stall = budget.held_since().map(|since| since + STALL);
            let frame = tokio::select! {
                biased;
                () = self.cancel.cancelled() => return,
                () = tokio::time::sleep_until(stall.unwrap_or_else(tokio::time::Instant::now)),
                    if stall.is_some() =>
                {
                    let actual = STALL.as_millis() as u64 + tokio::time::Instant::now().saturating_duration_since(stall.expect("stall is present")).as_millis() as u64;
                    let error = BackendError::limit(LimitExceeded { name: "forwarded_hold_ms", limit: STALL.as_millis() as u64, actual }, "a forwarded subscriber held its link too long");
                    tracing::warn!(
                        event = "subscription.stalled",
                        sub = self.id,
                        "a forwarded subscriber held its link too long: \
                         {}", error.limit.as_ref().expect("limit is present")
                    );
                    return self.end_error(EndReason::Overflow, Resume::LastWritten, true, Some(error));
                }
                () = &mut changed => continue,
                frame = stream.next() => frame,
            };
            let Some(Relayed { frame, bytes }) = frame else {
                return self.end(EndReason::EnvironmentOffline, Resume::LastWritten, false);
            };
            let credit = Credit::received(Arc::clone(&budget), bytes);
            let more = match frame {
                RelayFrame::Text(text) if parts.is_none() => {
                    self.relay_whole(&text, credit, &mut boot).await
                }
                RelayFrame::Part(part) => {
                    self.relay_part(&mut parts, &part, credit, &mut boot).await
                }
                RelayFrame::Bytes { offset, bytes } => {
                    let boot = boot.clone();
                    let cursor_at = |at| boot.as_ref().map(|boot| format!("{boot}.{at}"));
                    self.push_bytes(offset, &bytes, cursor_at, Some(credit))
                }
                RelayFrame::Replay { bytes } => self.push_replay(&bytes, Some(credit)),
                RelayFrame::End {
                    reason,
                    resume_cursor,
                    error,
                } => {
                    let resume = resume_cursor.map_or(Resume::None, Resume::Cursor);
                    self.end_error(reason, resume, false, error);
                    false
                }
                RelayFrame::Overflow { asked } => self.overflowed(asked),
                RelayFrame::Text(_) => self.relay_broken(
                    "a whole frame came in the middle of another one's parts".to_owned(),
                ),
            };
            if !more {
                return;
            }
        }
    }

    async fn relay_whole(&self, text: &str, credit: Credit, boot: &mut Option<String>) -> bool {
        let (kind, pieces) = match rewrite_whole(text, self.id) {
            Ok(rewritten) => rewritten,
            Err(error) => return self.relay_failed(error),
        };
        if !matches!(kind, Kind::Snap | Kind::Evt) {
            return self.relay_broken(format!("a forwarded subscription sent a {kind:?} frame"));
        }
        let Some(cursor) = relay::cursor_of(text) else {
            return self.relay_broken("a forwarded item has no cursor".to_owned());
        };
        self.queue_pieces(pieces, Some(cursor), credit, boot).await
    }

    async fn relay_part(
        &self,
        parts: &mut Option<PartRelay>,
        part: &Part,
        credit: Credit,
        boot: &mut Option<String>,
    ) -> bool {
        let out = match relay_step(parts, part, self.id) {
            Ok(out) => out,
            Err(error) => return self.relay_failed(error),
        };
        let Some(relay) = parts.as_ref() else {
            return false;
        };
        if !matches!(relay.kind(), Kind::Snap | Kind::Evt) {
            return self.relay_broken(format!(
                "a forwarded subscription sent a {:?} frame",
                relay.kind()
            ));
        }
        if !relay.complete() {
            return self
                .queue_pieces(encode_parts(out), None, credit, boot)
                .await;
        }
        let Some(cursor) = relay.cursor() else {
            return self.relay_broken("a forwarded item has no cursor".to_owned());
        };
        *parts = None;
        self.queue_pieces(encode_parts(out), Some(cursor), credit, boot)
            .await
    }

    async fn queue_pieces(
        &self,
        pieces: Vec<String>,
        cursor: Option<String>,
        credit: Credit,
        boot: &mut Option<String>,
    ) -> bool {
        let sizes: Vec<usize> = pieces.iter().map(String::len).collect();
        let credits = match credit.split(&sizes) {
            Ok(credits) => credits,
            Err(asked) => return self.overflowed(asked),
        };
        let prepared = tokio::select! {
            biased;
            () = self.cancel.cancelled() => return false,
            prepared = self.conn.out.prepare_pieces(pieces) => prepared,
        };
        let Some(messages) = prepared else {
            return false;
        };
        let mut position = self.state.position();
        if self.cancel.is_cancelled() || self.state.finished() {
            return false;
        }
        let last = messages.len().saturating_sub(1);
        for ((index, message), credit) in messages.into_iter().enumerate().zip(credits) {
            let cursor = if index == last { cursor.clone() } else { None };
            self.conn.out.sub(
                &self.state,
                SubFrame::Prepared {
                    messages: [message].into(),
                    bytes: 0,
                    cursor,
                    credit: Some(credit),
                },
            );
        }
        if let Some(cursor) = cursor {
            if let Some((remote_boot, _)) = cursor.rsplit_once('.') {
                *boot = Some(remote_boot.to_owned());
            }
            *position = Some(cursor);
        }
        true
    }

    fn overflowed(&self, asked: usize) -> bool {
        tracing::warn!(
            event = "subscription.overflow",
            sub = self.id,
            "a forwarded subscriber fell behind: subscriber_bytes={SUBSCRIBER_BYTES}, asked for \
             {asked}"
        );
        self.end_error(
            EndReason::Overflow,
            Resume::LastWritten,
            true,
            Some(BackendError::limit(
                LimitExceeded {
                    name: "subscriber_bytes",
                    limit: SUBSCRIBER_BYTES as u64,
                    actual: asked as u64,
                },
                "a forwarded subscriber fell behind",
            )),
        );
        false
    }

    fn relay_broken(&self, why: String) -> bool {
        tracing::warn!(event = "subscription.relay_broken", sub = self.id, "{why}");
        self.end(EndReason::Failed, Resume::LastWritten, false);
        false
    }

    fn relay_failed(&self, error: RelayError) -> bool {
        match error {
            error @ RelayError::InvalidFrame(_) => {
                self.end_error(
                    EndReason::Failed,
                    Resume::LastWritten,
                    false,
                    Some(minicode_runtime::relay::relay_failure(error)),
                );
                false
            }
            RelayError::Limit(limit) => {
                tracing::warn!(
                    event = "subscription.relay_limit",
                    sub = self.id,
                    "a forwarded frame is too large: {limit}"
                );
                self.end_error(
                    EndReason::LimitExceeded,
                    Resume::LastWritten,
                    true,
                    Some(BackendError {
                        message: format!("a forwarded frame is too large: {limit}"),
                        limit: Some(Box::new(limit)),
                        ..BackendError::new(ErrorCode::LimitExceeded, "")
                    }),
                );
                false
            }
            RelayError::Protocol(why) => self.relay_broken(why),
        }
    }

    fn wire_cursor(&self, cursor: String) -> String {
        match &self.prefix {
            Some(prefix) => format!("{prefix}{cursor}"),
            None => cursor,
        }
    }

    async fn queue_item(&self, snapshot: bool, mut item: TopicItem) -> bool {
        let cursor = self.wire_cursor(std::mem::take(&mut item.cursor));
        let text = item.frame_text(self.id, snapshot, &cursor, self.have.as_deref());
        let raw_bytes = text.len();
        if !self.fits(raw_bytes) {
            return false;
        }
        let prepared = tokio::select! {
            biased;
            () = self.cancel.cancelled() => return false,
            prepared = self.conn.out.prepare_text(text) => prepared,
        };
        let Some(messages) = prepared else {
            return false;
        };
        let mut position = self.state.position();
        if self.cancel.is_cancelled() || self.state.finished() {
            return false;
        }
        if !self.fits(raw_bytes) {
            return false;
        }
        *position = Some(cursor.clone());
        self.conn.out.sub(
            &self.state,
            SubFrame::Prepared {
                messages,
                bytes: raw_bytes,
                cursor: Some(cursor),
                credit: None,
            },
        );
        true
    }

    fn push_bytes(
        &self,
        offset: u64,
        bytes: &[u8],
        cursor_at: impl Fn(u64) -> Option<String>,
        credit: Option<Credit>,
    ) -> bool {
        if !self.binary_allowed() {
            return false;
        }
        let mut at = offset;
        let frames: Vec<(Vec<u8>, Option<String>)> = binary::chunks(bytes)
            .map(|chunk| {
                let frame = binary::encode(&BinaryFrame::TerminalOutput {
                    sub: self.id,
                    offset: at,
                    bytes: chunk,
                });
                at += chunk.len() as u64;
                (frame, cursor_at(at))
            })
            .collect();
        let mut position = self.state.position();
        let sizes: Vec<usize> = frames.iter().map(|(frame, _)| frame.len()).collect();
        let Some(credits) = self.binary_credits(&sizes, credit) else {
            return false;
        };
        for ((frame, cursor), credit) in frames.into_iter().zip(credits) {
            if let Some(cursor) = &cursor {
                *position = Some(cursor.clone());
            }
            self.conn.out.sub(
                &self.state,
                SubFrame::Binary {
                    frame,
                    cursor,
                    credit,
                },
            );
        }
        true
    }

    fn push_replay(&self, bytes: &[u8], credit: Option<Credit>) -> bool {
        if !self.binary_allowed() {
            return false;
        }
        let frames: Vec<Vec<u8>> = binary::chunks(bytes)
            .map(|chunk| {
                binary::encode(&BinaryFrame::TerminalReplay {
                    sub: self.id,
                    bytes: chunk,
                })
            })
            .collect();
        let _position = self.state.position();
        let sizes: Vec<usize> = frames.iter().map(Vec::len).collect();
        let Some(credits) = self.binary_credits(&sizes, credit) else {
            return false;
        };
        for (frame, credit) in frames.into_iter().zip(credits) {
            self.conn.out.sub(
                &self.state,
                SubFrame::Binary {
                    frame,
                    cursor: None,
                    credit,
                },
            );
        }
        true
    }

    fn binary_credits(
        &self,
        sizes: &[usize],
        credit: Option<Credit>,
    ) -> Option<Vec<Option<Credit>>> {
        match credit {
            Some(credit) => match credit.split(sizes) {
                Ok(credits) => Some(credits.into_iter().map(Some).collect()),
                Err(asked) => {
                    self.overflowed(asked);
                    None
                }
            },
            None => self
                .fits(sizes.iter().sum())
                .then(|| sizes.iter().map(|_| None).collect()),
        }
    }

    fn binary_allowed(&self) -> bool {
        if self.conn.client.has_feature(BINARY_FEATURE) {
            return true;
        }
        tracing::warn!(
            event = "subscription.binary_unsupported",
            sub = self.id,
            "a topic sent bytes to a client without the binary feature"
        );
        self.end(EndReason::Failed, Resume::None, false);
        false
    }

    fn fits(&self, bytes: usize) -> bool {
        fits(&self.conn, self.id, &self.state, &self.cancel, bytes)
    }

    fn end(&self, reason: EndReason, resume: Resume, skip: bool) {
        self.end_error(reason, resume, skip, None);
    }

    fn end_error(
        &self,
        reason: EndReason,
        resume: Resume,
        skip: bool,
        error: Option<BackendError>,
    ) {
        let code = error.as_ref().map(|error| error.code.as_str());
        match reason {
            EndReason::Gap => {
                tracing::info!(event = "subscription.gap", outcome = reason.as_str(), code)
            }
            EndReason::Overflow | EndReason::Failed | EndReason::EnvironmentOffline => {
                tracing::info!(
                    event = "subscription.ended",
                    outcome = reason.as_str(),
                    code
                );
            }
            _ => tracing::debug!(
                event = "subscription.ended",
                outcome = reason.as_str(),
                code
            ),
        }
        forget(&self.conn, self.id, &self.state);
        end(
            &self.conn,
            self.id,
            &self.state,
            &self.cancel,
            (reason, error),
            resume,
            skip,
        );
    }

    fn forget(&self) {
        self.state.finish();
        forget(&self.conn, self.id, &self.state);
    }
}

fn fits(
    conn: &Conn,
    id: u64,
    state: &Arc<SubState>,
    cancel: &CancellationToken,
    bytes: usize,
) -> bool {
    let queued = state.queued();
    let needed = queued + bytes;
    if queued == 0 || needed <= SUBSCRIBER_BYTES {
        return true;
    }
    tracing::warn!(
        event = "subscription.overflow",
        sub = id,
        error_kind = "limit.subscriber_bytes",
        max = SUBSCRIBER_BYTES as u64,
        asked_for = needed as u64,
    );
    forget(conn, id, state);
    end(
        conn,
        id,
        state,
        cancel,
        (
            EndReason::Overflow,
            Some(BackendError::limit(
                LimitExceeded {
                    name: "subscriber_bytes",
                    limit: SUBSCRIBER_BYTES as u64,
                    actual: needed as u64,
                },
                "the subscriber fell behind",
            )),
        ),
        Resume::LastWritten,
        true,
    );
    false
}

fn log_open_failure(topic: &str, error: &BackendError) {
    tracing::info!(
        event = "subscription.open_failed",
        topic,
        error_kind = %error.cause(),
        reason = error.reason.as_deref(),
        "a subscription failed to open: {}",
        error.message
    );
}

fn strip_boot(cursor: &str, boot: &str) -> Option<String> {
    cursor
        .strip_prefix(boot)
        .and_then(|rest| rest.strip_prefix('.'))
        .map(str::to_owned)
}

use minicode_kernel::LogCause;
use std::collections::{HashMap, HashSet};
use std::io;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use futures::future::BoxFuture;
use futures::stream::SplitSink;
use futures::{FutureExt, SinkExt, StreamExt};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_util::sync::CancellationToken;

use super::health::{self, Action, Health};
use super::subscription::{
    Handed, Pushed, RawStep, RawSubscribe, RawSubscription, RelayShared, RelayStep,
    RelaySubscription, Sequence, SubShared, Subscription,
};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, LimitExceeded};
use minicode_protocol::auth::DeviceIdentity;
use minicode_protocol::binary::{self, BinaryFrame, InputKind, MAX_TERMINAL_INPUT_BYTES};
use minicode_protocol::parts::{MultiReassembler, PartError, Reassembler};
use minicode_protocol::relay::{self, Kind};
use minicode_protocol::{
    AppId, BuildStamp, ByeReason, ClientFrame, ClientKind, Hello, HelloClient, Method, Outcome,
    PROTOCOL_GENERATION, Part, ServerFrame, Topic, WS_PATH, Welcome,
};

mod routing;
mod socket;

use self::socket::{Redial, drive, establish};
pub(crate) use self::socket::{header, request};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

const RECONNECT_FIRST_DELAY: Duration = Duration::from_millis(250);
const RECONNECT_MAX_DELAY: Duration = Duration::from_secs(5);

const CLIENT_INPUT_BUDGET: usize = MAX_TERMINAL_INPUT_BYTES;

pub(crate) const WEBVIEW_PROTOCOL: &str = "minicode.1";

pub enum Endpoint {
    Socket(PathBuf),
    Webview {
        port: u16,
        admission: super::remote::Admission,
        origin: String,
    },
    Remote {
        url: String,
        admission: super::remote::Admission,
        origin: String,
    },
    Io(Box<dyn Io>),
}

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send + 'static {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Io for T {}

#[derive(Debug, Clone, Copy)]
pub enum Observed<'a> {
    Sent(&'a str),
    Received(&'a str),
    Reassembled(&'a str),
    SentBinary(&'a [u8]),
    ReceivedBinary(&'a [u8]),
}

pub type FrameObserver = Arc<dyn Fn(Observed<'_>) + Send + Sync>;

#[derive(Clone)]
pub struct ClientOptions {
    pub id: String,
    pub kind: ClientKind,
    pub name: String,
    pub app: Option<AppId>,
    pub device: Option<DeviceIdentity>,
    pub version: Option<String>,
    pub stamp: Option<BuildStamp>,
    pub grant: Option<String>,
    pub features: Vec<String>,
    pub observer: Option<FrameObserver>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RawRequest {
    pub method: String,
    pub params: Value,
    pub command_id: Option<CommandId>,
    pub env: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RawPiece {
    Whole(String),
    Part(Part),
}

pub struct Begun {
    inner: Arc<Inner>,
    id: u64,
    pieces: mpsc::UnboundedReceiver<Result<RawPiece, CallError>>,
    open: bool,
}

impl Begun {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub async fn next(&mut self) -> Option<Result<RawPiece, CallError>> {
        if !self.open {
            return None;
        }
        let piece = self
            .pieces
            .recv()
            .await
            .unwrap_or(Err(CallError::Disconnected { uncertain: false }));
        let last = match &piece {
            Ok(RawPiece::Whole(_)) | Err(_) => true,
            Ok(RawPiece::Part(part)) => part.index + 1 == part.count,
        };
        if last {
            self.open = false;
        }
        Some(piece)
    }

    pub async fn value(mut self) -> Result<Value, CallError> {
        let mut parts = Reassembler::new();
        loop {
            match self.next().await {
                None => {
                    return Err(CallError::Protocol(
                        "the answer ended before its last part".to_owned(),
                    ));
                }
                Some(Err(error)) => return Err(error),
                Some(Ok(RawPiece::Whole(text))) => return outcome_of(&text),
                Some(Ok(RawPiece::Part(part))) => {
                    let joined = parts
                        .push(part)
                        .map_err(|error| reassembly_failure(&error, true, JOIN_FAILED))?;
                    if let Some(text) = joined {
                        return outcome_of(&text);
                    }
                }
            }
        }
    }
}

impl Drop for Begun {
    fn drop(&mut self) {
        if self.open {
            self.inner.abandon(self.id);
        }
    }
}

fn outcome_of(text: &str) -> Result<Value, CallError> {
    match serde_json::from_str::<ServerFrame>(text) {
        Ok(ServerFrame::Res {
            outcome: Outcome::Ok(value),
            ..
        }) => Ok(value),
        Ok(ServerFrame::Res {
            outcome: Outcome::Err(error),
            ..
        }) => Err(CallError::Server(error)),
        Ok(_) | Err(_) => Err(unreadable(
            "cannot decode the server's answer frame".to_owned(),
            true,
        )),
    }
}

const JOIN_FAILED: &str = "cannot reassemble a large frame:";

const LEGACY_JOIN_FAILED: &str = "a large frame on this connection that names no request or \
    subscription couldn't be joined, so every request and subscription on it ends:";

fn unreadable(why: String, answer: bool) -> CallError {
    if answer {
        CallError::Server(BackendError::new(ErrorCode::Internal, why).uncertain())
    } else {
        CallError::Protocol(why)
    }
}

fn reassembly_failure(error: &PartError, answer: bool, sentence: &str) -> CallError {
    match error {
        PartError::TooLarge(limit) => {
            let error = BackendError {
                message: format!("{sentence} {limit}"),
                limit: Some(Box::new(limit.clone())),
                ..BackendError::new(ErrorCode::LimitExceeded, "")
            };
            CallError::Server(if answer { error.uncertain() } else { error })
        }
        PartError::OutOfOrder | PartError::CountMismatch | PartError::IdMismatch => {
            unreadable(format!("{sentence} {error}"), answer)
        }
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ConnectError {
    #[error("the daemon is not running")]
    NotRunning,
    #[error("the daemon refused the connection ({reason:?}): {message}")]
    Refused {
        reason: ByeReason,
        message: String,
        supported: Vec<u32>,
    },
    #[error("{0}")]
    Io(String),
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CallError {
    #[error("{0}")]
    Server(BackendError),
    #[error("{}", if *uncertain {
        "the connection dropped before the answer; the command may or may not have taken effect"
    } else {
        "not connected to the daemon"
    })]
    Disconnected { uncertain: bool },
    #[error("{0}")]
    Protocol(String),
}

impl minicode_kernel::LogCause for ConnectError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            ConnectError::NotRunning => "not_running".into(),
            ConnectError::Refused { reason, .. } => format!("refused/{}", reason.as_str()).into(),
            ConnectError::Io(_) => "io".into(),
        }
    }
}

impl minicode_kernel::LogCause for CallError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            CallError::Server(error) => error.cause(),
            CallError::Disconnected { uncertain: false } => "disconnected".into(),
            CallError::Disconnected { uncertain: true } => "disconnected/uncertain".into(),
            CallError::Protocol(_) => "protocol".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConnectionState {
    Connected {
        welcome: Box<Welcome>,
    },
    Reconnecting {
        attempt: u32,
        error: Option<ConnectError>,
    },
    Closed {
        reason: String,
    },
    Failed {
        error: ConnectError,
    },
}

#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
    _stop: Arc<oneshot::Sender<()>>,
}

impl Client {
    pub async fn connect(endpoint: Endpoint, opts: ClientOptions) -> Result<Client, ConnectError> {
        Client::connect_with(endpoint, opts, false).await
    }

    pub async fn connect_link(
        endpoint: Endpoint,
        opts: ClientOptions,
    ) -> Result<Client, ConnectError> {
        Client::connect_with(endpoint, opts, true).await
    }

    async fn connect_with(
        endpoint: Endpoint,
        opts: ClientOptions,
        health: bool,
    ) -> Result<Client, ConnectError> {
        let hello = Hello {
            protocol: PROTOCOL_GENERATION,
            client: HelloClient {
                id: opts.id,
                kind: opts.kind,
                name: opts.name,
                app: opts.app,
                device: opts.device,
                version: opts.version,
                stamp: opts.stamp,
            },
            grant: opts.grant,
            features: opts.features,
            dial: None,
        };
        let observer = opts.observer;
        let redial = match &endpoint {
            Endpoint::Socket(path) => Some(path.clone()),
            Endpoint::Webview { .. } | Endpoint::Remote { .. } | Endpoint::Io(_) => None,
        };
        let (socket, welcome) = establish(endpoint, &hello, observer.as_ref()).await?;
        let (state, _) = watch::channel(ConnectionState::Connected {
            welcome: Box::new(welcome.clone()),
        });
        let (link, outbound) = link();
        let inner = Arc::new(Inner {
            welcome,
            observer,
            next_id: AtomicU64::new(1),
            shared: Mutex::new(Shared {
                link: Some(link),
                calls: HashMap::new(),
                subs: HashMap::new(),
                relays: HashMap::new(),
                multi: MultiReassembler::new(),
            }),
            state,
            health,
            holders: Mutex::new(HashSet::new()),
            paused: watch::Sender::new(false),
            close: CancellationToken::new(),
            ended: CancellationToken::new(),
        });
        let (stop, stopped) = oneshot::channel();
        let redial = redial.map(|path| Redial { path, hello });
        tokio::spawn(drive(inner.clone(), socket, outbound, stopped, redial));
        Ok(Client {
            inner,
            _stop: Arc::new(stop),
        })
    }

    pub fn welcome(&self) -> &Welcome {
        &self.inner.welcome
    }

    pub fn close(&self) {
        self.inner.close.cancel();
    }

    pub async fn closed(&self) {
        self.inner.ended.cancelled().await;
    }

    pub async fn begin(&self, raw: RawRequest) -> Result<Begun, CallError> {
        let command = raw.command_id.is_some();
        let (pieces, received) = mpsc::unbounded_channel();
        let (ack, acked) = oneshot::channel();
        let id = {
            let mut shared = self.inner.lock();
            let Some(link) = shared.link.clone() else {
                return Err(CallError::Disconnected { uncertain: false });
            };
            let id = self.inner.next_id();
            shared.calls.insert(
                id,
                PendingCall::Raw {
                    pieces,
                    command,
                    sequence: Sequence::default(),
                },
            );
            let frame = encode(&ClientFrame::Req {
                id,
                method: raw.method,
                params: raw.params,
                command_id: raw.command_id.map(|id| id.0),
                env: raw.env,
                have: None,
            });
            if link.send_acked(frame, ack).is_err() {
                shared.calls.remove(&id);
                return Err(CallError::Disconnected { uncertain: false });
            }
            id
        };
        let mut begun = Begun {
            inner: Arc::clone(&self.inner),
            id,
            pieces: received,
            open: true,
        };
        let failure = match acked.await {
            Ok(true) => return Ok(begun),
            Ok(false) => CallError::Disconnected { uncertain: command },
            Err(_) => CallError::Disconnected { uncertain: false },
        };
        begun.open = false;
        self.inner.lock().calls.remove(&id);
        Err(failure)
    }

    pub fn subscribe_relay(&self, raw: RawSubscribe) -> Result<RelaySubscription, CallError> {
        let mut shared = self.inner.lock();
        let Some(link) = shared.link.clone() else {
            return Err(CallError::Disconnected { uncertain: false });
        };
        let id = self.inner.next_id();
        let relay = Arc::new(RelayShared::new(id));
        shared.relays.insert(id, Arc::clone(&relay));
        let frame = encode(&ClientFrame::Sub {
            id,
            topic: raw.topic,
            params: raw.params,
            cursor: raw.cursor,
            env: raw.env,
            have: None,
        });
        if link.send(frame).is_err() {
            shared.relays.remove(&id);
            return Err(CallError::Disconnected { uncertain: false });
        }
        drop(shared);
        Ok(RelaySubscription::new(Arc::clone(&self.inner), relay))
    }

    pub fn hold(&self, holder: u64, held: bool) {
        self.inner.hold(holder, held);
    }

    pub async fn call<M: Method>(&self, params: M::Params) -> Result<M::Result, CallError> {
        self.typed::<M>(None, params).await
    }

    pub async fn command<M: Method>(
        &self,
        id: CommandId,
        params: M::Params,
    ) -> Result<M::Result, CallError> {
        self.typed::<M>(Some(id), params).await
    }

    pub async fn request(&self, raw: RawRequest) -> Result<Value, CallError> {
        let command = raw.command_id.is_some();
        let (reply, replied) = oneshot::channel();
        let id = {
            let mut shared = self.inner.lock();
            let Some(link) = shared.link.clone() else {
                return Err(CallError::Disconnected { uncertain: false });
            };
            let id = self.inner.next_id();
            shared
                .calls
                .insert(id, PendingCall::Value { reply, command });
            let frame = encode(&ClientFrame::Req {
                id,
                method: raw.method,
                params: raw.params,
                command_id: raw.command_id.map(|id| id.0),
                env: raw.env,
                have: None,
            });
            if link.send(frame).is_err() {
                shared.calls.remove(&id);
                return Err(CallError::Disconnected { uncertain: false });
            }
            id
        };
        let mut pending = CancelOnDrop {
            inner: &self.inner,
            id,
            armed: true,
        };
        let answer = match replied.await {
            Ok(answer) => answer,
            Err(_) => Err(CallError::Disconnected { uncertain: command }),
        };
        pending.armed = false;
        answer
    }

    pub async fn subscribe<T: Topic>(
        &self,
        params: T::Params,
        cursor: Option<String>,
    ) -> Result<Subscription<T>, CallError> {
        let params = serde_json::to_value(params).map_err(|error| {
            CallError::Protocol(format!("cannot encode {} params: {error}", T::NAME))
        })?;
        let raw = self
            .subscribe_raw(RawSubscribe {
                topic: T::NAME.to_owned(),
                params,
                cursor,
                env: None,
            })
            .await?;
        Ok(Subscription::new(raw))
    }

    pub async fn subscribe_raw(&self, raw: RawSubscribe) -> Result<RawSubscription, CallError> {
        let (ready, readied) = oneshot::channel();
        let shared = {
            let mut shared = self.inner.lock();
            let Some(link) = shared.link.clone() else {
                return Err(CallError::Disconnected { uncertain: false });
            };
            let id = self.inner.next_id();
            let sub = Arc::new(SubShared::new(raw, id, ready));
            shared.subs.insert(id, sub.clone());
            if link.send(sub_frame(id, &sub)).is_err() {
                shared.subs.remove(&id);
                return Err(CallError::Disconnected { uncertain: false });
            }
            sub
        };
        let subscription = RawSubscription::new(self.inner.clone(), shared);
        match readied.await {
            Ok(()) => Ok(subscription),
            Err(_) => Err(CallError::Disconnected { uncertain: false }),
        }
    }

    pub fn state(&self) -> watch::Receiver<ConnectionState> {
        self.inner.state.subscribe()
    }

    async fn typed<M: Method>(
        &self,
        command_id: Option<CommandId>,
        params: M::Params,
    ) -> Result<M::Result, CallError> {
        let params = serde_json::to_value(params).map_err(|error| {
            CallError::Protocol(format!("cannot encode {} params: {error}", M::NAME))
        })?;
        let value = self
            .request(RawRequest {
                method: M::NAME.to_owned(),
                params,
                command_id,
                env: None,
            })
            .await?;
        serde_json::from_value(value).map_err(|error| {
            unreadable(
                format!("cannot decode the {} result: {error}", M::NAME),
                true,
            )
        })
    }
}

struct CancelOnDrop<'a> {
    inner: &'a Inner,
    id: u64,
    armed: bool,
}

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.inner.abandon(self.id);
        }
    }
}

pub(crate) struct Inner {
    welcome: Welcome,
    observer: Option<FrameObserver>,
    next_id: AtomicU64,
    shared: Mutex<Shared>,
    state: watch::Sender<ConnectionState>,
    health: bool,
    holders: Mutex<HashSet<u64>>,
    paused: watch::Sender<bool>,
    close: CancellationToken,
    ended: CancellationToken,
}

struct Shared {
    link: Option<Link>,
    calls: HashMap<u64, PendingCall>,
    subs: HashMap<u64, Arc<SubShared>>,
    relays: HashMap<u64, Arc<RelayShared>>,
    multi: MultiReassembler,
}

enum PendingCall {
    Value {
        reply: oneshot::Sender<Result<Value, CallError>>,
        command: bool,
    },
    Raw {
        pieces: mpsc::UnboundedSender<Result<RawPiece, CallError>>,
        command: bool,
        sequence: Sequence,
    },
}

impl PendingCall {
    fn fail(self, error: CallError) {
        match self {
            PendingCall::Value { reply, .. } => {
                let _ = reply.send(Err(error));
            }
            PendingCall::Raw { pieces, .. } => {
                let _ = pieces.send(Err(error));
            }
        }
    }

    fn command(&self) -> bool {
        match self {
            PendingCall::Value { command, .. } | PendingCall::Raw { command, .. } => *command,
        }
    }
}

enum Ended {
    Stopped,
    Closed,
    Dropped(String),
    Fatal(ConnectError),
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn observe(&self, frame: Observed<'_>) {
        if let Some(observer) = &self.observer {
            observer(frame);
        }
    }

    fn abandon(&self, id: u64) {
        let mut shared = self.lock();
        shared.multi.discard(id);
        if shared.calls.remove(&id).is_some()
            && let Some(link) = &shared.link
        {
            let _ = link.send(encode(&ClientFrame::Cancel { id }));
        }
    }

    pub(crate) fn unsubscribe(&self, sub: &SubShared) {
        sub.close();
        let mut shared = self.lock();
        let id = sub.wire_id();
        shared.multi.discard(id);
        if shared.subs.remove(&id).is_some()
            && let Some(link) = &shared.link
        {
            let _ = link.send(encode(&ClientFrame::Unsub { id }));
        }
    }

    pub(crate) fn end_relay(&self, relay: &RelayShared) {
        relay.close_quietly(self);
        self.forget_relay(relay.wire_id);
    }

    fn break_relay(&self, relay: &RelayShared) {
        relay.end(self, minicode_protocol::EndReason::Failed, None, None);
        self.forget_relay(relay.wire_id);
    }

    fn forget_relay(&self, id: u64) {
        let mut shared = self.lock();
        if shared.relays.remove(&id).is_some()
            && let Some(link) = &shared.link
        {
            let _ = link.send(encode(&ClientFrame::Unsub { id }));
        }
    }

    fn handed(&self, relay: &RelayShared, handed: Handed) {
        match handed {
            Handed::Queued => {}
            Handed::Broken => self.break_relay(relay),
            Handed::Overflowed => self.forget_relay(relay.wire_id),
        }
    }

    pub(crate) fn hold(&self, holder: u64, held: bool) {
        let mut holders = self.holders.lock().unwrap_or_else(PoisonError::into_inner);
        let changed = if held {
            holders.insert(holder)
        } else {
            holders.remove(&holder)
        };
        if changed {
            let paused = !holders.is_empty();
            self.paused
                .send_if_modified(|current| std::mem::replace(current, paused) != paused);
        }
    }

    fn connected(&self, welcome: Welcome) -> Outbound {
        let (link, outbound) = link();
        let mut shared = self.lock();
        let subs: Vec<Arc<SubShared>> = shared.subs.drain().map(|(_, sub)| sub).collect();
        for sub in subs {
            let id = self.next_id();
            sub.set_wire_id(id);
            let _ = link.send(sub_frame(id, &sub));
            shared.subs.insert(id, sub);
        }
        shared.link = Some(link);
        drop(shared);
        self.state.send_replace(ConnectionState::Connected {
            welcome: Box::new(welcome),
        });
        outbound
    }

    fn disconnected(&self) {
        let relays: Vec<Arc<RelayShared>> = {
            let mut shared = self.lock();
            shared.link = None;
            shared.multi = MultiReassembler::new();
            for (_, call) in shared.calls.drain() {
                let uncertain = call.command();
                call.fail(CallError::Disconnected { uncertain });
            }
            shared.subs.retain(|_, sub| !sub.fail_if_waiting());
            shared.relays.drain().map(|(_, relay)| relay).collect()
        };
        for relay in relays {
            relay.close_quietly(self);
        }
    }

    fn shut_down(&self, state: Option<ConnectionState>) {
        self.disconnected();
        let subs: Vec<Arc<SubShared>> = self.lock().subs.drain().map(|(_, sub)| sub).collect();
        for sub in subs {
            sub.close();
        }
        if let Some(state) = state {
            self.state.send_replace(state);
        }
    }

    pub(crate) fn send_input(
        &self,
        sub: &SubShared,
        bytes: &[u8],
        kind: InputKind,
    ) -> Result<(), CallError> {
        self.input_frame(|| (sub.is_closed(), sub.wire_id()), bytes, kind)
    }

    pub(crate) fn send_relay_input(
        &self,
        relay: &RelayShared,
        bytes: &[u8],
        kind: InputKind,
    ) -> Result<(), CallError> {
        self.input_frame(|| (relay.is_closed(), relay.wire_id), bytes, kind)
    }

    fn input_frame(
        &self,
        target: impl FnOnce() -> (bool, u64),
        bytes: &[u8],
        kind: InputKind,
    ) -> Result<(), CallError> {
        if bytes.len() > MAX_TERMINAL_INPUT_BYTES {
            return Err(CallError::Server(BackendError::limit(
                LimitExceeded {
                    name: "terminal_write_bytes",
                    limit: MAX_TERMINAL_INPUT_BYTES as u64,
                    actual: bytes.len() as u64,
                },
                "terminal input is too large for one frame:",
            )));
        }
        let shared = self.lock();
        let (closed, id) = target();
        if closed {
            return Err(CallError::Protocol(
                "input on a subscription that has ended".to_owned(),
            ));
        }
        let Some(link) = &shared.link else {
            return Err(CallError::Disconnected { uncertain: false });
        };
        let frame = BinaryFrame::input(id, kind, bytes);
        link.send_input(binary::encode(&frame), bytes.len())
    }
}

#[derive(Clone)]
struct Link {
    frames: mpsc::UnboundedSender<Outgoing>,
    queued_input: Arc<AtomicUsize>,
}

enum Outgoing {
    Text {
        text: String,
        ack: Option<oneshot::Sender<bool>>,
    },
    Binary {
        frame: Vec<u8>,
        input: usize,
    },
}

struct Outbound {
    frames: mpsc::UnboundedReceiver<Outgoing>,
    queued_input: Arc<AtomicUsize>,
}

fn link() -> (Link, Outbound) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let queued_input = Arc::new(AtomicUsize::new(0));
    (
        Link {
            frames: sender,
            queued_input: queued_input.clone(),
        },
        Outbound {
            frames: receiver,
            queued_input,
        },
    )
}

impl Link {
    fn send(&self, text: String) -> Result<(), mpsc::error::SendError<Outgoing>> {
        self.frames.send(Outgoing::Text { text, ack: None })
    }

    fn send_acked(
        &self,
        text: String,
        ack: oneshot::Sender<bool>,
    ) -> Result<(), mpsc::error::SendError<Outgoing>> {
        self.frames.send(Outgoing::Text {
            text,
            ack: Some(ack),
        })
    }

    fn send_input(&self, frame: Vec<u8>, input: usize) -> Result<(), CallError> {
        self.queued_input
            .try_update(Ordering::AcqRel, Ordering::Acquire, |queued| {
                queued
                    .checked_add(input)
                    .filter(|total| *total <= CLIENT_INPUT_BUDGET)
            })
            .map_err(|queued| {
                CallError::Server(BackendError::limit(
                    LimitExceeded {
                        name: "terminal_client_input_bytes",
                        limit: CLIENT_INPUT_BUDGET as u64,
                        actual: queued.saturating_add(input) as u64,
                    },
                    "terminal input is waiting to be written:",
                ))
            })?;
        if self.frames.send(Outgoing::Binary { frame, input }).is_err() {
            self.queued_input.fetch_sub(input, Ordering::AcqRel);
            return Err(CallError::Disconnected { uncertain: false });
        }
        Ok(())
    }
}

impl Outbound {
    async fn recv(&mut self) -> Option<Outgoing> {
        self.frames.recv().await
    }

    fn written(&self, input: usize) {
        self.queued_input.fetch_sub(input, Ordering::AcqRel);
    }
}

fn encode(frame: &ClientFrame) -> String {
    serde_json::to_string(frame).expect("a client frame always serializes")
}

fn encode_server(frame: &ServerFrame) -> String {
    serde_json::to_string(frame).expect("a decoded server frame always serializes")
}

fn sub_frame(id: u64, sub: &SubShared) -> String {
    encode(&ClientFrame::Sub {
        id,
        topic: sub.topic.clone(),
        params: sub.params.clone(),
        cursor: sub.cursor(),
        env: sub.env.clone(),
        have: None,
    })
}

#[cfg(test)]
mod tests;

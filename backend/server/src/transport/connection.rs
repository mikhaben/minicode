use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures::StreamExt;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use super::dispatch::{self, LaneJob};
use super::io::Progress;
use super::outbound::{FrameLane, Outbound, Priority, Traffic, part_bytes_for};
use super::subscription::{self, SubEntry};
use super::{Opening, Shared, elapsed_ms};
use minicode_kernel::ClientId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::auth::DeviceIdentity;
use minicode_protocol::binary::{self, BinaryError, BinaryFrame, InputKind};
use minicode_protocol::frames::{BuildStamp, Dial, hello_protocol};
use minicode_protocol::{
    ByeReason, ClientFrame, ClientKind, DEFLATE_TEXT, GATEWAY_STREAM, Hello, Outcome,
    PROTOCOL_GENERATION, ServerFrame, Welcome,
};
use minicode_runtime::relay::encode;
use minicode_runtime::{ClientInfo, GrantScope, Via};

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) const BYE_TIMEOUT: Duration = HELLO_TIMEOUT;

pub(crate) const PING_AFTER: Duration = Duration::from_secs(10);

pub(crate) const UNRESPONSIVE_AFTER: Duration = Duration::from_secs(30);

const HELLO_BYTES: usize = 64 * 1024;

pub(crate) const REQUESTS_IN_FLIGHT: usize = 512;

pub(crate) const SUBSCRIPTIONS: usize = 1024;

fn close_code(reason: ByeReason) -> u16 {
    match reason {
        ByeReason::ProtocolMismatch => 4426,
        ByeReason::DuplicateClient => 4409,
        ByeReason::Replaced => 4410,
        ByeReason::Unresponsive | ByeReason::HelloTimeout => 4408,
        ByeReason::Shutdown => 1001,
        ByeReason::Revoked => 4401,
        ByeReason::GrantRefused => 4403,
        ByeReason::HelloRequired
        | ByeReason::DuplicateHello
        | ByeReason::InvalidFrame
        | ByeReason::LimitExceeded
        | ByeReason::Unknown => 4400,
    }
}

pub(crate) struct Conn {
    pub shared: Arc<Shared>,
    pub client: ClientInfo,
    pub connection: u64,
    pub connection_id: String,
    pub grant: Option<GrantScope>,
    pub out: Outbound,
    pub pending: Mutex<HashMap<u64, dispatch::Pending>>,
    pub subs: Mutex<HashMap<u64, SubEntry>>,
    pub lane: mpsc::UnboundedSender<LaneJob>,
    pub closed: CancellationToken,
}

impl Conn {
    pub(crate) fn pending(&self) -> MutexGuard<'_, HashMap<u64, dispatch::Pending>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn subs(&self) -> MutexGuard<'_, HashMap<u64, SubEntry>> {
        self.subs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn outcome(&self, id: u64, outcome: Result<Value, BackendError>) -> Outcome {
        match outcome {
            Ok(value) => Outcome::Ok(value),
            Err(error) => {
                tracing::debug!(
                    event = "request.failed",
                    outcome = "error",
                    connection_id = self.connection_id.as_str(),
                    request_id = id,
                    code = error.code.as_str(),
                    reason = error.reason.as_deref(),
                );
                Outcome::Err(error)
            }
        }
    }

    pub(crate) fn respond(&self, id: u64, outcome: Result<Value, BackendError>) {
        self.respond_at(id, FrameLane::Priority(Priority::P2), outcome);
    }

    pub(crate) fn respond_at(
        &self,
        id: u64,
        lane: FrameLane,
        outcome: Result<Value, BackendError>,
    ) {
        self.out
            .frame_at(&ServerFrame::res(id, self.outcome(id, outcome)), lane);
    }

    fn cancel(&self, id: u64) {
        let Some(pending) = self.pending().remove(&id) else {
            return;
        };
        pending.cancel.cancel();
        let cancelled = BackendError::new(ErrorCode::Cancelled, "the client cancelled the request");
        self.respond_at(
            id,
            pending.lane,
            Err(match pending.admission {
                dispatch::Admission::Started => cancelled.uncertain(),
                dispatch::Admission::Plain | dispatch::Admission::Waiting => cancelled,
            }),
        );
    }

    fn receive_text(self: &Arc<Self>, text: &str) -> Option<(ByeReason, String)> {
        let frame = match serde_json::from_str::<ClientFrame>(text) {
            Ok(frame) => frame,
            Err(error) => {
                match addressed(text) {
                    Some((Addressed::Req, id)) => self.respond(
                        id,
                        Err(BackendError::new(
                            ErrorCode::BadRequest,
                            format!("the req frame doesn't decode: {error}"),
                        )
                        .with_reason("invalid_frame")),
                    ),
                    Some((Addressed::Sub, id)) => {
                        tracing::debug!(sub_id = id, "a sub frame doesn't decode");
                        subscription::fail(self, id);
                    }
                    None => {
                        return Some((
                            ByeReason::InvalidFrame,
                            format!("a frame doesn't decode: {error}"),
                        ));
                    }
                }
                return None;
            }
        };
        match frame {
            ClientFrame::Hello(_) => {
                return Some((
                    ByeReason::DuplicateHello,
                    "this connection already said hello".to_owned(),
                ));
            }
            ClientFrame::Req {
                id,
                method,
                params,
                command_id,
                env,
                have,
            } => dispatch::request(self, id, method, params, command_id, env, have),
            ClientFrame::Cancel { id } => self.cancel(id),
            ClientFrame::Sub {
                id,
                topic,
                params,
                cursor,
                env,
                have,
            } => subscription::open(self, id, topic, params, cursor, env, have),
            ClientFrame::Unsub { id } => subscription::unsubscribe(self, id),
        }
        None
    }

    fn receive_binary(self: &Arc<Self>, frame: &[u8]) -> Option<(ByeReason, String)> {
        match binary::decode(frame) {
            Ok(BinaryFrame::TerminalInput { sub, seq, bytes }) => {
                subscription::input(self, sub, bytes, InputKind::Unit(seq));
                None
            }
            Ok(BinaryFrame::TerminalReply { sub, bytes }) => {
                subscription::input(self, sub, bytes, InputKind::Reply);
                None
            }
            Err(BinaryError::TooLarge {
                kind: binary::KIND_TERMINAL_INPUT | binary::KIND_TERMINAL_REPLY,
                sub,
                limit,
            }) => {
                subscription::input_too_large(self, sub, &limit);
                None
            }
            Ok(BinaryFrame::TerminalOutput { .. } | BinaryFrame::TerminalReplay { .. })
            | Err(BinaryError::TooLarge { .. }) => Some((
                ByeReason::InvalidFrame,
                "a client sent a binary frame only the server sends".to_owned(),
            )),
            Err(error) => Some((ByeReason::InvalidFrame, error.to_string())),
        }
    }
}

enum Addressed {
    Req,
    Sub,
}

fn addressed(text: &str) -> Option<(Addressed, u64)> {
    let value = serde_json::from_str::<Value>(text).ok()?;
    let kind = match value.get("t")?.as_str()? {
        "req" => Addressed::Req,
        "sub" => Addressed::Sub,
        _ => return None,
    };
    Some((kind, value.get("id")?.as_u64()?))
}

enum Handshake {
    Hello(Box<Hello>),
    Refuse(ByeReason, String),
    OtherGeneration(u32, Option<String>, Option<BuildStamp>),
    Gone(Gone),
}

const RELEASE_CHARS: usize = 64;

fn valid_release_text(text: &str) -> bool {
    (1..=RELEASE_CHARS).contains(&text.chars().count()) && !text.chars().any(char::is_control)
}

enum Gone {
    Close(Option<u16>),
    Eof,
    Error(String),
}

#[derive(Default)]
struct Ending {
    phase: &'static str,
    end: &'static str,
    initiator: &'static str,
    reason: Option<ByeReason>,
    close_code: Option<u16>,
    bye_delivered: Option<bool>,
    silent_ms: Option<u64>,
    error_kind: Option<String>,
    traffic: Traffic,
}

impl Ending {
    fn server(phase: &'static str, end: &'static str) -> Ending {
        Ending {
            phase,
            end,
            initiator: "server",
            ..Ending::default()
        }
    }

    fn bye(phase: &'static str, reason: ByeReason, delivered: bool) -> Ending {
        Ending {
            reason: Some(reason),
            close_code: Some(close_code(reason)),
            bye_delivered: Some(delivered),
            ..Ending::server(phase, "bye")
        }
    }

    fn gone(phase: &'static str, gone: Gone) -> Ending {
        let client = |end| Ending {
            initiator: "client",
            ..Ending::server(phase, end)
        };
        match gone {
            Gone::Close(code) => Ending {
                close_code: code,
                ..client("peer_close")
            },
            Gone::Eof => client("eof"),
            Gone::Error(kind) => Ending {
                error_kind: Some(kind),
                ..client("read_error")
            },
        }
    }
}

struct Trace {
    opening: Opening,
    client: Option<(ClientId, ClientKind)>,
    incarnation: Option<u64>,
    dial: Option<Dial>,
}

impl Trace {
    fn opened(&self) {
        let (client_id, client_kind) = self.client_fields();
        tracing::info!(
            event = "connection.opened",
            outcome = "ok",
            connection_id = self.opening.id.as_str(),
            client_id,
            client_kind,
            via = self.opening.entry,
            device_id = self.opening.binding.device.as_deref(),
            incarnation = self.incarnation,
            duration_ms = elapsed_ms(self.opening.started),
            dial_attempt = self.dial.as_ref().map(|dial| dial.attempt),
            dial_waited_ms = self.dial.as_ref().map(|dial| dial.waited_ms),
        );
    }

    fn ended(&self, ending: &Ending) {
        let (client_id, client_kind) = self.client_fields();
        tracing::info!(
            event = "connection.ended",
            outcome = "ended",
            connection_id = self.opening.id.as_str(),
            client_id,
            client_kind,
            via = self.opening.entry,
            device_id = self.opening.binding.device.as_deref(),
            incarnation = self.incarnation,
            duration_ms = elapsed_ms(self.opening.started),
            phase = ending.phase,
            end = ending.end,
            initiator = ending.initiator,
            reason = ending.reason.map(ByeReason::as_str),
            close_code = ending.close_code,
            bye_delivered = ending.bye_delivered,
            silent_ms = ending.silent_ms,
            frames_in = ending.traffic.frames_in,
            bytes_in = ending.traffic.bytes_in,
            frames_out = ending.traffic.frames_out,
            bytes_out = ending.traffic.bytes_out,
            error_kind = ending.error_kind.as_deref(),
        );
    }

    fn client_fields(&self) -> (Option<&str>, Option<&'static str>) {
        match &self.client {
            Some((id, kind)) => (Some(id.0.as_str()), Some(kind.as_str())),
            None => (None, None),
        }
    }
}

pub(crate) async fn serve(
    socket: WebSocket,
    shared: Arc<Shared>,
    via: Via,
    shutdown: CancellationToken,
    opening: Opening,
    progress: Progress,
) {
    let mut trace = Trace {
        opening,
        client: None,
        incarnation: None,
        dial: None,
    };
    let ending = serve_traced(socket, shared, via, shutdown, progress, &mut trace).await;
    trace.ended(&ending);
}

async fn serve_traced(
    mut socket: WebSocket,
    shared: Arc<Shared>,
    via: Via,
    shutdown: CancellationToken,
    progress: Progress,
    trace: &mut Trace,
) -> Ending {
    const HANDSHAKE: &str = "handshake";
    let handshake = tokio::select! {
        biased;
        () = shutdown.cancelled() => {
            Handshake::Refuse(ByeReason::Shutdown, trace.opening.closing())
        }
        handshake = tokio::time::timeout(HELLO_TIMEOUT, handshake(&mut socket)) => {
            handshake.unwrap_or_else(|_| Handshake::Refuse(
                ByeReason::HelloTimeout,
                format!("no hello within hello_timeout={} s", HELLO_TIMEOUT.as_secs()),
            ))
        }
    };
    let hello = match handshake {
        Handshake::Hello(hello) => *hello,
        Handshake::Gone(gone) => return Ending::gone(HANDSHAKE, gone),
        Handshake::Refuse(reason, message) => {
            return refuse(socket, &shared, reason, message).await;
        }
        Handshake::OtherGeneration(protocol, version, stamp) => {
            let message =
                format!("this daemon speaks protocol {PROTOCOL_GENERATION}, the client {protocol}");
            let ending = refuse(socket, &shared, ByeReason::ProtocolMismatch, message).await;
            if let (Some(device), Some(devices)) = (&trace.opening.binding.device, &shared.devices)
            {
                devices
                    .report_client(device, protocol, version, stamp)
                    .await;
            }
            return ending;
        }
    };
    trace.client = Some((ClientId(hello.client.id.clone()), hello.client.kind));
    trace.dial = hello.dial;
    let device = trace.opening.binding.device.clone();
    if hello.client.kind == ClientKind::Agent && hello.grant.is_none() {
        let message = "an agent connection needs its turn's grant".to_owned();
        return refuse(socket, &shared, ByeReason::GrantRefused, message).await;
    }
    if hello.grant.is_some() && via != Via::Socket {
        let message = "agent grants are accepted only over the daemon's socket".to_owned();
        return refuse(socket, &shared, ByeReason::GrantRefused, message).await;
    }
    let grant = match (hello.grant.as_deref(), &shared.grants) {
        (None, _) => None,
        (Some(_), None) => {
            let message = "this daemon accepts no agent grants".to_owned();
            return refuse(socket, &shared, ByeReason::GrantRefused, message).await;
        }
        (Some(grant), Some(grants)) => match grants.verify(grant) {
            Ok(scope) => Some(scope),
            Err(error) => {
                return refuse(socket, &shared, ByeReason::GrantRefused, error.message).await;
            }
        },
    };
    let (kind, app) = if let Some(device) = &device {
        match &shared.devices {
            Some(devices) => match devices.binding(device).await {
                Ok(Some((kind, app))) => (kind, Some(app)),
                Ok(None) => {
                    return refuse(
                        socket,
                        &shared,
                        ByeReason::Revoked,
                        "the device was revoked".to_owned(),
                    )
                    .await;
                }
                Err(_) => return Ending::server(HANDSHAKE, "storage_error"),
            },
            None => return Ending::server(HANDSHAKE, "storage_error"),
        }
    } else {
        (hello.client.kind, hello.client.app)
    };
    if kind != hello.client.kind {
        tracing::debug!(
            asserted = hello.client.kind.as_str(),
            registered = kind.as_str(),
            "using the device's registered kind"
        );
    }
    trace.client = Some((ClientId(hello.client.id.clone()), kind));
    let offered = hello.client.device;
    let (version, stamp) = (hello.client.version, hello.client.stamp);
    let client = ClientInfo {
        id: ClientId(hello.client.id),
        kind,
        name: hello.client.name,
        app,
        features: hello.features,
        connected_at: shared.clock.now_ms(),
        focused_at: None,
        window: None,
        via,
        device: device.clone(),
    };
    if trace.opening.withdrawn(&shared) {
        return refuse(
            socket,
            &shared,
            ByeReason::Shutdown,
            trace.opening.closing(),
        )
        .await;
    }
    let stopped = CancellationToken::new();
    let connection = match shared.attach(&client, stopped.clone()) {
        Ok(added) => added.incarnation,
        Err(error) => {
            return refuse(
                socket,
                &shared,
                ByeReason::DuplicateClient,
                error.to_string(),
            )
            .await;
        }
    };
    trace.incarnation = Some(connection);
    if let Some(device) = &device {
        let exists = match &shared.devices {
            Some(devices) => devices.exists(device).await,
            None => Err(super::storage_unavailable()),
        };
        if !matches!(exists, Ok(true)) {
            shared.unregister(connection);
            shared.clients.remove(&client.id, connection);
            if exists.is_err() {
                return Ending::server(HANDSHAKE, "storage_error");
            }
            return refuse(
                socket,
                &shared,
                ByeReason::Revoked,
                "the device was revoked".to_owned(),
            )
            .await;
        }
    }
    let mut identity = None;
    if let (Some(device), Some(devices)) = (&device, &shared.devices) {
        if let Ok(kept) = devices.reconcile(device, offered).await {
            identity = kept;
        }
        devices
            .report_client(device, PROTOCOL_GENERATION, version, stamp)
            .await;
        devices.connected(device).await;
    }
    let id = client.id.clone();
    let attached = Attached {
        client,
        connection,
        grant,
        identity,
    };
    let ending = run(
        socket,
        Arc::clone(&shared),
        attached,
        shutdown,
        stopped,
        progress,
        trace,
    )
    .await;
    if let (Some(device), Some(devices)) = (&device, &shared.devices) {
        devices.disconnected(device).await;
    }
    let replaced = !shared.clients.attached_as(&id, connection);
    if replaced {
        pause_teardown("transport.replaced.before_teardown").await;
    }
    shared.unregister(connection);
    if !replaced {
        shared.clients.remove(&id, connection);
    }
    if replaced {
        pause_teardown("transport.replaced.after_teardown").await;
    }
    ending
}

async fn pause_teardown(point: &'static str) {
    if minicode_kernel::testing::pause_armed(point) {
        let _ = tokio::task::spawn_blocking(move || minicode_kernel::testing::pause(point)).await;
    }
}

async fn handshake(socket: &mut WebSocket) -> Handshake {
    loop {
        match socket.recv().await {
            Some(Ok(Message::Text(text))) => {
                if text.len() > HELLO_BYTES {
                    return Handshake::Refuse(
                        ByeReason::HelloRequired,
                        format!(
                            "hello is too large: hello_bytes={HELLO_BYTES}, asked for {}",
                            text.len()
                        ),
                    );
                }
                return read_hello(text.as_str());
            }
            Some(Ok(Message::Binary(_))) => {
                return Handshake::Refuse(
                    ByeReason::HelloRequired,
                    "the first frame must be hello".to_owned(),
                );
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            Some(Ok(Message::Close(frame))) => {
                return Handshake::Gone(Gone::Close(frame.map(|frame| frame.code)));
            }
            Some(Err(error)) => {
                return Handshake::Gone(match read_failure(error) {
                    ReadFailure::Reset => Gone::Eof,
                    ReadFailure::TooLarge(_) => Gone::Error("message_too_large".to_owned()),
                    ReadFailure::Other(kind) => Gone::Error(kind),
                });
            }
            None => return Handshake::Gone(Gone::Eof),
        }
    }
}

fn read_hello(text: &str) -> Handshake {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Handshake::Refuse(ByeReason::InvalidFrame, "a frame is not JSON".to_owned());
    };
    if value.get("t").and_then(Value::as_str) != Some("hello") {
        return Handshake::Refuse(
            ByeReason::HelloRequired,
            "the first frame must be hello".to_owned(),
        );
    }
    match hello_protocol(text) {
        Some(PROTOCOL_GENERATION) => {}
        Some(other) => {
            let version = value
                .pointer("/client/version")
                .and_then(Value::as_str)
                .filter(|version| valid_release_text(version))
                .map(str::to_owned);
            let stamp = value
                .pointer("/client/stamp")
                .and_then(|stamp| serde_json::from_value::<BuildStamp>(stamp.clone()).ok())
                .filter(|stamp| valid_release_text(&stamp.commit));
            return Handshake::OtherGeneration(other, version, stamp);
        }
        None => {
            return Handshake::Refuse(
                ByeReason::InvalidFrame,
                "hello has no integer protocol".to_owned(),
            );
        }
    }
    match serde_json::from_value::<ClientFrame>(value) {
        Ok(ClientFrame::Hello(hello)) => {
            if hello.client.app.is_none() && hello.client.kind.states_app() {
                return Handshake::Refuse(
                    ByeReason::HelloRequired,
                    format!("app is required for {} clients", hello.client.kind.as_str()),
                );
            }
            if let Some(device) = &hello.client.device {
                let checked = crate::auth::check_name(&device.name).and_then(|_| {
                    device
                        .icon
                        .as_deref()
                        .map_or(Ok(()), minicode_runtime::backend::meta::check_icon)
                });
                if let Err(error) = checked {
                    return Handshake::Refuse(
                        ByeReason::HelloRequired,
                        format!("client.device: {}", error.message),
                    );
                }
            }
            for (field, text, max) in [
                ("client.id", hello.client.id.as_str(), 128),
                ("client.name", hello.client.name.as_str(), 64),
            ] {
                let actual = text.chars().count();
                if !(1..=max).contains(&actual) || text.chars().any(char::is_control) {
                    return Handshake::Refuse(
                        ByeReason::HelloRequired,
                        format!(
                            "{field} must contain 1–{max} characters and no control characters: {field}_chars={max}, asked for {actual}"
                        ),
                    );
                }
            }
            for (field, text) in [
                ("client.version", hello.client.version.as_deref()),
                (
                    "client.stamp.commit",
                    hello
                        .client
                        .stamp
                        .as_ref()
                        .map(|stamp| stamp.commit.as_str()),
                ),
            ] {
                if let Some(text) = text
                    && !valid_release_text(text)
                {
                    let actual = text.chars().count();
                    return Handshake::Refuse(
                        ByeReason::HelloRequired,
                        format!(
                            "{field} must contain 1–{RELEASE_CHARS} characters and no control characters: {field}_chars={RELEASE_CHARS}, asked for {actual}"
                        ),
                    );
                }
            }
            Handshake::Hello(Box::new(hello))
        }
        Ok(_) => Handshake::Refuse(
            ByeReason::HelloRequired,
            "the first frame must be hello".to_owned(),
        ),
        Err(error) => Handshake::Refuse(
            ByeReason::InvalidFrame,
            format!("hello doesn't decode: {error}"),
        ),
    }
}

async fn refuse(
    mut socket: WebSocket,
    shared: &Shared,
    reason: ByeReason,
    message: String,
) -> Ending {
    shared.failures.upgrade();
    let bye = encode(&bye(reason, message));
    let delivered = tokio::time::timeout(BYE_TIMEOUT, async {
        if socket.send(Message::Text(bye.into())).await.is_ok() {
            let close = Message::Close(Some(CloseFrame {
                code: close_code(reason),
                reason: "".into(),
            }));
            return socket.send(close).await.is_ok();
        }
        false
    })
    .await
    .unwrap_or(false);
    Ending::bye("handshake", reason, delivered)
}

fn bye(reason: ByeReason, message: String) -> ServerFrame {
    ServerFrame::Bye {
        reason,
        message,
        supported: vec![PROTOCOL_GENERATION],
    }
}

struct Attached {
    client: ClientInfo,
    connection: u64,
    grant: Option<GrantScope>,
    identity: Option<DeviceIdentity>,
}

async fn run(
    socket: WebSocket,
    shared: Arc<Shared>,
    attached: Attached,
    shutdown: CancellationToken,
    stopped: CancellationToken,
    progress: Progress,
    trace: &Trace,
) -> Ending {
    const ATTACHED: &str = "attached";
    let Attached {
        client,
        connection,
        grant,
        identity,
    } = attached;
    let (sink, mut stream) = socket.split();
    let closed = CancellationToken::new();
    let multiplexed = client.has_feature(GATEWAY_STREAM);
    let (out, mut writer) = Outbound::start_with_part_bytes(
        sink,
        closed.clone(),
        multiplexed,
        part_bytes_for(client.kind),
        client.has_feature(DEFLATE_TEXT),
    );
    out.frame(&ServerFrame::Welcome(Welcome {
        lan: shared.lan_route(&client).map(Box::new),
        device: identity,
        connection_id: Some(trace.opening.id.clone()),
        ..shared.welcome.clone()
    }));
    trace.opened();
    let (lane, jobs) = mpsc::unbounded_channel();
    let conn = Arc::new(Conn {
        shared,
        client,
        connection,
        connection_id: trace.opening.id.clone(),
        grant,
        out,
        pending: Mutex::new(HashMap::new()),
        subs: Mutex::new(HashMap::new()),
        lane,
        closed: closed.clone(),
    });
    tokio::spawn(dispatch::lane(Arc::clone(&conn), jobs));

    let started = Instant::now();
    let mut liveness = Liveness::new(started);
    let mut tick = tokio::time::interval_at(started + PING_AFTER, PING_AFTER);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut traffic = Traffic::default();
    let mut silent_ms = None;
    let ending: Result<(ByeReason, String), Ending> = loop {
        let message = tokio::select! {
            biased;
            () = shutdown.cancelled() => {
                break Ok((ByeReason::Shutdown, trace.opening.closing()));
            }
            () = stopped.cancelled() => {
                break Ok(if conn.shared.clients.attached_as(&conn.client.id, connection) {
                    (ByeReason::Revoked, "the device was revoked".to_owned())
                } else {
                    (ByeReason::Replaced, "another connection of this principal took over the client id".to_owned())
                });
            }
            () = closed.cancelled() => break Err(Ending::server(ATTACHED, "write_closed")),
            _ = tick.tick() => {
                let now = Instant::now();
                match liveness.check(now, conn.out.waiting(), progress.last_write()) {
                    Check::Fine => {}
                    Check::Ping => {
                        tracing::debug!(
                            event = "connection.probe",
                            outcome = "ping",
                            connection_id = conn.connection_id.as_str(),
                            silent_ms = millis(liveness.silence(now)),
                        );
                        conn.out.ping();
                    }
                    Check::Silent(silent) => {
                        silent_ms = Some(millis(silent));
                        break Ok((
                            ByeReason::Unresponsive,
                            format!(
                                "the client sent nothing for {} ms, not even a pong: \
                                 unresponsive_ms={}",
                                silent.as_millis(),
                                UNRESPONSIVE_AFTER.as_millis()
                            ),
                        ));
                    }
                }
                continue;
            }
            message = stream.next() => message,
        };
        liveness.heard(Instant::now());
        if let Some(Ok(received)) = &message {
            traffic.received(received);
            if let (Some(device), Some(devices)) = (&conn.client.device, &conn.shared.devices) {
                devices.touch_in_background(device);
            }
        }
        match message {
            Some(Ok(Message::Text(text))) => {
                if let Some(bye) = conn.receive_text(text.as_str()) {
                    break Ok(bye);
                }
            }
            Some(Ok(Message::Binary(frame))) => {
                if let Some(bye) = conn.receive_binary(&frame) {
                    break Ok(bye);
                }
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            Some(Ok(Message::Close(frame))) => {
                break Err(Ending::gone(
                    ATTACHED,
                    Gone::Close(frame.map(|frame| frame.code)),
                ));
            }
            None => break Err(Ending::gone(ATTACHED, Gone::Eof)),
            Some(Err(error)) => match read_failure(error) {
                ReadFailure::TooLarge(limit) => break Ok((ByeReason::LimitExceeded, limit)),
                ReadFailure::Reset => break Err(Ending::gone(ATTACHED, Gone::Eof)),
                ReadFailure::Other(kind) => {
                    break Err(Ending::gone(ATTACHED, Gone::Error(kind)));
                }
            },
        }
    };
    let mut written = false;
    let mut ending = match ending {
        Ok((reason, message)) => {
            subscription::skip_all(&conn);
            conn.out.close(&bye(reason, message), close_code(reason));
            written = tokio::time::timeout(BYE_TIMEOUT, &mut writer).await.is_ok();
            Ending {
                silent_ms,
                ..Ending::bye(ATTACHED, reason, written)
            }
        }
        Err(ending) => ending,
    };
    closed.cancel();
    if !written {
        let _ = writer.await;
    }
    ending.traffic = conn.out.traffic(traffic);
    ending
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[derive(Debug, PartialEq, Eq)]
enum Check {
    Fine,
    Ping,
    Silent(Duration),
}

struct Liveness {
    heard: Instant,
    ticked: Instant,
    pinged: bool,
}

impl Liveness {
    fn new(now: Instant) -> Liveness {
        Liveness {
            heard: now,
            ticked: now,
            pinged: false,
        }
    }

    fn silence(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.heard)
    }

    fn heard(&mut self, now: Instant) {
        self.heard = now;
        self.pinged = false;
    }

    fn check(&mut self, now: Instant, waiting: bool, last_write: Instant) -> Check {
        let gap = now.saturating_duration_since(self.ticked);
        self.ticked = now;
        if gap > minicode_client::LIVENESS_PAUSE_GAP {
            self.heard(now);
            return Check::Fine;
        }
        let silent = now.saturating_duration_since(self.heard);
        if silent >= UNRESPONSIVE_AFTER
            && (!waiting || now.saturating_duration_since(last_write) >= UNRESPONSIVE_AFTER)
        {
            return Check::Silent(silent);
        }
        if silent >= PING_AFTER && !self.pinged {
            self.pinged = true;
            return Check::Ping;
        }
        Check::Fine
    }
}

enum ReadFailure {
    TooLarge(String),
    Reset,
    Other(String),
}

fn read_failure(error: axum::Error) -> ReadFailure {
    use tokio_tungstenite::tungstenite::Error;
    use tokio_tungstenite::tungstenite::error::{CapacityError, ProtocolError};

    match error.into_inner().downcast::<Error>() {
        Ok(error) => match *error {
            Error::Capacity(CapacityError::MessageTooLong { size, max_size }) => {
                ReadFailure::TooLarge(format!(
                    "a message is too large: ws_message_bytes={max_size}, asked for {size}"
                ))
            }
            Error::Protocol(ProtocolError::ResetWithoutClosingHandshake) => ReadFailure::Reset,
            other => ReadFailure::Other(tungstenite_kind(&other)),
        },
        Err(_) => ReadFailure::Other("other".to_owned()),
    }
}

fn tungstenite_kind(error: &tokio_tungstenite::tungstenite::Error) -> String {
    use tokio_tungstenite::tungstenite::Error;
    match error {
        Error::ConnectionClosed => "connection_closed".to_owned(),
        Error::AlreadyClosed => "already_closed".to_owned(),
        Error::Io(error) => format!("io_{:?}", error.kind()),
        Error::Protocol(_) => "protocol".to_owned(),
        Error::Capacity(_) => "capacity".to_owned(),
        Error::Utf8(_) => "utf8".to_owned(),
        Error::WriteBufferFull(_) => "write_buffer_full".to_owned(),
        _ => "other".to_owned(),
    }
}

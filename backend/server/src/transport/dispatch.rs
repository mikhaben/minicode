use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use super::connection::{Conn, REQUESTS_IN_FLIGHT};
use super::outbound::{FrameLane, Priority};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, LimitExceeded};
use minicode_protocol::auth::AuthDevicesRevoke;
use minicode_protocol::backend::{BackendDescribe, BackendPing};
use minicode_protocol::relay::{Kind, PartRelay, RelayError};
use minicode_protocol::sessions::ModelsList;
use minicode_protocol::{Attrs, Outcome, Part, ServerFrame};
use minicode_protocol::{ENVIRONMENT_OFFLINE, Method, device_direct_only};
use minicode_runtime::relay::{encode, encode_parts, relay_failure, rewrite_whole};
use minicode_runtime::{
    Admitted, CallContext, ClientInfo, Gateway, Handler, RelayAnswer, RelayFrame, Reply, Via,
    app_mismatch, value_digest,
};

const READS_ANSWERING_UNCHANGED: [&str; 2] = [BackendDescribe::NAME, ModelsList::NAME];

pub(crate) struct Pending {
    pub cancel: CancellationToken,
    pub admission: Admission,
    pub lane: FrameLane,
}

fn request_lane(method: &str, is_command: bool) -> FrameLane {
    if is_command || method == BackendPing::NAME || method == AuthDevicesRevoke::NAME {
        FrameLane::ControlOrP0
    } else {
        FrameLane::Priority(Priority::P2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admission {
    Plain,
    Waiting,
    Started,
}

fn begin_admission(conn: &Conn, id: u64) -> bool {
    match conn.pending().get_mut(&id) {
        Some(pending) => {
            pending.admission = Admission::Started;
            true
        }
        None => false,
    }
}

pub(crate) struct LaneJob {
    id: u64,
    cancel: CancellationToken,
    admission: BoxFuture<'static, Result<Admitted<Reply>, BackendError>>,
    trace: CommandTrace,
}

struct CommandTrace {
    method: String,
    started: tokio::time::Instant,
    span: tracing::Span,
}

impl CommandTrace {
    fn admitted(&self, admitted: &Result<Admitted<Reply>, BackendError>) {
        let _entered = self.span.enter();
        match admitted {
            Ok(Admitted::Done(_)) => self.logged("done", None),
            Ok(Admitted::Effect(_)) => self.logged("admitted", None),
            Err(error) => self.logged("refused", Some(error)),
        }
    }

    fn logged(&self, outcome: &'static str, error: Option<&BackendError>) {
        tracing::info!(
            event = "command.completed",
            outcome,
            method = self.method.as_str(),
            code = error.map(|error| error.code.as_str()),
            reason = error.and_then(|error| error.reason.as_deref()),
            uncertain = error.map(|error| error.uncertain),
            duration_ms = super::elapsed_ms(self.started),
        );
    }
}

pub(crate) enum Route {
    Local,
    Remote {
        gateway: Arc<dyn Gateway>,
        env: String,
    },
}

#[derive(Clone, Copy)]
pub(crate) enum Name {
    Method,
    Topic,
}

pub(crate) fn route(
    conn: &Conn,
    name: &str,
    kind: Name,
    attrs: Attrs,
    env: Option<&str>,
) -> Result<Route, BackendError> {
    if conn.client.via == Via::Webview && !attrs.webview {
        return Err(BackendError::new(
            ErrorCode::Forbidden,
            format!("{name} is available only over the daemon's socket"),
        )
        .with_reason("socket_only"));
    }
    if let Some(grant) = &conn.grant {
        let allowed = match kind {
            Name::Method => grant.policy.allows_method(name),
            Name::Topic => grant.policy.allows_topic(name),
        };
        if !allowed {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                format!("this connection's grant doesn't allow {name}"),
            )
            .with_reason("grant_scope"));
        }
    }
    let Some(env) = env.filter(|env| *env != conn.shared.environment_id) else {
        return Ok(Route::Local);
    };
    if !attrs.remote {
        return Err(BackendError::new(
            ErrorCode::Forbidden,
            format!("{name} runs only in the local environment"),
        )
        .with_reason("local_only"));
    }
    if conn.client.device.is_some() {
        return Err(device_direct_only());
    }
    match &conn.shared.gateway {
        Some(gateway) => Ok(Route::Remote {
            gateway: Arc::clone(gateway),
            env: env.to_owned(),
        }),
        None => Err(BackendError::new(
            ErrorCode::Unavailable,
            format!("environment {env} is not connected"),
        )
        .with_reason(ENVIRONMENT_OFFLINE)),
    }
}

pub(super) fn stamp_app(client: &ClientInfo, mut params: Value) -> Result<Value, BackendError> {
    let (Some(app), Value::Object(fields)) = (client.app, &mut params) else {
        return Ok(params);
    };
    match fields.get("app") {
        None => {
            fields.insert("app".to_owned(), Value::String(app.as_str().to_owned()));
        }
        Some(Value::String(asked)) if asked == app.as_str() => {}
        Some(asked) => {
            return Err(match asked.as_str().map(str::parse) {
                Some(Ok(asked)) => app_mismatch(app, asked),
                _ => BackendError::new(
                    ErrorCode::BadRequest,
                    format!("app {asked} is not an app id"),
                )
                .with_reason("invalid_params"),
            });
        }
    }
    Ok(params)
}

pub(crate) fn request(
    conn: &Arc<Conn>,
    id: u64,
    method: String,
    params: Value,
    command_id: Option<String>,
    env: Option<String>,
    have: Option<String>,
) {
    if conn.pending().contains_key(&id) {
        let error = BackendError::new(
            ErrorCode::BadRequest,
            format!("request id {id} is already in flight on this connection"),
        )
        .with_reason("duplicate_request_id");
        return conn.respond(id, Err(error));
    }
    let Some(entry) = conn.shared.method(&method).cloned() else {
        let error = BackendError::new(ErrorCode::NotFound, format!("no method {method}"))
            .with_reason("unknown_method");
        return conn.respond(id, Err(error));
    };
    let lane = request_lane(&method, entry.attrs.command);
    let route = match route(conn, &method, Name::Method, entry.attrs, env.as_deref()) {
        Ok(route) => route,
        Err(error) => return conn.respond_at(id, lane, Err(error)),
    };
    let command_id = command_id.filter(|id| !id.is_empty()).map(CommandId);
    if entry.attrs.command
        && let Err(error) = check_command_id(&method, command_id.as_ref())
    {
        return conn.respond_at(id, lane, Err(error));
    }
    let cancel = conn.closed.child_token();
    {
        let mut pending = conn.pending();
        if pending.len() >= REQUESTS_IN_FLIGHT {
            let actual = pending.len() + 1;
            drop(pending);
            return conn.respond_at(
                id,
                lane,
                Err(BackendError::limit(
                    LimitExceeded {
                        name: "requests_in_flight",
                        limit: REQUESTS_IN_FLIGHT as u64,
                        actual: actual as u64,
                    },
                    "too many pending requests",
                )),
            );
        }
        pending.insert(
            id,
            Pending {
                cancel: cancel.clone(),
                admission: if entry.attrs.command {
                    Admission::Waiting
                } else {
                    Admission::Plain
                },
                lane,
            },
        );
    }
    let span = tracing::info_span!(
        "request",
        connection_id = conn.connection_id.as_str(),
        request_id = id,
        command_id = command_id.as_ref().map(|id| id.0.as_str()),
    );
    let trace = CommandTrace {
        method: method.clone(),
        started: tokio::time::Instant::now(),
        span: span.clone(),
    };
    let ctx = CallContext {
        client: conn.client.clone(),
        connection: conn.connection,
        env,
        grant: conn.grant.clone(),
        command_id,
        cancel: cancel.clone(),
    };
    let have = have.filter(|_| {
        matches!(&route, Route::Local) && READS_ANSWERING_UNCHANGED.contains(&method.as_str())
    });
    let revoked_device = if method == AuthDevicesRevoke::NAME && matches!(&route, Route::Local) {
        params
            .get("deviceId")
            .and_then(Value::as_str)
            .map(str::to_owned)
    } else {
        None
    };
    let admission: BoxFuture<'static, Result<Admitted<Reply>, BackendError>> = match route {
        Route::Remote { gateway, env } => match stamp_app(&ctx.client, params) {
            Ok(params) => async move { gateway.request(&env, ctx, &method, params).await }.boxed(),
            Err(error) => futures::future::ready(Err(error)).boxed(),
        },
        Route::Local => match entry.handler {
            Handler::Command(handler) => handler(ctx, params)
                .map(|admitted| admitted.map(local))
                .boxed(),
            Handler::Plain(handler) => handler(ctx, params)
                .map(|r| r.map(|value| Admitted::Done(Reply::Value(value))))
                .boxed(),
        },
    };
    let admission = admission.instrument(span).boxed();
    if entry.attrs.command {
        let _ = conn.lane.send(LaneJob {
            id,
            cancel,
            admission,
            trace,
        });
    } else {
        let conn = Arc::clone(conn);
        tokio::spawn(async move {
            let admitted = admission.await;
            let revoked = admitted.is_ok();
            match (have, admitted) {
                (Some(have), Ok(Admitted::Done(Reply::Value(value)))) => {
                    answer_read(&conn, id, value, &have).await;
                }
                (_, admitted) => settle(&conn, id, &cancel, admitted).await,
            }
            if revoked && let Some(device) = revoked_device {
                conn.shared.cancel_device(&device);
            }
        });
    }
}

async fn answer(conn: &Conn, id: u64, outcome: Result<Value, BackendError>) {
    let Some(lane) = conn.pending().get(&id).map(|pending| pending.lane) else {
        return;
    };
    let text = encode(&ServerFrame::res(id, conn.outcome(id, outcome)));
    let raw_bytes = text.len();
    let Some(messages) = conn.out.prepare_text(text).await else {
        return;
    };
    if conn.pending().remove(&id).is_some() {
        conn.out.frame_prepared(Some(id), lane, raw_bytes, messages);
    }
}

async fn relay_pieces(conn: &Conn, id: u64, pieces: Vec<String>, last: bool) -> bool {
    let Some(priority) = conn
        .pending()
        .get(&id)
        .map(|pending| pending.lane.priority())
    else {
        return false;
    };
    let Some(messages) = conn.out.prepare_pieces(pieces).await else {
        return false;
    };
    let mut pending = conn.pending();
    if !pending.contains_key(&id) {
        return false;
    }
    for message in messages {
        conn.out.piece_prepared(id, message, priority);
    }
    if last {
        pending.remove(&id);
    }
    true
}

async fn answer_read(conn: &Conn, id: u64, value: Value, have: &str) {
    let Some(lane) = conn.pending().get(&id).map(|pending| pending.lane) else {
        return;
    };
    let digest = value_digest(value.clone());
    let unchanged = digest == have;
    let text = encode(&ServerFrame::Res {
        id,
        outcome: Outcome::Ok(if unchanged { Value::Null } else { value }),
        digest: Some(digest),
        unchanged: unchanged.then_some(true),
    });
    let raw_bytes = text.len();
    let Some(messages) = conn.out.prepare_text(text).await else {
        return;
    };
    if conn.pending().remove(&id).is_some() {
        conn.out.frame_prepared(Some(id), lane, raw_bytes, messages);
    }
}

fn local(admitted: Admitted<Value>) -> Admitted<Reply> {
    match admitted {
        Admitted::Done(value) => Admitted::Done(Reply::Value(value)),
        Admitted::Effect(effect) => {
            Admitted::Effect(async move { effect.await.map(Reply::Value) }.boxed())
        }
    }
}

const COMMAND_ID_CHARS: u64 = 128;

fn check_command_id(method: &str, command_id: Option<&CommandId>) -> Result<(), BackendError> {
    let Some(CommandId(command_id)) = command_id else {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!("{method} is a command and needs a commandId"),
        )
        .with_reason("command_id_required"));
    };
    if command_id.trim().is_empty() || command_id.contains('\0') {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!("{method} needs a commandId that isn't blank and has no NUL character"),
        )
        .with_reason("command_id_invalid"));
    }
    let chars = u64::try_from(command_id.chars().count()).unwrap_or(u64::MAX);
    if chars > COMMAND_ID_CHARS {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "command_id_chars",
                limit: COMMAND_ID_CHARS,
                actual: chars,
            },
            &format!("{method}'s commandId is too long;"),
        ));
    }
    Ok(())
}

pub(crate) async fn lane(conn: Arc<Conn>, mut jobs: mpsc::UnboundedReceiver<LaneJob>) {
    loop {
        let job = tokio::select! {
            biased;
            () = conn.closed.cancelled() => return,
            job = jobs.recv() => match job {
                Some(job) => job,
                None => return,
            },
        };
        if job.cancel.is_cancelled() || !begin_admission(&conn, job.id) {
            continue;
        }
        let admitted = job.admission.await;
        job.trace.admitted(&admitted);
        let admitted = match admitted {
            Ok(Admitted::Effect(effect)) => {
                let trace = job.trace;
                let span = trace.span.clone();
                Ok(Admitted::Effect(
                    async move {
                        let ended = effect.await;
                        match &ended {
                            Ok(_) => trace.logged("completed", None),
                            Err(error) => trace.logged("failed", Some(error)),
                        }
                        ended
                    }
                    .instrument(span)
                    .boxed(),
                ))
            }
            other => other,
        };
        settle(&conn, job.id, &job.cancel, admitted).await;
    }
}

async fn settle(
    conn: &Arc<Conn>,
    id: u64,
    cancel: &CancellationToken,
    admitted: Result<Admitted<Reply>, BackendError>,
) {
    match admitted {
        Ok(Admitted::Done(Reply::Value(value))) => answer(conn, id, Ok(value)).await,
        Ok(Admitted::Done(Reply::Relay(answer))) => {
            tokio::spawn(relay(Arc::clone(conn), id, cancel.clone(), answer));
        }
        Ok(Admitted::Effect(effect)) => {
            let conn = Arc::clone(conn);
            let cancel = cancel.clone();
            tokio::spawn(async move {
                match effect.await {
                    Ok(Reply::Value(value)) => answer(&conn, id, Ok(value)).await,
                    Ok(Reply::Relay(answer)) => relay(conn, id, cancel, answer).await,
                    Err(error) => answer(&conn, id, Err(error)).await,
                }
            });
        }
        Err(error) => answer(conn, id, Err(error)).await,
    }
}

async fn relay(
    conn: Arc<Conn>,
    id: u64,
    cancel: CancellationToken,
    mut relayed_answer: Box<dyn RelayAnswer>,
) {
    let mut parts: Option<PartRelay> = None;
    loop {
        let next = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            next = relayed_answer.next() => next,
        };
        let relayed = match next {
            None => Err(BackendError::new(
                ErrorCode::Unavailable,
                "the environment's answer ended before its last part",
            )),
            Some(Err(error)) => Err(error),
            Some(Ok(RelayFrame::Text(text))) => match rewrite_whole(&text, id) {
                Ok((Kind::Res, pieces)) => Ok((pieces, true)),
                Ok(_) => Err(relay_failure(not_an_answer())),
                Err(error) => Err(relay_failure(error)),
            },
            Some(Ok(RelayFrame::Part(part))) => answer_part(&mut parts, &part, id),
            Some(Ok(_)) => Err(relay_failure(not_an_answer())),
        };
        match relayed {
            Ok((pieces, last)) => {
                if !relay_pieces(&conn, id, pieces, last).await || last {
                    return;
                }
            }
            Err(failure) => {
                answer(&conn, id, Err(failure)).await;
                return;
            }
        }
    }
}

pub(super) fn relay_step(
    parts: &mut Option<PartRelay>,
    part: &Part,
    id: u64,
) -> Result<Vec<Part>, RelayError> {
    match parts.as_mut() {
        Some(relay) => relay.push(part),
        None => PartRelay::start(part, id).map(|(relay, out)| {
            *parts = Some(relay);
            out
        }),
    }
}

fn answer_part(
    parts: &mut Option<PartRelay>,
    part: &Part,
    id: u64,
) -> Result<(Vec<String>, bool), BackendError> {
    let out = relay_step(parts, part, id).map_err(relay_failure)?;
    match parts.as_ref() {
        Some(relay) if relay.kind() == Kind::Res => Ok((encode_parts(out), relay.complete())),
        _ => Err(relay_failure(not_an_answer())),
    }
}

fn not_an_answer() -> RelayError {
    RelayError::Protocol("the environment's answer isn't a res frame".to_owned())
}

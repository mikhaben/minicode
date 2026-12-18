use minicode_kernel::LogCause;
use minicode_kernel::lock;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use futures::FutureExt;
use serde_json::Value;
use tokio::sync::{Notify, watch};
use tokio::task::{AbortHandle, JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;

use super::setup::{ConnectedLink, RPC_WITHIN, RemoteService};
use minicode_client::{
    Begun, CallError, RawPiece, RawRequest, RawSubscribe, RelayHandle, RelayStep,
    RelaySubscription, Step,
};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{ClientId, CommandId};
use minicode_protocol::backend::{
    ClientReply, ClientRequestsTopic, ClientRespond, ClientRespondParams, NoParams,
    PendingClientRequest,
};
use minicode_protocol::binary::InputKind;
use minicode_protocol::{ENVIRONMENT_OFFLINE, GATEWAY_STREAM};
use minicode_runtime::relay::{
    HoldEntry, HoldRefusal, HoldRelay, MethodRelay, RelayOrigin, Relays,
};
use minicode_runtime::{
    Admitted, CallContext, ClientRequests, Clients, Gateway, RelayAnswer, RelayBudget, RelayFrame,
    RelayStream, Relayed, Reply, TopicInput,
};

const HOLD_RELEASE_WITHIN: Duration = RPC_WITHIN;

pub struct BridgeGateway {
    links: RemoteService,
    clients: Clients,
    requests: ClientRequests,
    relays: Relays,
    holds: Arc<Holds>,
    stop: CancellationToken,
    task: Mutex<Option<JoinHandle<()>>>,
}

struct Holds {
    map: Mutex<HashMap<(String, String), Hold>>,
    next: AtomicU64,
    settled: watch::Sender<()>,
}

struct Hold {
    serial: u64,
    peer: (ClientId, u64),
    entry: HoldEntry,
    link: ConnectedLink,
    relay: HoldRelay,
    settled: CancellationToken,
    releasing: bool,
}

impl Holds {
    fn lock(&self) -> MutexGuard<'_, HashMap<(String, String), Hold>> {
        lock(&self.map)
    }

    fn forget(&self, key: &(String, String), serial: u64) {
        let mut holds = self.lock();
        if holds.get(key).is_some_and(|held| held.serial == serial) {
            holds.remove(key);
        }
    }

    fn answered(
        &self,
        key: &(String, String),
        hold: Option<(u64, &CancellationToken)>,
        peer: &(ClientId, u64),
        holder: &str,
        outcome: &Result<Value, BackendError>,
    ) {
        if let Some((serial, settled)) = hold {
            if outcome.as_ref().is_err_and(|error| !error.uncertain) {
                self.forget(key, serial);
            }
            settled.cancel();
            self.settled.send_replace(());
            return;
        }
        if outcome.is_ok() {
            let mut holds = self.lock();
            if holds
                .get(key)
                .is_some_and(|held| held.peer == *peer && held.entry.holder == holder)
            {
                holds.remove(key);
            }
        }
    }
}

impl BridgeGateway {
    pub fn new(
        links: RemoteService,
        clients: Clients,
        requests: ClientRequests,
        relays: Relays,
    ) -> BridgeGateway {
        BridgeGateway {
            links,
            clients,
            requests,
            relays,
            holds: Arc::new(Holds {
                map: Mutex::new(HashMap::new()),
                next: AtomicU64::new(1),
                settled: watch::Sender::new(()),
            }),
            stop: CancellationToken::new(),
            task: Mutex::new(None),
        }
    }

    pub fn start(self: &Arc<Self>) {
        let mut task = lock(&self.task);
        if task.is_none() && !self.stop.is_cancelled() {
            *task = Some(tokio::spawn(Arc::clone(self).supervise()));
        }
    }

    pub async fn stop(&self) {
        self.stop.cancel();
        let task = lock(&self.task).take();
        if let Some(task) = task {
            let _ = task.await;
        }
    }

    fn holds(&self) -> MutexGuard<'_, HashMap<(String, String), Hold>> {
        self.holds.lock()
    }

    async fn link_for(&self, env: &str, ctx: &CallContext) -> Result<ConnectedLink, BackendError> {
        if !ctx.client.has_feature(GATEWAY_STREAM) {
            return Err(stream_required(format!(
                "forwarding to another environment needs `{GATEWAY_STREAM}` in hello.features"
            )));
        }
        let link = self.links.link_of(env).await?;
        if !link
            .client
            .welcome()
            .capabilities
            .iter()
            .any(|capability| capability == GATEWAY_STREAM)
        {
            return Err(stream_required(format!(
                "{} runs a build without `{GATEWAY_STREAM}`; run machines.update for it",
                link.name
            )));
        }
        Ok(link)
    }

    async fn hold(
        &self,
        link: ConnectedLink,
        ctx: CallContext,
        method: &str,
        params: Value,
        relay: HoldRelay,
        takes: bool,
    ) -> Result<Admitted<Reply>, BackendError> {
        let peer = (ctx.client.id.clone(), ctx.connection);
        if !self.clients.attached_as(&peer.0, peer.1) {
            return Err((relay.refused)(HoldRefusal::Detached));
        }
        let entry = (relay.entry)(&params).map_err(|error| {
            BackendError::new(ErrorCode::BadRequest, format!("{method} params: {error}"))
        })?;
        let key = (link.environment_id.clone(), entry.resource.clone());
        let settled = CancellationToken::new();
        let hold = {
            let mut holds = self.holds();
            if holds
                .get(&key)
                .is_some_and(|existing| existing.link.incarnation != link.incarnation)
            {
                holds.remove(&key);
            }
            if let Some(existing) = holds.get(&key)
                && (existing.peer != peer
                    || existing.entry.holder != entry.holder
                    || existing.releasing)
            {
                return Err((relay.refused)(HoldRefusal::Held));
            }
            takes.then(|| {
                let serial = self.holds.next.fetch_add(1, Ordering::Relaxed);
                holds.insert(
                    key.clone(),
                    Hold {
                        serial,
                        peer: peer.clone(),
                        entry: entry.clone(),
                        link: link.clone(),
                        relay,
                        settled: settled.clone(),
                        releasing: false,
                    },
                );
                serial
            })
        };
        let begun = link
            .client
            .begin(RawRequest {
                method: method.to_owned(),
                params,
                command_id: ctx.command_id.clone(),
                env: None,
            })
            .await;
        let begun = match begun {
            Ok(begun) => begun,
            Err(error) => {
                if let Some(serial) = hold {
                    self.holds.forget(&key, serial);
                    settled.cancel();
                }
                return Err(call_failure(
                    error,
                    &link.name,
                    "answered",
                    "answered something",
                    None,
                ));
            }
        };
        let holds = Arc::clone(&self.holds);
        Ok(Admitted::Effect(
            async move {
                let outcome = begun.value().await.map_err(|error| {
                    call_failure(error, &link.name, "answered", "answered something", None)
                });
                let hold = hold.map(|serial| (serial, &settled));
                holds.answered(&key, hold, &peer, &entry.holder, &outcome);
                outcome.map(Reply::Value)
            }
            .boxed(),
        ))
    }

    async fn supervise(self: Arc<Self>) {
        let mut links = self.links.link_changes();
        let mut membership = self.clients.membership();
        let mut settled = self.holds.settled.subscribe();
        let mut relays: HashMap<(String, u64), (CancellationToken, JoinHandle<()>)> =
            HashMap::new();
        let mut releases = JoinSet::new();
        loop {
            self.relay_links(&mut relays).await;
            self.release_departed(&mut releases);
            tokio::select! {
                biased;
                () = self.stop.cancelled() => break,
                changed = links.changed() => if changed.is_err() { break },
                changed = membership.changed() => if changed.is_err() { break },
                changed = settled.changed() => if changed.is_err() { break },
                Some(_) = releases.join_next() => {}
            }
        }
        for (cancel, task) in relays.into_values() {
            cancel.cancel();
            let _ = task.await;
        }
        releases.shutdown().await;
    }

    async fn relay_links(
        self: &Arc<Self>,
        relays: &mut HashMap<(String, u64), (CancellationToken, JoinHandle<()>)>,
    ) {
        let connected = self.links.connected_links();
        let live: Vec<(String, u64)> = connected
            .iter()
            .map(|link| (link.machine_id.clone(), link.incarnation))
            .collect();
        let gone: Vec<(String, u64)> = relays
            .keys()
            .filter(|key| !live.contains(key))
            .cloned()
            .collect();
        for key in gone {
            if let Some((cancel, task)) = relays.remove(&key) {
                cancel.cancel();
                let _ = task.await;
            }
        }
        for link in connected {
            let key = (link.machine_id.clone(), link.incarnation);
            if relays.contains_key(&key) {
                continue;
            }
            let cancel = self.stop.child_token();
            let task = tokio::spawn(Arc::clone(self).relay_requests(link, cancel.clone()));
            relays.insert(key, (cancel, task));
        }
        self.holds().retain(|_, hold| {
            live.contains(&(hold.link.machine_id.clone(), hold.link.incarnation))
        });
    }

    fn release_departed(self: &Arc<Self>, releases: &mut JoinSet<()>) {
        let mut holds = self.holds();
        for (key, hold) in holds.iter_mut() {
            if hold.releasing || self.clients.attached_as(&hold.peer.0, hold.peer.1) {
                continue;
            }
            hold.releasing = true;
            let gateway = Arc::clone(self);
            let key = key.clone();
            let link = hold.link.clone();
            let settled = hold.settled.clone();
            let serial = hold.serial;
            let entry = hold.entry.clone();
            let relay = hold.relay;
            releases.spawn(async move {
                gateway
                    .release(key, link, settled, serial, relay, entry)
                    .await;
            });
        }
    }

    async fn release(
        &self,
        key: (String, String),
        link: ConnectedLink,
        settled: CancellationToken,
        serial: u64,
        relay: HoldRelay,
        entry: HoldEntry,
    ) {
        let released = tokio::time::timeout(HOLD_RELEASE_WITHIN, async {
            settled.cancelled().await;
            let still = self
                .holds()
                .get(&key)
                .is_some_and(|hold| hold.serial == serial);
            if !still {
                return Ok(());
            }
            link.client
                .request(RawRequest {
                    method: relay.release.to_owned(),
                    params: (relay.release_params)(&entry),
                    command_id: Some(CommandId(uuid::Uuid::new_v4().to_string())),
                    env: None,
                })
                .await
                .map(drop)
                .map_err(|error| error.to_string())
        })
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "no answer within hold_release_ms={}",
                HOLD_RELEASE_WITHIN.as_millis()
            ))
        });
        if let Err(why) = released {
            tracing::warn!(
                event = "gateway.hold_release",
                subsystem = "remote",
                outcome = "error",
                machine = %link.machine_id,
                "a departed client's hold couldn't be released; closing its link: {why}"
            );
            self.links.close_link(&link.machine_id, link.incarnation);
        }
        self.holds.forget(&key, serial);
    }

    async fn relay_requests(self: Arc<Self>, link: ConnectedLink, cancel: CancellationToken) {
        let subscribe = link
            .client
            .subscribe::<ClientRequestsTopic>(NoParams {}, None);
        let subscribed = tokio::select! {
            () = cancel.cancelled() => return,
            subscribed = subscribe => subscribed,
        };
        let mut requests = match subscribed {
            Ok(requests) => requests,
            Err(error) => {
                return self.lost_requests(&link, &cancel, &error.to_string());
            }
        };
        let mut asking: HashMap<String, AbortHandle> = HashMap::new();
        let mut tasks = JoinSet::new();
        loop {
            let step = tokio::select! {
                () = cancel.cancelled() => break,
                Some(_) = tasks.join_next() => continue,
                step = requests.next() => step,
            };
            let pending = match step {
                Some(Ok(Step::Snapshot { data, .. } | Step::Event { data, .. })) => data.requests,
                Some(Ok(Step::Bytes { .. } | Step::Replay { .. })) => continue,
                Some(Ok(Step::End { reason, .. })) => {
                    self.lost_requests(&link, &cancel, &format!("they ended {reason:?}"));
                    break;
                }
                Some(Err(error)) => {
                    self.lost_requests(&link, &cancel, &error.to_string());
                    break;
                }
                None => {
                    self.lost_requests(&link, &cancel, "the link ended");
                    break;
                }
            };
            asking.retain(|id, task| {
                let still = pending.iter().any(|request| request.request_id == *id);
                if !still {
                    task.abort();
                }
                still
            });
            for request in pending {
                if asking.contains_key(&request.request_id) {
                    continue;
                }
                let id = request.request_id.clone();
                let gateway = Arc::clone(&self);
                let link = link.clone();
                let task = tasks.spawn(async move { gateway.answer(link, request).await });
                asking.insert(id, task);
            }
        }
        tasks.shutdown().await;
    }

    fn lost_requests(&self, link: &ConnectedLink, cancel: &CancellationToken, why: &str) {
        if cancel.is_cancelled() {
            return;
        }
        tracing::warn!(
            event = "gateway.client_requests",
            subsystem = "remote",
            outcome = "error",
            machine = %link.machine_id,
            "cannot follow the machine's client requests ({why}); closing its link"
        );
        self.links.close_link(&link.machine_id, link.incarnation);
    }

    async fn answer(&self, link: ConnectedLink, request: PendingClientRequest) {
        let reply = match self.ask(&link, &request).await {
            Ok(result) => ClientReply::Result(result),
            Err(error) => ClientReply::Error(error),
        };
        let answered = link
            .client
            .call::<ClientRespond>(ClientRespondParams {
                request_id: request.request_id.clone(),
                reply,
            })
            .await;
        if let Err(error) = answered {
            tracing::debug!(
                error_kind = %error.cause(),
                event = "gateway.client_respond",
                subsystem = "remote",
                outcome = "error",
                machine = %link.machine_id,
                kind = %request.kind,
                "the machine didn't take a relayed answer: {error}"
            );
        }
    }

    async fn ask(
        &self,
        link: &ConnectedLink,
        request: &PendingClientRequest,
    ) -> Result<Value, BackendError> {
        let Some(relay) = self.relays.request(&request.kind) else {
            return Err(BackendError::new(
                ErrorCode::Unsupported,
                format!(
                    "{} isn't a client request this daemon relays to its desktops",
                    request.kind
                ),
            )
            .with_reason("unknown_client_request"));
        };
        let origin = RelayOrigin {
            environment_id: link.environment_id.clone(),
            machine_id: link.machine_id.clone(),
            name: link.name.clone(),
            root: format!("remote://{}/", link.environment_id),
        };
        relay
            .ask(
                request.params.clone(),
                origin,
                self.requests.clone(),
                self.clients.clone(),
            )
            .await
    }
}

#[async_trait]
impl Gateway for BridgeGateway {
    async fn request(
        &self,
        env: &str,
        ctx: CallContext,
        method: &str,
        params: Value,
    ) -> Result<Admitted<Reply>, BackendError> {
        let relay = self.relays.method(method).cloned();
        if let Some(MethodRelay::Intercept(intercept)) = &relay
            && let Some(value) = intercept(&ctx)
        {
            return Ok(Admitted::Done(Reply::Value(value)));
        }
        let link = self.link_for(env, &ctx).await?;
        let params = match relay {
            Some(MethodRelay::Hold(hold)) => {
                return self.hold(link, ctx, method, params, hold, true).await;
            }
            Some(MethodRelay::Release(hold)) => {
                return self.hold(link, ctx, method, params, hold, false).await;
            }
            Some(MethodRelay::Rewrite(rewrite)) => rewrite(&ctx, params),
            Some(MethodRelay::Intercept(_)) | None => params,
        };
        let begun = link
            .client
            .begin(RawRequest {
                method: method.to_owned(),
                params,
                command_id: ctx.command_id.clone(),
                env: None,
            })
            .await
            .map_err(|error| {
                call_failure(error, &link.name, "answered", "answered something", None)
            })?;
        if ctx.command_id.is_some() {
            tracing::info!(
                event = "remote.forwarded",
                outcome = "sent",
                env,
                link_id = link.incarnation,
                upstream_id = begun.id(),
                method
            );
        } else {
            tracing::debug!(
                event = "remote.forwarded",
                outcome = "sent",
                env,
                link_id = link.incarnation,
                upstream_id = begun.id(),
                method
            );
        }
        let answer: Box<dyn RelayAnswer> = Box::new(LinkAnswer::new(begun, link.name));
        Ok(Admitted::Effect(
            async move { Ok(Reply::Relay(answer)) }.boxed(),
        ))
    }

    async fn subscribe(
        &self,
        env: &str,
        ctx: CallContext,
        topic: &str,
        params: Value,
        cursor: Option<String>,
    ) -> Result<Box<dyn RelayStream>, BackendError> {
        let relay = self.relays.topic(topic).copied();
        if let Some(relay) = relay {
            (relay.admit)(&ctx)?;
        }
        let link = self.link_for(env, &ctx).await?;
        let stream = link
            .client
            .subscribe_relay(RawSubscribe {
                topic: topic.to_owned(),
                params,
                cursor,
                env: None,
            })
            .map_err(|error| {
                call_failure(error, &link.name, "answered", "answered something", None)
            })?;
        tracing::info!(
            event = "remote.subscribed",
            outcome = "sent",
            env,
            link_id = link.incarnation,
            upstream_id = stream.wire_id(),
            topic,
        );
        Ok(Box::new(LinkStream::new(
            stream,
            link.name,
            relay.map(|relay| relay.refusal),
        )))
    }
}

pub struct LinkAnswer {
    begun: Begun,
    name: String,
}

impl LinkAnswer {
    pub fn new(begun: Begun, name: String) -> LinkAnswer {
        LinkAnswer { begun, name }
    }
}

#[async_trait]
impl RelayAnswer for LinkAnswer {
    async fn next(&mut self) -> Option<Result<RelayFrame, BackendError>> {
        let piece = self.begun.next().await?;
        Some(
            piece
                .map(|piece| match piece {
                    RawPiece::Whole(text) => RelayFrame::Text(text),
                    RawPiece::Part(part) => RelayFrame::Part(part),
                })
                .map_err(|error| {
                    call_failure(error, &self.name, "answered", "answered something", None)
                }),
        )
    }
}

pub struct LinkStream {
    relay: RelaySubscription,
    handle: RelayHandle,
    name: String,
    refusal: Option<fn(&BackendError) -> Option<Value>>,
}

impl LinkStream {
    pub fn new(
        relay: RelaySubscription,
        name: String,
        refusal: Option<fn(&BackendError) -> Option<Value>>,
    ) -> LinkStream {
        LinkStream {
            handle: relay.handle(),
            relay,
            name,
            refusal,
        }
    }
}

#[async_trait]
impl RelayStream for LinkStream {
    async fn next(&mut self) -> Option<Relayed> {
        let (step, bytes) = self.relay.next().await?;
        let frame = match step {
            RelayStep::Piece(RawPiece::Whole(text)) => RelayFrame::Text(text),
            RelayStep::Piece(RawPiece::Part(part)) => RelayFrame::Part(part),
            RelayStep::Bytes { offset, bytes } => RelayFrame::Bytes { offset, bytes },
            RelayStep::Replay { bytes } => RelayFrame::Replay { bytes },
            RelayStep::End {
                reason,
                resume_cursor,
                error,
            } => RelayFrame::End {
                reason,
                resume_cursor,
                error,
            },
            RelayStep::Overflow { asked } => RelayFrame::Overflow { asked },
        };
        Some(Relayed { frame, bytes })
    }

    fn input(&self) -> Option<Arc<dyn TopicInput>> {
        Some(Arc::new(LinkInput {
            handle: self.handle.clone(),
            name: self.name.clone(),
            refusal: self.refusal,
        }))
    }

    fn budget(&self) -> Arc<dyn RelayBudget> {
        Arc::new(LinkBudget(self.handle.clone()))
    }
}

struct LinkInput {
    handle: RelayHandle,
    name: String,
    refusal: Option<fn(&BackendError) -> Option<Value>>,
}

impl TopicInput for LinkInput {
    fn input(&self, bytes: bytes::Bytes, kind: InputKind) -> Result<(), BackendError> {
        self.handle.input(&bytes, kind).map_err(|error| {
            call_failure(error, &self.name, "answered", "answered something", None)
        })
    }

    fn refusal(&self, error: &BackendError) -> Option<Value> {
        self.refusal.and_then(|refusal| refusal(error))
    }
}

struct LinkBudget(RelayHandle);

impl RelayBudget for LinkBudget {
    fn transfer(&self, received: usize, queued: usize) -> Result<(), usize> {
        self.0.transfer(received, queued)
    }

    fn written(&self, bytes: usize) {
        self.0.written(bytes);
    }

    fn held_since(&self) -> Option<tokio::time::Instant> {
        self.0.held_since()
    }

    fn hold_changed(&self) -> &Notify {
        self.0.hold_changed()
    }
}

fn stream_required(message: String) -> BackendError {
    BackendError::new(ErrorCode::Unsupported, message).with_reason("gateway_stream_required")
}

pub fn call_failure(
    error: CallError,
    name: &str,
    what: &str,
    unreadable: &str,
    unreadable_reason: Option<&'static str>,
) -> BackendError {
    match error {
        CallError::Server(error) => error,
        CallError::Disconnected { uncertain } => {
            let error = BackendError::new(
                ErrorCode::Unavailable,
                format!("{name} went offline before it {what}"),
            )
            .with_reason(ENVIRONMENT_OFFLINE);
            if uncertain { error.uncertain() } else { error }
        }
        CallError::Protocol(message) => {
            let error = BackendError::new(
                ErrorCode::Internal,
                format!("{name} {unreadable} this daemon can't read: {message}"),
            );
            match unreadable_reason {
                Some(reason) => error.with_reason(reason),
                None => error,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_failure_maps_each_link_failure() {
        let server = BackendError::new(ErrorCode::Forbidden, "no").with_reason("denied");
        assert_eq!(
            call_failure(
                CallError::Server(server.clone()),
                "box",
                "answered",
                "answered something",
                None,
            ),
            server
        );

        let offline = call_failure(
            CallError::Disconnected { uncertain: false },
            "box",
            "answered",
            "answered something",
            None,
        );
        assert_eq!(offline.code, ErrorCode::Unavailable);
        assert_eq!(offline.reason.as_deref(), Some("environment_offline"));
        assert!(!offline.uncertain);
        assert_eq!(offline.message, "box went offline before it answered");

        let uncertain = call_failure(
            CallError::Disconnected { uncertain: true },
            "box",
            "answered",
            "answered something",
            None,
        );
        assert_eq!(uncertain.reason.as_deref(), Some("environment_offline"));
        assert!(uncertain.uncertain);

        let unreadable = call_failure(
            CallError::Protocol("bad json".to_owned()),
            "box",
            "answered",
            "answered something",
            None,
        );
        assert_eq!(unreadable.code, ErrorCode::Internal);
        assert_eq!(unreadable.reason, None);
        assert_eq!(
            unreadable.message,
            "box answered something this daemon can't read: bad json"
        );

        let with_reason = call_failure(
            CallError::Protocol("bad json".to_owned()),
            "box",
            "sent conversation s1",
            "sent conversation s1 as something",
            Some("remote_protocol_error"),
        );
        assert_eq!(with_reason.code, ErrorCode::Internal);
        assert_eq!(with_reason.reason.as_deref(), Some("remote_protocol_error"));
        assert!(
            with_reason
                .message
                .starts_with("box sent conversation s1 as something")
        );
    }
}

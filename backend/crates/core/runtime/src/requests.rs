use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{oneshot, watch};

use super::clients::Clients;
use super::context::ClientInfo;
use super::topic::TopicItem;
use minicode_kernel::error::{BackendError, ErrorCode, LimitInfo};
use minicode_kernel::{ClientId, Clock};
use minicode_protocol::backend::{PendingClientRequest, PendingClientRequests};
use minicode_protocol::{ClientKind, ClientRequestKind};

const TIMEOUT_LIMIT: &str = "client_request_ms";

#[derive(Clone)]
pub struct ClientRequests {
    inner: Arc<Inner>,
}

struct Inner {
    clients: Clients,
    clock: Clock,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    pending: Vec<Pending>,
    channels: HashMap<(ClientId, u64), Channel>,
}

struct Pending {
    id: String,
    target: ClientId,
    connection: Option<u64>,
    kind: &'static str,
    params: Value,
    expires_at: i64,
    check: fn(&Value, &Value) -> Result<(), Refusal>,
    reply: oneshot::Sender<Result<Value, BackendError>>,
}

struct Channel {
    tx: watch::Sender<TopicItem>,
    version: u64,
}

impl ClientRequests {
    pub fn new(clients: Clients, clock: Clock) -> ClientRequests {
        ClientRequests {
            inner: Arc::new(Inner {
                clients,
                clock,
                state: Mutex::new(State::default()),
            }),
        }
    }

    pub async fn ask_owners<K: ClientRequestKind>(
        &self,
        params: K::Params,
        timeout: Duration,
    ) -> Result<Option<Vec<K::Result>>, BackendError> {
        let params = encode::<K>(params)?;
        let before = self.inner.clients.editor_owners();
        let asked: Vec<ClientId> = before
            .asked()
            .into_iter()
            .map(|owner| owner.info.id.clone())
            .collect();
        if asked.is_empty() {
            return Ok(None);
        }
        let answers = self.wait_for::<K>(unbound(asked), params, timeout).await?;
        let after = self.inner.clients.editor_owners();
        let bridge_asked = before.desktops.is_empty();
        if after.desktops != before.desktops || (bridge_asked && after.bridge != before.bridge) {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!(
                    "the clients asked for {} changed before every answer arrived; ask again",
                    K::NAME
                ),
            )
            .with_reason("editor_owners_changed"));
        }
        decode_all::<K>(answers).map(Some)
    }

    pub async fn ask_bound<K: ClientRequestKind>(
        &self,
        client: ClientId,
        connection: u64,
        params: K::Params,
        timeout: Duration,
    ) -> Result<K::Result, BackendError> {
        let params = encode::<K>(params)?;
        let membership = self.inner.clients.membership();
        if !self.inner.clients.attached_as(&client, connection) {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!(
                    "client {client}'s connection that asked is gone, so {} wasn't asked",
                    K::NAME
                ),
            )
            .with_reason("client_detached"));
        }
        let mut answers = self
            .ask_connections::<K>(membership, vec![(client, connection)], params, timeout)
            .await?;
        answers.pop().ok_or_else(|| {
            BackendError::new(
                ErrorCode::Internal,
                format!("{} got no answer for its one request", K::NAME),
            )
        })
    }

    async fn ask_connections<K: ClientRequestKind>(
        &self,
        mut membership: watch::Receiver<()>,
        connections: Vec<(ClientId, u64)>,
        params: Value,
        timeout: Duration,
    ) -> Result<Vec<K::Result>, BackendError> {
        let bound = connections
            .iter()
            .map(|(client, connection)| (client.clone(), Some(*connection)))
            .collect();
        let gone = async {
            loop {
                let clients = &self.inner.clients;
                if let Some((client, _)) = connections
                    .iter()
                    .find(|(client, connection)| !clients.attached_as(client, *connection))
                {
                    return client.clone();
                }
                if membership.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        };
        let answers = tokio::select! {
            biased;
            answers = self.wait_for::<K>(bound, params, timeout) => answers?,
            client = gone => {
                return Err(BackendError::new(
                    ErrorCode::Unavailable,
                    format!(
                        "client {client} disconnected before it answered {}; it may have acted \
                         on it",
                        K::NAME
                    ),
                )
                .with_reason("client_detached")
                .uncertain());
            }
        };
        decode_all::<K>(answers)
    }

    async fn wait_for<K: ClientRequestKind>(
        &self,
        clients: Vec<(ClientId, Option<u64>)>,
        params: Value,
        timeout: Duration,
    ) -> Result<Vec<Value>, BackendError> {
        let bound = clients.iter().any(|(_, connection)| connection.is_some());
        let timeout_ms = millis(timeout);
        let expires_at = self
            .inner
            .clock
            .now_ms()
            .saturating_add(i64::try_from(timeout_ms).unwrap_or(i64::MAX));
        let mut asked = Asked {
            requests: self,
            ids: Vec::new(),
        };
        let mut replies = Vec::new();
        {
            let mut state = self.inner.lock();
            for (client, connection) in clients {
                let (reply, replied) = oneshot::channel();
                let id = uuid::Uuid::new_v4().to_string();
                state.pending.push(Pending {
                    id: id.clone(),
                    target: client.clone(),
                    connection,
                    kind: K::NAME,
                    params: params.clone(),
                    expires_at,
                    check: checks::<K>,
                    reply,
                });
                state.publish(&client);
                asked.ids.push(id);
                replies.push(replied);
            }
        }
        let started = tokio::time::Instant::now();
        let answers =
            futures::future::try_join_all(replies.into_iter().map(|replied| async move {
                replied.await.unwrap_or_else(|_| {
                    Err(BackendError::new(
                        ErrorCode::Internal,
                        "a client request was dropped unanswered",
                    ))
                })
            }));
        match tokio::time::timeout(timeout, answers).await {
            Ok(answers) => answers,
            Err(_) => {
                let error = expired(K::NAME, timeout_ms, millis(started.elapsed()));
                Err(if bound { error.uncertain() } else { error })
            }
        }
    }

    pub fn attached(&self, kind: Option<ClientKind>) -> Vec<ClientInfo> {
        self.inner.clients.attached(kind)
    }

    pub fn focus(&self, client: &ClientId, window: String) {
        let now = self.inner.clock.now_ms();
        self.inner.clients.focus(client, window, now);
    }

    pub fn subscribe(&self, client: &ClientId, connection: u64) -> watch::Receiver<TopicItem> {
        let mut state = self.inner.lock();
        state.prune();
        let key = (client.clone(), connection);
        if let Some(channel) = state.channels.get(&key) {
            return channel.tx.subscribe();
        }
        let value = pending_for(&state.pending, client, connection);
        let (tx, rx) = watch::channel(item(&value, 0));
        state.channels.insert(key, Channel { tx, version: 0 });
        rx
    }

    pub fn respond(
        &self,
        from: &ClientId,
        connection: u64,
        request_id: &str,
        reply: Result<Value, BackendError>,
    ) -> Result<(), BackendError> {
        let mut state = self.inner.lock();
        let Some(at) = state.pending.iter().position(|pending| {
            pending.id == request_id
                && pending.target == *from
                && pending.connection.is_none_or(|bound| bound == connection)
        }) else {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("client {from} has no pending request {request_id}"),
            )
            .with_reason("unknown_request"));
        };
        if let Ok(result) = &reply {
            let pending = &state.pending[at];
            (pending.check)(&pending.params, result).map_err(|refusal| match refusal {
                Refusal::Shape(error) => BackendError::new(
                    ErrorCode::BadRequest,
                    format!("the result of {} {request_id} {error}", pending.kind),
                )
                .with_reason("invalid_result"),
                Refusal::Kind(error) => error,
            })?;
        }
        let answered = state.pending.remove(at);
        state.publish(from);
        drop(state);
        let _ = answered.reply.send(reply);
        Ok(())
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn publish(&mut self, client: &ClientId) {
        self.prune();
        let pending = &self.pending;
        for ((id, connection), channel) in &mut self.channels {
            if id != client {
                continue;
            }
            channel.version += 1;
            let value = pending_for(pending, client, *connection);
            channel.tx.send_replace(item(&value, channel.version));
        }
    }

    fn prune(&mut self) {
        self.channels
            .retain(|_, channel| channel.tx.receiver_count() > 0);
    }
}

struct Asked<'a> {
    requests: &'a ClientRequests,
    ids: Vec<String>,
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        let mut state = self.requests.inner.lock();
        let mut withdrawn = Vec::new();
        state.pending.retain(|pending| {
            let ours = self.ids.contains(&pending.id);
            if ours {
                withdrawn.push(pending.target.clone());
            }
            !ours
        });
        for client in withdrawn {
            state.publish(&client);
        }
    }
}

fn pending_for(pending: &[Pending], client: &ClientId, connection: u64) -> PendingClientRequests {
    PendingClientRequests {
        requests: pending
            .iter()
            .filter(|pending| {
                pending.target == *client
                    && pending.connection.is_none_or(|bound| bound == connection)
            })
            .map(|pending| PendingClientRequest {
                request_id: pending.id.clone(),
                kind: pending.kind.to_owned(),
                params: pending.params.clone(),
                expires_at: pending.expires_at,
            })
            .collect(),
    }
}

fn unbound(clients: Vec<ClientId>) -> Vec<(ClientId, Option<u64>)> {
    clients.into_iter().map(|client| (client, None)).collect()
}

fn item(value: &PendingClientRequests, version: u64) -> TopicItem {
    TopicItem {
        data: serde_json::to_value(value)
            .expect("pending client requests are plain data and always serialize")
            .into(),
        cursor: version.to_string(),
    }
}

fn encode<K: ClientRequestKind>(params: K::Params) -> Result<Value, BackendError> {
    serde_json::to_value(params).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode {} params: {error}", K::NAME),
        )
    })
}

fn decode_all<K: ClientRequestKind>(answers: Vec<Value>) -> Result<Vec<K::Result>, BackendError> {
    answers
        .into_iter()
        .map(|answer| {
            serde_json::from_value(answer).map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("a checked {} result doesn't decode: {error}", K::NAME),
                )
            })
        })
        .collect()
}

enum Refusal {
    Shape(String),
    Kind(BackendError),
}

fn checks<K: ClientRequestKind>(params: &Value, result: &Value) -> Result<(), Refusal> {
    let result = serde_path_to_error::deserialize::<_, K::Result>(result).map_err(|error| {
        Refusal::Shape(format!(
            "doesn't fit at {}: {}",
            error.path(),
            error.inner()
        ))
    })?;
    let params = <K::Params as serde::Deserialize>::deserialize(params).map_err(|error| {
        Refusal::Kind(BackendError::new(
            ErrorCode::Internal,
            format!("the params of a pending {} don't decode: {error}", K::NAME),
        ))
    })?;
    K::validate_result(&params, &result).map_err(Refusal::Kind)
}

fn expired(kind: &str, max: u64, actual: u64) -> BackendError {
    BackendError {
        limit: Some(Box::new(LimitInfo {
            name: TIMEOUT_LIMIT.to_owned(),
            max,
            actual,
        })),
        ..BackendError::new(
            ErrorCode::Timeout,
            format!("no client answered {kind} in time; {TIMEOUT_LIMIT}={max}"),
        )
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};
    use serde_json::json;

    use super::*;
    use crate::context::Via;
    use minicode_protocol::AppId;

    struct Prompt;

    impl ClientRequestKind for Prompt {
        const NAME: &'static str = "test.prompt";
        type Params = Text;
        type Result = Text;
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
    struct Text {
        text: String,
    }

    fn text(text: &str) -> Text {
        Text {
            text: text.to_owned(),
        }
    }

    fn id(id: &str) -> ClientId {
        ClientId(id.to_owned())
    }

    fn info(client: &str, kind: ClientKind) -> ClientInfo {
        ClientInfo {
            id: id(client),
            kind,
            name: client.to_owned(),
            app: kind.states_app().then_some(AppId::MINICODE),
            features: crate::clients::tests::duties(kind),
            connected_at: 1,
            focused_at: None,
            window: None,
            via: Via::Socket,
            device: None,
        }
    }

    fn listed(rx: &mut watch::Receiver<TopicItem>) -> Vec<PendingClientRequest> {
        let value: PendingClientRequests =
            serde_json::from_value(rx.borrow_and_update().data.to_value()).unwrap();
        value.requests
    }

    async fn next(rx: &mut watch::Receiver<TopicItem>) -> Vec<PendingClientRequest> {
        rx.changed().await.unwrap();
        listed(rx)
    }

    #[tokio::test(start_paused = true)]
    async fn expiry_fails_timeout_naming_the_limit() {
        let clients = Clients::new();
        clients.add(info("desktop", ClientKind::Desktop)).unwrap();
        let requests = ClientRequests::new(clients, Clock::system());
        let desktop = id("desktop");
        let mut pending = requests.subscribe(&desktop, 0);
        assert!(listed(&mut pending).is_empty());

        let asker = requests.clone();
        let ask = tokio::spawn(async move {
            asker
                .ask_owners::<Prompt>(text("still there?"), Duration::from_secs(5))
                .await
        });
        let asked = next(&mut pending).await;
        assert_eq!(
            (asked.len(), asked[0].kind.as_str(), &asked[0].params),
            (1, "test.prompt", &json!({"text": "still there?"}))
        );

        let error = ask.await.unwrap().unwrap_err();
        assert_eq!(
            (error.code, error.uncertain, error.limit.map(|limit| *limit)),
            (
                ErrorCode::Timeout,
                false,
                Some(LimitInfo {
                    name: "client_request_ms".to_owned(),
                    max: 5000,
                    actual: 5000,
                })
            )
        );
        assert!(
            error.message.ends_with("client_request_ms=5000"),
            "{}",
            error.message
        );
        assert!(next(&mut pending).await.is_empty());
        let late = requests
            .respond(
                &desktop,
                0,
                &asked[0].request_id,
                Ok(json!({"text": "yes"})),
            )
            .unwrap_err();
        assert_eq!(
            (late.code, late.reason.as_deref()),
            (ErrorCode::NotFound, Some("unknown_request"))
        );
    }

    fn ask_owners(
        requests: &ClientRequests,
    ) -> tokio::task::JoinHandle<Result<Option<Vec<Text>>, BackendError>> {
        let asker = requests.clone();
        tokio::spawn(async move {
            asker
                .ask_owners::<Prompt>(text("editors?"), Duration::from_secs(5))
                .await
        })
    }

    async fn pending(rx: &mut watch::Receiver<TopicItem>) -> String {
        let mut pending = listed(rx);
        while pending.is_empty() {
            pending = next(rx).await;
        }
        pending[0].request_id.clone()
    }

    async fn answer(
        requests: &ClientRequests,
        rx: &mut watch::Receiver<TopicItem>,
        client: &str,
        reply: Result<Value, BackendError>,
    ) {
        let request = pending(rx).await;
        requests.respond(&id(client), 0, &request, reply).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn editor_owners_answer_only_while_the_same_connections_stay() {
        let clients = Clients::new();
        let requests = ClientRequests::new(clients.clone(), Clock::system());
        assert_eq!(ask_owners(&requests).await.unwrap().unwrap(), None);

        clients.add(info("d1", ClientKind::Desktop)).unwrap();
        clients.add(info("d2", ClientKind::Desktop)).unwrap();
        clients.add(info("bridge", ClientKind::Bridge)).unwrap();
        let (mut d1, mut d2) = (
            requests.subscribe(&id("d1"), 0),
            requests.subscribe(&id("d2"), 0),
        );
        let mut bridge = requests.subscribe(&id("bridge"), 0);
        let asked = ask_owners(&requests);
        answer(&requests, &mut d1, "d1", Ok(json!({"text": "one"}))).await;
        answer(&requests, &mut d2, "d2", Ok(json!({"text": "two"}))).await;
        assert_eq!(
            asked.await.unwrap().unwrap(),
            Some(vec![text("one"), text("two")])
        );
        assert!(
            listed(&mut bridge).is_empty(),
            "a bridge was asked beside desktops"
        );

        let asked = ask_owners(&requests);
        answer(&requests, &mut d1, "d1", Ok(json!({"text": "one"}))).await;
        clients.remove(
            &id("d2"),
            clients
                .snapshot()
                .iter()
                .find(|entry| entry.info.id == id("d2"))
                .unwrap()
                .incarnation,
        );
        clients.add(info("d2", ClientKind::Desktop)).unwrap();
        answer(&requests, &mut d2, "d2", Ok(json!({"text": "two"}))).await;
        let replaced = asked.await.unwrap().unwrap_err();
        assert_eq!(replaced.reason.as_deref(), Some("editor_owners_changed"));

        let asked = ask_owners(&requests);
        let request = pending(&mut d1).await;
        requests.focus(&id("d1"), "other".to_owned());
        requests
            .respond(&id("d1"), 0, &request, Ok(json!({"text": "one"})))
            .unwrap();
        answer(&requests, &mut d2, "d2", Ok(json!({"text": "two"}))).await;
        let focused = asked.await.unwrap().unwrap_err();
        assert_eq!(focused.reason.as_deref(), Some("editor_owners_changed"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_headless_check_asks_the_first_bridge_and_its_failure_refuses() {
        let clients = Clients::new();
        let requests = ClientRequests::new(clients.clone(), Clock::system());
        let bridge_connection = clients
            .add(info("bridge", ClientKind::Bridge))
            .unwrap()
            .incarnation;
        clients.add(info("later", ClientKind::Bridge)).unwrap();
        let mut bridge = requests.subscribe(&id("bridge"), 0);
        let mut later = requests.subscribe(&id("later"), 0);

        let asked = ask_owners(&requests);
        answer(
            &requests,
            &mut bridge,
            "bridge",
            Ok(json!({"text": "none"})),
        )
        .await;
        assert_eq!(asked.await.unwrap().unwrap(), Some(vec![text("none")]));
        assert!(listed(&mut later).is_empty(), "the second bridge was asked");

        let unavailable = BackendError::new(ErrorCode::Unavailable, "no desktop downstream");
        let asked = ask_owners(&requests);
        answer(&requests, &mut bridge, "bridge", Err(unavailable.clone())).await;
        assert_eq!(asked.await.unwrap().unwrap_err(), unavailable);

        let asked = ask_owners(&requests);
        let request = pending(&mut bridge).await;
        let desktop = clients
            .add(info("desktop", ClientKind::Desktop))
            .unwrap()
            .incarnation;
        requests
            .respond(&id("bridge"), 0, &request, Ok(json!({"text": "none"})))
            .unwrap();
        let joined = asked.await.unwrap().unwrap_err();
        assert_eq!(joined.reason.as_deref(), Some("editor_owners_changed"));
        clients.remove(&id("desktop"), desktop);

        let asked = ask_owners(&requests);
        let request = pending(&mut bridge).await;
        clients.remove(&id("bridge"), bridge_connection);
        clients.add(info("bridge", ClientKind::Bridge)).unwrap();
        requests
            .respond(&id("bridge"), 0, &request, Ok(json!({"text": "none"})))
            .unwrap();
        let replaced = asked.await.unwrap().unwrap_err();
        assert_eq!(replaced.reason.as_deref(), Some("editor_owners_changed"));
    }

    #[tokio::test]
    async fn a_bad_result_is_refused_and_an_error_answer_fails_the_ask() {
        let clients = Clients::new();
        clients.add(info("desktop", ClientKind::Desktop)).unwrap();
        let requests = ClientRequests::new(clients, Clock::system());
        let desktop = id("desktop");
        let mut pending = requests.subscribe(&desktop, 0);
        let asker = requests.clone();
        let ask = tokio::spawn(async move {
            asker
                .ask_owners::<Prompt>(text("name?"), Duration::from_secs(60))
                .await
        });
        let request_id = next(&mut pending).await[0].request_id.clone();

        let refused = requests
            .respond(&desktop, 0, &request_id, Ok(json!({"txt": "typo"})))
            .unwrap_err();
        assert_eq!(
            (refused.code, refused.reason.as_deref()),
            (ErrorCode::BadRequest, Some("invalid_result"))
        );
        assert!(refused.message.contains("text"), "{}", refused.message);
        assert!(
            !pending.has_changed().unwrap(),
            "a refused answer withdrew the request"
        );

        let declined = BackendError::new(ErrorCode::Cancelled, "the user closed the prompt")
            .with_reason("dismissed");
        requests
            .respond(&desktop, 0, &request_id, Err(declined.clone()))
            .unwrap();
        assert_eq!(ask.await.unwrap().unwrap_err(), declined);
        assert!(next(&mut pending).await.is_empty());
    }
}

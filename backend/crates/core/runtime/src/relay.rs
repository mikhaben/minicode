use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::Value;

use super::clients::{Attachment, Clients, focused_desktop};
use super::context::CallContext;
use super::gateway::RelayBudget;
use super::requests::ClientRequests;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::relay::{self, Kind, RelayError};
use minicode_protocol::{
    AppId, ClientRequestKind, MAX_FRAME_BYTES, Part, SSH_PROMPT_FEATURE, ServerFrame, parts,
};

pub fn encode(frame: &ServerFrame) -> String {
    serde_json::to_string(frame).expect("a server frame is plain data and always serializes")
}

pub fn rewrite_whole(text: &str, id: u64) -> Result<(Kind, Vec<String>), RelayError> {
    let head = relay::head(text).ok_or_else(|| {
        RelayError::Protocol("a relayed frame doesn't start with its kind and id".to_owned())
    })?;
    let rewritten = relay::with_id(text, &head, id);
    if rewritten.len() <= MAX_FRAME_BYTES {
        return Ok((head.kind, vec![rewritten]));
    }
    let pieces = parts::split_for(&rewritten, MAX_FRAME_BYTES, Some(id))?
        .iter()
        .map(encode)
        .collect();
    Ok((head.kind, pieces))
}

pub fn encode_parts(parts: Vec<Part>) -> Vec<String> {
    parts
        .into_iter()
        .map(|part| encode(&ServerFrame::Part(part)))
        .collect()
}

pub fn relay_failure(error: RelayError) -> BackendError {
    match error {
        RelayError::InvalidFrame(error) => {
            BackendError::new(ErrorCode::Internal, error.to_string())
                .with_reason("invalid_frame")
                .uncertain()
        }
        RelayError::Protocol(message) => BackendError::new(
            ErrorCode::Internal,
            format!("the environment broke the forwarding contract: {message}"),
        )
        .with_reason("relay_broken"),
        RelayError::Limit(limit) => BackendError {
            message: format!("a forwarded frame is too large: {limit}"),
            limit: Some(Box::new(limit)),
            ..BackendError::new(ErrorCode::LimitExceeded, "")
        },
    }
}

pub struct Credit {
    budget: Arc<dyn RelayBudget>,
    bytes: usize,
}

impl Credit {
    pub fn received(budget: Arc<dyn RelayBudget>, bytes: usize) -> Credit {
        Credit { budget, bytes }
    }

    pub fn split(mut self, sizes: &[usize]) -> Result<Vec<Credit>, usize> {
        let received = std::mem::take(&mut self.bytes);
        let queued = sizes.iter().sum();
        if let Err(asked) = self.budget.transfer(received, queued) {
            self.budget.written(queued);
            return Err(asked);
        }
        Ok(sizes
            .iter()
            .map(|&bytes| Credit {
                budget: Arc::clone(&self.budget),
                bytes,
            })
            .collect())
    }
}

impl Drop for Credit {
    fn drop(&mut self) {
        if self.bytes > 0 {
            self.budget.written(self.bytes);
        }
    }
}

pub type Interceptor = Arc<dyn Fn(&CallContext) -> Option<Value> + Send + Sync>;

pub type MergeAnswers<R> = fn(Vec<R>, &RelayOrigin) -> Result<R, BackendError>;

#[derive(Clone)]
pub enum MethodRelay {
    Intercept(Interceptor),
    Hold(HoldRelay),
    Release(HoldRelay),
    Rewrite(fn(&CallContext, Value) -> Value),
}

#[derive(Clone, Copy)]
pub struct HoldRelay {
    pub release: &'static str,
    pub entry: fn(&Value) -> Result<HoldEntry, String>,
    pub release_params: fn(&HoldEntry) -> Value,
    pub refused: fn(HoldRefusal) -> BackendError,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldEntry {
    pub resource: String,
    pub holder: String,
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldRefusal {
    Detached,
    Held,
}

#[derive(Clone, Copy)]
pub struct TopicRelay {
    pub admit: fn(&CallContext) -> Result<(), BackendError>,
    pub refusal: fn(&BackendError) -> Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Askee {
    Focused,
    EveryDesktop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayOrigin {
    pub environment_id: String,
    pub machine_id: String,
    pub name: String,
    pub root: String,
}

type RelayAsk = Arc<
    dyn Fn(
            Value,
            RelayOrigin,
            ClientRequests,
            Clients,
        ) -> BoxFuture<'static, Result<Value, BackendError>>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub struct RequestRelay {
    kind: &'static str,
    ask: RelayAsk,
}

impl RequestRelay {
    pub fn focused<K: ClientRequestKind>(
        within: Duration,
        params: fn(K::Params, &RelayOrigin) -> K::Params,
    ) -> RequestRelay
    where
        K::Params: Clone,
    {
        RequestRelay::new::<K>(Askee::Focused, within, params, only::<K::Result>)
    }

    pub fn every_desktop<K: ClientRequestKind>(
        within: Duration,
        params: fn(K::Params, &RelayOrigin) -> K::Params,
        merge: MergeAnswers<K::Result>,
    ) -> RequestRelay
    where
        K::Params: Clone,
    {
        RequestRelay::new::<K>(Askee::EveryDesktop, within, params, merge)
    }

    fn new<K: ClientRequestKind>(
        askee: Askee,
        within: Duration,
        params: fn(K::Params, &RelayOrigin) -> K::Params,
        merge: MergeAnswers<K::Result>,
    ) -> RequestRelay
    where
        K::Params: Clone,
    {
        let ask: RelayAsk = Arc::new(move |asked, origin, requests, clients| {
            async move {
                let asked = decode_params::<K>(asked)?;
                let desktops = match askee {
                    Askee::Focused => {
                        let attached = unbound(clients.snapshot());
                        if !attached
                            .iter()
                            .any(|entry| entry.info.has_feature(SSH_PROMPT_FEATURE))
                        {
                            return Err(no_desktop("no desktop is attached"));
                        }
                        let focused = focused_desktop(&attached)
                            .cloned()
                            .ok_or_else(|| no_desktop("no attached desktop has reported focus"))?;
                        vec![focused]
                    }
                    Askee::EveryDesktop => unbound(clients.editor_owners().desktops),
                };
                let wrapped = params(asked, &origin);
                let asks = desktops.iter().map(|desktop| {
                    requests.ask_bound::<K>(
                        desktop.info.id.clone(),
                        desktop.incarnation,
                        wrapped.clone(),
                        within,
                    )
                });
                let answers = futures::future::try_join_all(asks).await?;
                if askee == Askee::EveryDesktop
                    && unbound(clients.editor_owners().desktops) != desktops
                {
                    return Err(BackendError::new(
                        ErrorCode::Unavailable,
                        format!(
                            "the attached desktops changed while {} waited for their answers; \
                             retry",
                            K::NAME
                        ),
                    )
                    .with_reason("editor_owners_changed"));
                }
                encode_result::<K>(&merge(answers, &origin)?)
            }
            .boxed()
        });
        RequestRelay { kind: K::NAME, ask }
    }

    pub fn ask(
        &self,
        params: Value,
        origin: RelayOrigin,
        requests: ClientRequests,
        clients: Clients,
    ) -> BoxFuture<'static, Result<Value, BackendError>> {
        (self.ask)(params, origin, requests, clients)
    }
}

fn unbound(entries: Vec<Attachment>) -> Vec<Attachment> {
    entries
        .into_iter()
        .filter(|entry| entry.info.device.is_none())
        .collect()
}

fn only<R>(answers: Vec<R>, _origin: &RelayOrigin) -> Result<R, BackendError> {
    answers
        .into_iter()
        .next()
        .ok_or_else(|| BackendError::new(ErrorCode::Internal, "a relayed request got no answer"))
}

fn no_desktop(message: &str) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message).with_reason("no_desktop_attached")
}

fn decode_params<K: ClientRequestKind>(params: Value) -> Result<K::Params, BackendError> {
    serde_json::from_value(params).map_err(|error| {
        BackendError::new(
            ErrorCode::BadRequest,
            format!("the {} params don't decode: {error}", K::NAME),
        )
    })
}

fn encode_result<K: ClientRequestKind>(result: &K::Result) -> Result<Value, BackendError> {
    serde_json::to_value(result).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode the {} result: {error}", K::NAME),
        )
    })
}

#[derive(Clone, Default)]
pub struct Relays {
    methods: BTreeMap<&'static str, MethodRelay>,
    topics: BTreeMap<&'static str, TopicRelay>,
    requests: BTreeMap<&'static str, RequestRelay>,
}

impl Relays {
    pub fn method(&self, name: &str) -> Option<&MethodRelay> {
        self.methods.get(name)
    }

    pub fn topic(&self, name: &str) -> Option<&TopicRelay> {
        self.topics.get(name)
    }

    pub fn request(&self, kind: &str) -> Option<&RequestRelay> {
        self.requests.get(kind)
    }

    pub(crate) fn add_method(&mut self, name: &'static str, relay: MethodRelay) {
        assert!(
            self.methods.insert(name, relay).is_none(),
            "method {name} declares its relay twice"
        );
    }

    pub(crate) fn add_topic(&mut self, name: &'static str, relay: TopicRelay) {
        assert!(
            self.topics.insert(name, relay).is_none(),
            "topic {name} declares its relay twice"
        );
    }

    pub(crate) fn add_request(&mut self, relay: RequestRelay) {
        let kind = relay.kind;
        assert!(
            self.requests.insert(kind, relay).is_none(),
            "client request {kind} declares its relay twice"
        );
    }
}

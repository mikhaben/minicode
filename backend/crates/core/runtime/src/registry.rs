use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::marker::PhantomData;
use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::context::{CallContext, ModuleContext};
use super::relay::{MethodRelay, Relays, RequestRelay, TopicRelay};
use super::topic::{TopicHandler, TopicItem, WatchTopic};
use super::{Module, ModuleId};
use minicode_kernel::CommandId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::schema::{MethodSpec, RequestSpec, TopicSpec};
use minicode_protocol::{Attrs, ClientRequestKind, Method, Topic, TopicKind};

pub enum Admitted<R> {
    Done(R),
    Effect(BoxFuture<'static, Result<R, BackendError>>),
}

type PlainFn = Arc<
    dyn Fn(CallContext, Value) -> BoxFuture<'static, Result<Value, BackendError>> + Send + Sync,
>;
type CommandFn = Arc<
    dyn Fn(CallContext, Value) -> BoxFuture<'static, Result<Admitted<Value>, BackendError>>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub enum Handler {
    Plain(PlainFn),
    Command(CommandFn),
}

#[derive(Clone)]
pub struct MethodEntry {
    pub attrs: Attrs,
    pub handler: Handler,
}

#[derive(Clone)]
pub struct TopicEntry {
    pub kind: TopicKind,
    pub attrs: Attrs,
    pub handler: Arc<dyn TopicHandler>,
}

pub struct Job {
    pub module: ModuleId,
    pub name: &'static str,
    pub run:
        Box<dyn FnOnce(ModuleContext, CancellationToken) -> BoxFuture<'static, ()> + Send + Sync>,
}

#[derive(Default)]
pub struct Registry {
    methods: BTreeMap<&'static str, MethodEntry>,
    topics: BTreeMap<&'static str, TopicEntry>,
    capabilities: BTreeSet<&'static str>,
    relays: Relays,
    jobs: Vec<Job>,
}

impl Registry {
    pub fn new() -> Registry {
        Registry::default()
    }

    pub fn method<M, F, Fut>(&mut self, handler: F)
    where
        M: Method,
        F: Fn(CallContext, M::Params) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<M::Result, BackendError>> + Send + 'static,
    {
        assert!(
            !M::ATTRS.command,
            "{} is a command; register it with Registry::command",
            M::NAME
        );
        let handler = Arc::new(handler);
        let call: PlainFn = Arc::new(move |ctx, params| {
            let handler = Arc::clone(&handler);
            async move {
                let params = decode::<M::Params>(M::NAME, params)?;
                encode(M::NAME, handler(ctx, params).await?)
            }
            .boxed()
        });
        self.insert_method(M::NAME, M::ATTRS, Handler::Plain(call));
    }

    pub fn command<M, F, Fut>(&mut self, handler: F)
    where
        M: Method,
        F: Fn(CallContext, CommandId, M::Params) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Admitted<M::Result>, BackendError>> + Send + 'static,
    {
        assert!(
            M::ATTRS.command,
            "{} is not a command; register it with Registry::method",
            M::NAME
        );
        let handler = Arc::new(handler);
        let call: CommandFn = Arc::new(move |ctx, params| {
            let handler = Arc::clone(&handler);
            async move {
                let command_id = ctx.command_id.clone().ok_or_else(|| {
                    BackendError::new(
                        ErrorCode::BadRequest,
                        format!("{} is a command and needs a commandId", M::NAME),
                    )
                    .with_reason("command_id_required")
                })?;
                let params = decode::<M::Params>(M::NAME, params)?;
                Ok(match handler(ctx, command_id, params).await? {
                    Admitted::Done(result) => Admitted::Done(encode(M::NAME, result)?),
                    Admitted::Effect(effect) => {
                        Admitted::Effect(async move { encode(M::NAME, effect.await?) }.boxed())
                    }
                })
            }
            .boxed()
        });
        self.insert_method(M::NAME, M::ATTRS, Handler::Command(call));
    }

    pub fn topic<T: Topic>(&mut self, handler: Arc<dyn TopicHandler>) {
        let entry = TopicEntry {
            kind: T::KIND,
            attrs: T::ATTRS,
            handler,
        };
        assert!(
            self.topics.insert(T::NAME, entry).is_none(),
            "topic {} is registered twice",
            T::NAME
        );
    }

    pub fn capability(&mut self, name: &'static str) {
        self.capabilities.insert(name);
    }

    pub fn relay_method<M: Method>(&mut self, relay: MethodRelay) {
        assert!(
            M::ATTRS.remote,
            "{} isn't forwarded; it has no relay",
            M::NAME
        );
        self.relays.add_method(M::NAME, relay);
    }

    pub fn relay_topic<T: Topic>(&mut self, relay: TopicRelay) {
        assert!(
            T::ATTRS.remote,
            "{} isn't forwarded; it has no relay",
            T::NAME
        );
        self.relays.add_topic(T::NAME, relay);
    }

    pub fn relay_request(&mut self, relay: RequestRelay) {
        self.relays.add_request(relay);
    }

    pub fn relays(&self) -> &Relays {
        &self.relays
    }

    pub fn take_jobs(&mut self) -> Vec<Job> {
        std::mem::take(&mut self.jobs)
    }

    pub fn methods(&self) -> Vec<&'static str> {
        self.methods.keys().copied().collect()
    }

    pub fn topics(&self) -> Vec<&'static str> {
        self.topics.keys().copied().collect()
    }

    pub fn capabilities(&self) -> Vec<&'static str> {
        self.capabilities.iter().copied().collect()
    }

    pub fn method_entry(&self, name: &str) -> Option<&MethodEntry> {
        self.methods.get(name)
    }

    pub fn topic_entry(&self, name: &str) -> Option<&TopicEntry> {
        self.topics.get(name)
    }

    fn insert_method(&mut self, name: &'static str, attrs: Attrs, handler: Handler) {
        assert!(
            self.methods
                .insert(name, MethodEntry { attrs, handler })
                .is_none(),
            "method {name} is registered twice"
        );
    }
}

#[derive(Debug, Default)]
pub struct ApiSpec {
    pub methods: Vec<MethodSpec>,
    pub topics: Vec<TopicSpec>,
    pub requests: Vec<RequestSpec>,
    pub capabilities: Vec<&'static str>,
}

pub struct Registrar<M> {
    spec: ApiSpec,
    bound: Option<Bound<M>>,
}

struct Bound<M> {
    module: Arc<M>,
    registry: Registry,
    serving: bool,
}

impl<M: Module> Registrar<M> {
    pub(crate) fn spec() -> Registrar<M> {
        Registrar {
            spec: ApiSpec::default(),
            bound: None,
        }
    }

    pub(crate) fn bind(module: Arc<M>, registry: Registry) -> Registrar<M> {
        let serving = module.serves();
        Registrar {
            spec: ApiSpec::default(),
            bound: Some(Bound {
                module,
                registry,
                serving,
            }),
        }
    }

    pub(crate) fn into_spec(self) -> ApiSpec {
        self.spec
    }

    pub(crate) fn into_registry(self) -> Registry {
        self.bound.map(|bound| bound.registry).unwrap_or_default()
    }

    fn serving(&mut self) -> Option<(&Arc<M>, &mut Registry)> {
        self.bound
            .as_mut()
            .filter(|bound| bound.serving)
            .map(|bound| (&bound.module, &mut bound.registry))
    }

    pub fn method<T, F, Fut>(&mut self, handler: F)
    where
        T: Method,
        F: Fn(Arc<M>, CallContext, T::Params) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<T::Result, BackendError>> + Send + 'static,
    {
        self.spec.methods.push(MethodSpec::of::<T>());
        if let Some((module, registry)) = self.serving() {
            let module = Arc::clone(module);
            registry
                .method::<T, _, _>(move |ctx, params| handler(Arc::clone(&module), ctx, params));
        }
    }

    pub fn command<T, F, Fut>(&mut self, handler: F)
    where
        T: Method,
        F: Fn(Arc<M>, CallContext, CommandId, T::Params) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Admitted<T::Result>, BackendError>> + Send + 'static,
    {
        self.spec.methods.push(MethodSpec::of::<T>());
        if let Some((module, registry)) = self.serving() {
            let module = Arc::clone(module);
            registry.command::<T, _, _>(move |ctx, command_id, params| {
                handler(Arc::clone(&module), ctx, command_id, params)
            });
        }
    }

    pub fn topic<T: Topic>(&mut self, make: fn(&Arc<M>) -> Arc<dyn TopicHandler>) {
        self.spec.topics.push(TopicSpec::of::<T>());
        if let Some((module, registry)) = self.serving() {
            let handler = make(module);
            registry.topic::<T>(handler);
        }
    }

    pub fn watch_topic<T, F, Fut>(&mut self, watch: F)
    where
        T: Topic,
        F: Fn(Arc<M>, CallContext, T::Params) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<watch::Receiver<TopicItem>, BackendError>> + Send + 'static,
    {
        self.spec.topics.push(TopicSpec::of::<T>());
        if let Some((module, registry)) = self.serving() {
            registry.topic::<T>(Arc::new(WatchTopic {
                module: Arc::clone(module),
                watch,
                topic: PhantomData::<fn() -> T>,
            }));
        }
    }

    pub fn request<K: ClientRequestKind>(&mut self) {
        self.spec.requests.push(RequestSpec::of::<K>());
    }

    pub fn capability(&mut self, name: &'static str) {
        self.spec.capabilities.push(name);
        if let Some((_, registry)) = self.serving() {
            registry.capability(name);
        }
    }

    pub fn job(
        &mut self,
        name: &'static str,
        run: fn(Arc<M>, ModuleContext, CancellationToken) -> BoxFuture<'static, ()>,
    ) {
        if let Some((module, registry)) = self.serving() {
            let module = Arc::clone(module);
            registry.jobs.push(Job {
                module: M::ID,
                name,
                run: Box::new(move |ctx, stop| run(module, ctx, stop)),
            });
        }
    }

    pub fn relay_method<T: Method>(&mut self, relay: MethodRelay) {
        if let Some(bound) = &mut self.bound {
            bound.registry.relay_method::<T>(relay);
        }
    }

    pub fn relay_method_of<T: Method>(&mut self, make: fn(&Arc<M>) -> MethodRelay) {
        if let Some(bound) = &mut self.bound {
            let relay = make(&bound.module);
            bound.registry.relay_method::<T>(relay);
        }
    }

    pub fn relay_topic<T: Topic>(&mut self, relay: TopicRelay) {
        if let Some(bound) = &mut self.bound {
            bound.registry.relay_topic::<T>(relay);
        }
    }

    pub fn relay_request(&mut self, relay: RequestRelay) {
        if let Some(bound) = &mut self.bound {
            bound.registry.relay_request(relay);
        }
    }
}

fn decode<P: DeserializeOwned>(method: &str, params: Value) -> Result<P, BackendError> {
    serde_path_to_error::deserialize(params).map_err(|error| {
        BackendError::new(
            ErrorCode::BadRequest,
            format!("{method} params at {}: {}", error.path(), error.inner()),
        )
    })
}

fn encode<R: Serialize>(method: &str, result: R) -> Result<Value, BackendError> {
    serde_json::to_value(result).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode the {method} result: {error}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use super::*;

    #[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
    struct Nested {
        inner: Inner,
    }

    #[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
    struct Inner {
        count: u32,
    }

    #[test]
    fn a_params_failure_names_its_json_path() {
        let error = decode::<Nested>("test.m", serde_json::json!({ "inner": { "count": "x" } }))
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::BadRequest);
        assert!(
            error.message.starts_with("test.m params at inner.count: "),
            "{}",
            error.message
        );
    }

    struct Probe;
    impl Method for Probe {
        const NAME: &'static str = "test.probe";
        const ATTRS: Attrs = Attrs {
            webview: false,
            remote: false,
            command: false,
        };
        type Params = Inner;
        type Result = Inner;
    }

    #[test]
    #[should_panic(expected = "method test.probe is registered twice")]
    fn a_name_registered_twice_panics() {
        let mut registry = Registry::new();
        registry.method::<Probe, _, _>(|_ctx, inner| async move { Ok(inner) });
        registry.method::<Probe, _, _>(|_ctx, inner| async move { Ok(inner) });
    }

    #[test]
    #[should_panic(expected = "test.probe is not a command")]
    fn the_admission_kind_must_match_the_marker() {
        let mut registry = Registry::new();
        registry.command::<Probe, _, _>(|_ctx, _command_id, inner| async move {
            Ok(Admitted::Done(inner))
        });
    }

    #[tokio::test]
    async fn a_command_receives_the_requests_id() {
        use crate::context::{ClientInfo, Via};
        use minicode_kernel::{ClientId, CommandId};
        use minicode_protocol::{AppId, ClientKind};

        struct CommandProbe;
        impl Method for CommandProbe {
            const NAME: &'static str = "test.command";
            const ATTRS: Attrs = Attrs::COMMAND;
            type Params = ();
            type Result = String;
        }

        let mut registry = Registry::new();
        registry.command::<CommandProbe, _, _>(|_ctx, command_id, ()| async move {
            Ok(Admitted::Done(command_id.0))
        });
        let ctx = CallContext {
            client: ClientInfo {
                id: ClientId("client".to_owned()),
                kind: ClientKind::Desktop,
                name: "test".to_owned(),
                app: Some(AppId::MINICODE),
                features: vec![],
                connected_at: 0,
                focused_at: None,
                window: None,
                via: Via::Socket,
                device: None,
            },
            connection: 1,
            env: None,
            grant: None,
            command_id: Some(CommandId("request-command".to_owned())),
            cancel: CancellationToken::new(),
        };
        let Handler::Command(handler) = &registry.method_entry(CommandProbe::NAME).unwrap().handler
        else {
            panic!("command registered as a plain method");
        };
        let Admitted::Done(result) = handler(ctx, Value::Null).await.unwrap() else {
            panic!("command did not return its id at admission");
        };
        assert_eq!(result, serde_json::json!("request-command"));
    }
}

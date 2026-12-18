pub mod backend;
pub mod blobs;
mod clients;
mod context;
mod events;
pub mod fence;
mod gateway;
mod grant;
pub mod paths;
mod presence;
pub mod receipts;
mod registry;
pub mod relay;
mod requests;
pub mod settings;
pub mod storage;
mod topic;

use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;

pub use clients::{Added, AlreadyAttached, Clients};
pub use context::{
    BINARY_FEATURE, CallContext, ClientInfo, ModuleContext, TERMINAL_FEATURE, Via, app_mismatch,
};
pub use events::Events;
pub use fence::{
    DeclineReason, Floor, ReservationHolder, ReserveOutcome, WorkCounts, WorkFence, WorkKind,
    WorkLease,
};
pub use gateway::{Gateway, RelayAnswer, RelayBudget, RelayFrame, RelayStream, Relayed, Reply};
pub use grant::{GrantPolicy, GrantScope, GrantVerifier};
pub use presence::start_modules;
pub use presence::{DesktopPresence, ModuleWorkers};
pub use registry::{Admitted, ApiSpec, Registrar, Registry};
pub use registry::{Handler, MethodEntry};
pub use requests::ClientRequests;
pub use topic::{
    STREAM_GAP, TopicData, TopicHandler, TopicInput, TopicItem, TopicStep, TopicStream,
    canonical_json, digest, stream_gap, topic_params, value_digest, watch_stream,
};

use minicode_kernel::error::BackendError;

pub type ModuleId = &'static str;

pub trait Module: Sized + Send + Sync + 'static {
    const ID: ModuleId;

    const SCHEMA: &'static str = "";

    const MIGRATIONS: &'static [minicode_platform::store::Migration] = &[];

    fn api(api: &mut Registrar<Self>);

    fn serves(&self) -> bool {
        true
    }

    fn start(self: Arc<Self>, _ctx: ModuleContext) -> BoxFuture<'static, Result<(), BackendError>> {
        async { Ok(()) }.boxed()
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        async {}.boxed()
    }
}

pub trait Running: Send + Sync {
    fn id(&self) -> ModuleId;

    fn bind(self: Arc<Self>, registry: &mut Registry);

    fn start(self: Arc<Self>, ctx: ModuleContext) -> BoxFuture<'static, Result<(), BackendError>>;

    fn stop(&self) -> BoxFuture<'_, ()>;
}

impl<M: Module> Running for M {
    fn id(&self) -> ModuleId {
        M::ID
    }

    fn bind(self: Arc<Self>, registry: &mut Registry) {
        let mut api = Registrar::bind(self, std::mem::take(registry));
        M::api(&mut api);
        *registry = api.into_registry();
    }

    fn start(self: Arc<Self>, ctx: ModuleContext) -> BoxFuture<'static, Result<(), BackendError>> {
        <M as Module>::start(self, ctx)
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        <M as Module>::stop(self)
    }
}

#[derive(Clone, Copy)]
pub struct ModuleType {
    pub id: ModuleId,
    pub schema: &'static str,
    pub migrations: &'static [minicode_platform::store::Migration],
    pub api: fn() -> ApiSpec,
}

impl ModuleType {
    pub const fn of<M: Module>() -> ModuleType {
        ModuleType {
            id: M::ID,
            schema: M::SCHEMA,
            migrations: M::MIGRATIONS,
            api: api_of::<M>,
        }
    }
}

fn api_of<M: Module>() -> ApiSpec {
    let mut api = Registrar::<M>::spec();
    M::api(&mut api);
    api.into_spec()
}

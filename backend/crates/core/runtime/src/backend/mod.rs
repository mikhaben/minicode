pub mod blobs;
mod documents;
pub mod meta;
mod permissions;
pub const SCHEMA: &str = include_str!("schema.sql");
pub mod presentation;
mod status;

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use futures::FutureExt;
use futures::future::BoxFuture;
use tokio::sync::watch;

use self::documents::Documents;
use self::meta::{read_machine_identity, set_machine_identity};
use self::permissions::Permissions;
use self::presentation::Presentation;
use self::status::{StatusFeed, running_work};
use crate::blobs::BlobStore;
use crate::storage::Storage;
use crate::{
    CallContext, ClientRequests, DeclineReason, Module, ModuleContext, ModuleId, Registrar,
    ReservationHolder, ReserveOutcome, TopicItem, WorkFence,
};
use minicode_kernel::Clock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::Store;
use minicode_protocol::Namespace;
use minicode_protocol::backend::{
    BackendDescribe, BackendDescription, BackendIdentity, BackendIdentityParams,
    BackendIdentitySet, BackendPermissionsGet, BackendPermissionsTopic, BackendPing,
    BackendReleaseUpdate, BackendReserveUpdate, BackendStatusTopic, ClientDocumentGet,
    ClientDocumentKey, ClientDocumentSet, ClientDocumentSetParams, ClientDocumentTopic,
    ClientDocumentUpdate, ClientDocumentUpdateParams, ClientFocus, ClientFocusParams,
    ClientFocusResult, ClientReply, ClientRequestsTopic, ClientRespond, ClientRespondParams,
    ClientRespondResult, FocusDeclined, HarnessInfo, NoParams, Platform, ReleaseUpdateResult,
    ReserveDeclined, ReserveUpdateParams, ReserveUpdateResult, WorkHolder,
};
use minicode_protocol::blobs::{BlobsRead, BlobsUpload};
use minicode_protocol::presentation::PresentationIntents;

const MACHINE_SETTINGS_V1: &str = "machine-settings-v1";

pub struct BootInfo {
    pub boot_id: String,
    pub build: String,
    pub started_at: i64,
    opened: OnceLock<Opened>,
}

struct Opened {
    environment_id: String,
    capabilities: Vec<String>,
}

impl BootInfo {
    pub fn new(boot_id: String, build: String, started_at: i64) -> Arc<BootInfo> {
        Arc::new(BootInfo {
            boot_id,
            build,
            started_at,
            opened: OnceLock::new(),
        })
    }

    pub fn opened(&self, environment_id: String, capabilities: Vec<String>) {
        let _ = self.opened.set(Opened {
            environment_id,
            capabilities,
        });
    }

    pub fn environment_id(&self) -> Option<&str> {
        self.opened
            .get()
            .map(|opened| opened.environment_id.as_str())
    }
}

pub struct Backend {
    boot: Arc<BootInfo>,
    documents: Documents,
    presentation: Presentation,
    permissions: Arc<Permissions>,
    harnesses: Vec<HarnessInfo>,
    storage: Storage,
    started: OnceLock<Started>,
    feed: Mutex<Option<FeedToRun>>,
}

struct FeedToRun {
    feed: StatusFeed,
    fence: watch::Receiver<()>,
    identity: watch::Receiver<()>,
    storage: watch::Receiver<Option<minicode_protocol::backend::MachineStorage>>,
}

struct Started {
    store: Store,
    fence: WorkFence,
    clock: Clock,
    requests: ClientRequests,
    blobs: Arc<dyn BlobStore>,
    namespace: Namespace,
    environment_id: String,
    capabilities: Vec<String>,
    status: watch::Receiver<TopicItem>,
    identity: watch::Sender<()>,
}

impl Backend {
    pub fn new(
        boot: Arc<BootInfo>,
        presentation: Presentation,
        harnesses: Vec<HarnessInfo>,
        storage: Storage,
    ) -> Arc<Backend> {
        Arc::new(Backend {
            boot,
            documents: Documents::new(),
            presentation,
            permissions: Permissions::new(),
            harnesses,
            storage,
            started: OnceLock::new(),
            feed: Mutex::new(None),
        })
    }

    fn started(&self) -> Result<&Started, BackendError> {
        self.started.get().ok_or_else(|| {
            BackendError::new(ErrorCode::Unavailable, "the backend module has not started")
        })
    }

    async fn describe(&self) -> Result<BackendDescription, BackendError> {
        let started = self.started()?;
        let identity = read_machine_identity(&started.store).await?;
        let home = minicode_kernel::testing::user_home()?.unwrap_or_default();
        let cwd = std::env::current_dir().unwrap_or_else(|_| home.clone());
        Ok(BackendDescription {
            environment_id: started.environment_id.clone(),
            boot_id: self.boot.boot_id.clone(),
            build: self.boot.build.clone(),
            namespace: started.namespace,
            platform: platform(),
            arch: std::env::consts::ARCH.to_owned(),
            capabilities: started.capabilities.clone(),
            home_dir: home.to_string_lossy().into_owned(),
            default_cwd: cwd.to_string_lossy().into_owned(),
            host_name: minicode_platform::host_name(),
            local_host_name: minicode_platform::local_host_name(),
            name: identity.name,
            icon: identity.icon,
            harnesses: self.harnesses.clone(),
        })
    }

    async fn set_identity(
        &self,
        params: BackendIdentityParams,
    ) -> Result<BackendIdentity, BackendError> {
        let started = self.started()?;
        let saved = set_machine_identity(&started.store, params).await?;
        started.identity.send_replace(());
        Ok(saved)
    }

    async fn reserve(
        &self,
        ctx: &CallContext,
        build_id: &str,
    ) -> Result<ReserveUpdateResult, BackendError> {
        if build_id.len() != 64
            || !build_id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!("buildId must be 64 lowercase hex digits, got {build_id:?}"),
            ));
        }
        let holder = ReservationHolder {
            client: ctx.client.id.clone(),
            connection: ctx.connection,
            gone: ctx.cancel.clone(),
        };
        let outcome = self.started()?.fence.reserve_held(build_id, holder).await?;
        Ok(match outcome {
            ReserveOutcome::Reserved => ReserveUpdateResult {
                reserved: true,
                reason: None,
                running: None,
                holders: Vec::new(),
            },
            ReserveOutcome::Declined {
                reason,
                running,
                holders,
            } => ReserveUpdateResult {
                reserved: false,
                reason: Some(match reason {
                    DeclineReason::RunningWork => ReserveDeclined::RunningWork,
                    DeclineReason::AlreadyReserved => ReserveDeclined::AlreadyReserved,
                }),
                running: Some(running_work(running)),
                holders: holders
                    .into_iter()
                    .map(|(kind, label)| WorkHolder {
                        kind: kind.as_str().to_owned(),
                        label,
                    })
                    .collect(),
            },
        })
    }

    fn focus(&self, ctx: &CallContext, window: String) -> Result<ClientFocusResult, BackendError> {
        let started = self.started()?;
        if !ctx.client.kind.is_interactive() {
            return Ok(ClientFocusResult {
                focused: false,
                reason: Some(FocusDeclined::NotDesktop),
            });
        }
        started.requests.focus(&ctx.client.id, window);
        Ok(ClientFocusResult {
            focused: true,
            reason: None,
        })
    }

    fn respond(
        &self,
        ctx: &CallContext,
        params: ClientRespondParams,
    ) -> Result<ClientRespondResult, BackendError> {
        let reply = match params.reply {
            ClientReply::Result(result) => Ok(result),
            ClientReply::Error(error) => Err(error),
        };
        self.started()?.requests.respond(
            &ctx.client.id,
            ctx.connection,
            &params.request_id,
            reply,
        )?;
        Ok(ClientRespondResult {})
    }
}

fn platform() -> Platform {
    match std::env::consts::OS {
        "macos" => Platform::Darwin,
        "linux" => Platform::Linux,
        _ => Platform::Unknown,
    }
}

impl Module for Backend {
    const ID: ModuleId = "backend";
    const SCHEMA: &'static str = SCHEMA;

    fn api(api: &mut Registrar<Self>) {
        api.method::<BackendPing, _, _>(|_m, _ctx, _params| async move { Ok(NoParams {}) });
        api.capability(MACHINE_SETTINGS_V1);
        api.method::<BackendDescribe, _, _>(|m, _ctx, _params| async move { m.describe().await });
        api.method::<BackendIdentitySet, _, _>(|m, _ctx, params| async move {
            m.set_identity(params).await
        });
        api.method::<BackendReserveUpdate, _, _>(
            |m, ctx, ReserveUpdateParams { build_id }| async move { m.reserve(&ctx, &build_id).await },
        );
        api.method::<BackendReleaseUpdate, _, _>(|m, _ctx, _params| async move {
            m.started()?.fence.release().await?;
            Ok(ReleaseUpdateResult { released: true })
        });
        api.method::<ClientDocumentGet, _, _>(
            |m, ctx, ClientDocumentKey { key, app }| async move {
                let app = ctx.owner(app.as_ref())?;
                Documents::get(&m.started()?.store, app, key).await
            },
        );
        api.method::<ClientDocumentSet, _, _>(
            |m,
             ctx,
             ClientDocumentSetParams {
                 key,
                 value,
                 if_absent,
                 app,
             }| async move {
                let app = ctx.owner(app.as_ref())?;
                let started = m.started()?;
                let now = started.clock.now_ms();
                m.documents
                    .set(&started.store, app, now, key, value, if_absent)
                    .await
            },
        );
        api.method::<ClientDocumentUpdate, _, _>(
            |m,
             ctx,
             ClientDocumentUpdateParams {
                 key,
                 entry,
                 value,
                 app,
             }| async move {
                let app = ctx.owner(app.as_ref())?;
                let started = m.started()?;
                let now = started.clock.now_ms();
                m.documents
                    .update(&started.store, app, now, key, entry, value)
                    .await
            },
        );
        api.method::<ClientFocus, _, _>(|m, ctx, ClientFocusParams { window }| {
            let focused = m.focus(&ctx, window);
            async move { focused }
        });
        api.method::<ClientRespond, _, _>(|m, ctx, params| {
            let responded = m.respond(&ctx, params);
            async move { responded }
        });
        api.method::<BackendPermissionsGet, _, _>(|m, _ctx, _params| {
            let report = m.permissions.get();
            async move { report }
        });
        api.method::<BlobsUpload, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            blobs::upload(&*m.started()?.blobs, app, params)
                .await
                .map_err(|error| m.storage.explained(error))
        });
        api.method::<BlobsRead, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            blobs::read(&*m.started()?.blobs, app, params).await
        });
        api.watch_topic::<BackendStatusTopic, _, _>(|m, _ctx, _params| async move {
            Ok(m.started()?.status.clone())
        });
        api.watch_topic::<BackendPermissionsTopic, _, _>(|m, _ctx, _params| {
            let permissions = m.permissions.subscribe();
            async move { permissions }
        });
        api.watch_topic::<ClientDocumentTopic, _, _>(|m, ctx, params| async move {
            let ClientDocumentKey { key, app } = params;
            let app = ctx.owner(app.as_ref())?;
            if key.is_empty() {
                return Err(BackendError::new(
                    ErrorCode::NotFound,
                    "client.document needs a key",
                ));
            }
            m.documents.watch(&m.started()?.store, app, key).await
        });
        api.topic::<PresentationIntents>(|m| m.presentation.topic());
        api.watch_topic::<ClientRequestsTopic, _, _>(|m, ctx, _params| async move {
            Ok(m.started()?
                .requests
                .subscribe(&ctx.client.id, ctx.connection))
        });
        api.job("status", |m, _ctx, stop| {
            async move {
                let feed = m.feed.lock().unwrap_or_else(PoisonError::into_inner).take();
                if let Some(FeedToRun {
                    feed,
                    fence,
                    identity,
                    storage,
                }) = feed
                {
                    status::run(feed, fence, identity, storage, stop).await;
                }
            }
            .boxed()
        });
        api.job("storage", |m, _ctx, stop| {
            m.storage.clone().run(stop).boxed()
        });
        api.job("blob-sweep", |_m, ctx, stop| {
            blobs::sweep_daily(ctx.store, ctx.blobs, ctx.clock, stop).boxed()
        });
    }

    fn start(self: Arc<Self>, ctx: ModuleContext) -> BoxFuture<'static, Result<(), BackendError>> {
        async move {
            if self.started.get().is_some() {
                return Ok(());
            }
            let opened = self.boot.opened.get().ok_or_else(|| {
                BackendError::new(
                    ErrorCode::Internal,
                    "the backend started before the daemon recorded its environment and capabilities",
                )
            })?;
            let fence_changes = ctx.fence.changes();
            let storage_changes = self.storage.subscribe();
            let feed = StatusFeed::open(
                ctx.fence.clone(),
                ctx.store.clone(),
                self.storage.subscribe(),
                self.boot.boot_id.clone(),
                self.boot.started_at,
            )
            .await?;
            let (identity, identity_changes) = watch::channel(());
            let started = Started {
                status: feed.subscribe(),
                identity,
                store: ctx.store,
                fence: ctx.fence,
                clock: ctx.clock,
                requests: ctx.requests,
                blobs: ctx.blobs,
                namespace: ctx.namespace,
                environment_id: opened.environment_id.clone(),
                capabilities: opened.capabilities.clone(),
            };
            if self.started.set(started).is_ok() {
                *self.feed.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some(FeedToRun {
                        feed,
                        fence: fence_changes,
                        identity: identity_changes,
                        storage: storage_changes,
                    });
            }
            Ok(())
        }
        .boxed()
    }
}

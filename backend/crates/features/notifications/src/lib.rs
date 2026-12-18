pub(crate) const SCHEMA: &str = include_str!("schema.sql");
pub mod producers;
pub mod service;
pub(crate) mod text;

use minicode_kernel::LogCause;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::Value;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::notifications::{
    NotificationsClaim, NotificationsConsumeOpen, NotificationsOpen, NotificationsOpened,
    NotificationsTopic,
};
use minicode_protocol::{AppId, EndReason};
use minicode_runtime::relay::MethodRelay;
use minicode_runtime::{
    CallContext, Module, ModuleContext, ModuleId, Registrar, TopicHandler, TopicItem, TopicStep,
    TopicStream, topic_params,
};

use self::producers::InputWatcher;
use self::service::{CandidateGuard, NotificationService};
use minicode_sessions::api::SessionsApi;

pub struct NotificationsModule {
    service: NotificationService,
    sessions: SessionsApi,
    rescan: Arc<Notify>,
    watcher: Mutex<Option<(CancellationToken, JoinHandle<()>)>>,
}

impl NotificationsModule {
    pub fn new(service: NotificationService, sessions: SessionsApi) -> Arc<NotificationsModule> {
        Arc::new(NotificationsModule {
            service,
            sessions,
            rescan: Arc::new(Notify::new()),
            watcher: Mutex::new(None),
        })
    }

    fn watcher(&self) -> std::sync::MutexGuard<'_, Option<(CancellationToken, JoinHandle<()>)>> {
        self.watcher.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Module for NotificationsModule {
    const ID: ModuleId = "notifications";
    const SCHEMA: &'static str = SCHEMA;

    fn api(api: &mut Registrar<Self>) {
        api.method::<NotificationsClaim, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.claim(params.ids, &ctx.client, app).await
        });
        api.relay_method_of::<NotificationsClaim>(|m| {
            let service = m.service.clone();
            MethodRelay::Intercept(Arc::new(move |ctx| {
                ctx.client
                    .app
                    .and_then(|app| service.display_owner(app))
                    .is_some_and(|owner| owner != ctx.client.id)
                    .then(|| Value::Array(Vec::new()))
            }))
        });
        api.method::<NotificationsOpen, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.open(params.id, app).await?;
            Ok(NotificationsOpened {})
        });
        api.method::<NotificationsConsumeOpen, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.consume_open(params.ids, app).await
        });
        api.topic::<NotificationsTopic>(|m| Arc::new(Topic(m.service.clone())));
    }

    fn start(self: Arc<Self>, ctx: ModuleContext) -> BoxFuture<'static, Result<(), BackendError>> {
        async move {
            self.service.start(&ctx).await?;
            if !self.service.producing() {
                return Ok(());
            }
            if let Err(error) = self.service.prune().await {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "notifications.prune",
                    subsystem = "notifications",
                    outcome = "error",
                    "cannot prune old notifications: {error}"
                );
            }
            let mut watcher = self.watcher();
            if watcher.is_some() {
                self.rescan.notify_one();
                return Ok(());
            }
            let stop = CancellationToken::new();
            let watcher_task = InputWatcher::new(self.service.clone(), self.sessions.clone());
            let task = tokio::spawn(watcher_task.run(
                ctx.desktops.subscribe(),
                Arc::clone(&self.rescan),
                stop.clone(),
            ));
            *watcher = Some((stop, task));
            Ok(())
        }
        .boxed()
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        async move {
            let running = self.watcher().take();
            if let Some((stop, task)) = running {
                stop.cancel();
                let _ = task.await;
            }
        }
        .boxed()
    }
}

struct Topic(NotificationService);

#[async_trait]
impl TopicHandler for Topic {
    async fn open(
        &self,
        ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let params = topic_params::<NotificationsTopic>(params)?;
        let app = ctx.owner(params.app.as_ref())?;
        let candidate = self.0.candidate(ctx.client.id.clone());
        let mut changes = self.0.changes();
        let revision = *changes.borrow_and_update();
        let first = item(&self.0, revision, app).await?;
        let stream = PendingStream {
            service: self.0.clone(),
            app,
            changes,
            _candidate: candidate,
        };
        Ok((first, Box::new(stream)))
    }
}

struct PendingStream {
    service: NotificationService,
    app: AppId,
    changes: watch::Receiver<u64>,
    _candidate: CandidateGuard,
}

#[async_trait]
impl TopicStream for PendingStream {
    async fn next(&mut self) -> Option<TopicStep> {
        self.changes.changed().await.ok()?;
        let revision = *self.changes.borrow_and_update();
        Some(match item(&self.service, revision, self.app).await {
            Ok(item) => TopicStep::Event(item),
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "notifications.topic",
                    subsystem = "notifications",
                    outcome = "error",
                    "the pending notifications failed, so the subscription ends: {error}"
                );
                TopicStep::End {
                    reason: EndReason::Failed,
                    resume_cursor: None,
                }
            }
        })
    }
}

async fn item(
    service: &NotificationService,
    revision: u64,
    app: AppId,
) -> Result<TopicItem, BackendError> {
    let pending = service.pending(app).await?;
    let data = serde_json::to_value(pending).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode the pending notifications: {error}"),
        )
    })?;
    Ok(TopicItem {
        data: data.into(),
        cursor: revision.to_string(),
    })
}

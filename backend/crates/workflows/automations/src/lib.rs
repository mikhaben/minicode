pub(crate) mod cron;
pub(crate) mod events;
pub(crate) mod followups;
pub(crate) mod launcher;
pub(crate) mod reminders;
pub mod remote;
pub(crate) mod schedule;
pub(crate) mod scheduler;
pub mod service;
pub(crate) mod store;
pub mod targets;
pub mod zone;

use minicode_kernel::LogCause;
use std::sync::Arc;

use async_trait::async_trait;
use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::Value;
use tokio::sync::watch;

use self::service::{AutomationsService, Reach};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::automations::{
    AutomationsDelete, AutomationsDismissFailure, AutomationsGrant, AutomationsLinks,
    AutomationsMarkIssueSeen, AutomationsRunNow, AutomationsRunsList, AutomationsTopic,
    AutomationsUpsert, RemindersClear, RemindersList, RemindersSet,
};
use minicode_protocol::{AppId, EndReason};
use minicode_runtime::{
    CallContext, Module, ModuleContext, ModuleId, Registrar, TopicHandler, TopicItem, TopicStep,
    TopicStream, WorkKind, topic_params,
};

pub(crate) const WORK_AUTOMATION_LAUNCH: WorkKind = WorkKind::new("automationLaunch");

pub const SCHEMA: &str = include_str!("schema.sql");

pub struct AutomationsModule {
    service: AutomationsService,
}

impl AutomationsModule {
    pub fn new(service: AutomationsService) -> Arc<AutomationsModule> {
        Arc::new(AutomationsModule { service })
    }
}

impl Module for AutomationsModule {
    const ID: ModuleId = "automations";
    const SCHEMA: &'static str = SCHEMA;

    fn api(api: &mut Registrar<Self>) {
        api.method::<AutomationsUpsert, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service
                .upsert(params, app, device(&ctx), Reach::Any)
                .await
        });
        api.method::<AutomationsDelete, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service
                .delete(params, app, device(&ctx), Reach::Any)
                .await
        });
        api.method::<AutomationsLinks, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.links(params, app).await
        });
        api.method::<AutomationsGrant, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.grant(params, app).await
        });
        api.method::<AutomationsDismissFailure, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.dismiss_failure(params, app).await
        });
        api.method::<AutomationsMarkIssueSeen, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.mark_issue_seen(params, app).await
        });
        api.method::<AutomationsRunsList, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.runs(params, app, device(&ctx), Reach::Any).await
        });
        api.command::<AutomationsRunNow, _, _>(|m, ctx, command_id, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service
                .run_now(command_id, params, app, device(&ctx), Reach::Any)
                .await
        });
        api.method::<RemindersList, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.reminders(app).await
        });
        api.method::<RemindersSet, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.set_reminder(params, app).await
        });
        api.method::<RemindersClear, _, _>(|m, ctx, params| async move {
            let app = ctx.owner(params.app.as_ref())?;
            m.service.clear_reminder(params, app).await
        });
        api.topic::<AutomationsTopic>(|m| Arc::new(Topic(m.service.clone())));
        api.job("reminders", |m, ctx, stop| {
            m.service.clone().run_reminders(ctx, stop).boxed()
        });
        api.job("followups", |m, ctx, stop| {
            m.service.clone().follow_up(ctx, stop).boxed()
        });
        api.job("consumed", |m, _ctx, stop| {
            async move {
                if let Some(consumed) = m.service.take_consumed() {
                    m.service.clone().follow_consumed(consumed, stop).await;
                }
            }
            .boxed()
        });
    }

    fn start(self: Arc<Self>, ctx: ModuleContext) -> BoxFuture<'static, Result<(), BackendError>> {
        self.service.start(ctx);
        async { Ok(()) }.boxed()
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        async move { self.service.stop().await }.boxed()
    }
}

fn device(ctx: &CallContext) -> bool {
    ctx.client.device.is_some()
}

struct Topic(AutomationsService);

#[async_trait]
impl TopicHandler for Topic {
    async fn open(
        &self,
        ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let params = topic_params::<AutomationsTopic>(params)?;
        let app = ctx.owner(params.app.as_ref())?;
        self.0.ensure_scheduler();
        let mut changes = self.0.changes();
        let revision = *changes.borrow_and_update();
        let device = device(&ctx);
        let first = item(&self.0, revision, app, device).await?;
        let stream = ListStream {
            service: self.0.clone(),
            changes,
            app,
            device,
        };
        Ok((first, Box::new(stream)))
    }
}

struct ListStream {
    service: AutomationsService,
    changes: watch::Receiver<u64>,
    app: AppId,
    device: bool,
}

#[async_trait]
impl TopicStream for ListStream {
    async fn next(&mut self) -> Option<TopicStep> {
        self.changes.changed().await.ok()?;
        let revision = *self.changes.borrow_and_update();
        Some(
            match item(&self.service, revision, self.app, self.device).await {
                Ok(item) => TopicStep::Event(item),
                Err(error) => {
                    tracing::warn!(
                        error_kind = %error.cause(),
                        event = "automations.topic",
                        subsystem = "automations",
                        outcome = "error",
                        "the automations list failed, so the subscription ends: {error}"
                    );
                    TopicStep::End {
                        reason: EndReason::Failed,
                        resume_cursor: None,
                    }
                }
            },
        )
    }
}

async fn item(
    service: &AutomationsService,
    revision: u64,
    app: AppId,
    device: bool,
) -> Result<TopicItem, BackendError> {
    let automations = service.list(app, device).await?;
    let data = serde_json::to_value(automations).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode the automations: {error}"),
        )
    })?;
    Ok(TopicItem {
        data: data.into(),
        cursor: revision.to_string(),
    })
}

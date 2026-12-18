pub(crate) const SCHEMA: &str = include_str!("schema.sql");
mod error;
mod files;
mod home;
mod profile;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::{Mutex, watch};

use error::MinibotError;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, LogCause};
use minicode_organization::Organization;
use minicode_platform::store::Store;
use minicode_protocol::minibot::{
    MINIBOT_APP, MinibotHomeEnsure, MinibotProfileTopic, MinibotProfileUpdate,
};
use minicode_protocol::settings::SettingKey;
use minicode_protocol::{AppId, EndReason};
use minicode_runtime::{
    CallContext, Module, ModuleId, Registrar, TopicHandler, TopicItem, TopicStep, TopicStream,
    topic_params,
};
use minicode_sessions::api::SessionsApi;
use minicode_sessions::ports::{AutoArchivePolicy, AutoArchiveScope};

pub const AUTO_ARCHIVE: AutoArchivePolicy = AutoArchivePolicy {
    app: MINIBOT_APP,
    days: SettingKey::SessionsAutoArchiveDaysMinibot,
    scope: AutoArchiveScope::ChildrenOnly,
};

pub struct MinibotModule {
    store: Store,
    clock: Clock,
    sessions: SessionsApi,
    organization: Organization,
    home: PathBuf,
    lock: Mutex<()>,
    changes: watch::Sender<u64>,
}

impl MinibotModule {
    pub fn new(
        store: Store,
        clock: Clock,
        sessions: SessionsApi,
        organization: Organization,
        home: PathBuf,
    ) -> Arc<MinibotModule> {
        Arc::new(MinibotModule {
            store,
            clock,
            sessions,
            organization,
            home,
            lock: Mutex::new(()),
            changes: watch::Sender::new(0),
        })
    }
}

impl Module for MinibotModule {
    const ID: ModuleId = "minibot";
    const SCHEMA: &'static str = SCHEMA;

    fn api(api: &mut Registrar<Self>) {
        api.method::<MinibotHomeEnsure, _, _>(|m, ctx, params| async move {
            let app = owner(&ctx, params.app.as_ref())?;
            Ok(m.ensure(app, params).await?)
        });
        api.method::<MinibotProfileUpdate, _, _>(|m, ctx, params| async move {
            let app = owner(&ctx, params.app.as_ref())?;
            Ok(m.update(app, params).await?)
        });
        api.topic::<MinibotProfileTopic>(|m| Arc::new(ProfileTopic(Arc::clone(m))));
    }
}

fn owner(ctx: &CallContext, call_app: Option<&AppId>) -> Result<AppId, MinibotError> {
    let app = ctx.owner(call_app)?;
    if app != MINIBOT_APP {
        return Err(MinibotError::WrongApp(app));
    }
    Ok(app)
}

struct ProfileTopic(Arc<MinibotModule>);

#[async_trait]
impl TopicHandler for ProfileTopic {
    async fn open(
        &self,
        ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let params = topic_params::<MinibotProfileTopic>(params)?;
        let app = owner(&ctx, params.app.as_ref())?;
        let mut changes = self.0.changes.subscribe();
        let revision = *changes.borrow_and_update();
        let first = item(&self.0, revision, app).await?;
        let stream = ProfileStream {
            module: Arc::clone(&self.0),
            app,
            changes,
        };
        Ok((first, Box::new(stream)))
    }
}

struct ProfileStream {
    module: Arc<MinibotModule>,
    app: AppId,
    changes: watch::Receiver<u64>,
}

#[async_trait]
impl TopicStream for ProfileStream {
    async fn next(&mut self) -> Option<TopicStep> {
        self.changes.changed().await.ok()?;
        let revision = *self.changes.borrow_and_update();
        Some(match item(&self.module, revision, self.app).await {
            Ok(item) => TopicStep::Event(item),
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "minibot.topic",
                    subsystem = "minibot",
                    outcome = "error",
                    "the MiniBot profile failed, so the subscription ends: {error}"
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
    module: &MinibotModule,
    revision: u64,
    app: AppId,
) -> Result<TopicItem, BackendError> {
    let profile = module.profile(app).await?;
    let data = serde_json::to_value(profile).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode the MiniBot profile: {error}"),
        )
    })?;
    Ok(TopicItem {
        data: data.into(),
        cursor: revision.to_string(),
    })
}

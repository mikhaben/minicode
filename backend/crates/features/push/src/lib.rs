pub(crate) const SCHEMA: &str = include_str!("schema.sql");
mod decide;
mod sender;
mod tokens;

pub use decide::PushEvent;
pub use sender::{PushDeps, PushService, RowFreshness};

use std::sync::Arc;

use async_trait::async_trait;
use futures::FutureExt;
use futures::future::BoxFuture;
use tokio_util::sync::CancellationToken;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{LimitExceeded, LogCause};
use minicode_protocol::push::{
    PUSH_PHONE_ONLY, PushPhone, PushRegister, PushRegistration, PushStatus, PushStatusResult,
    PushUnregister,
};
use minicode_protocol::{AppId, ClientKind};
use minicode_runtime::backend::meta::load_identity;
use minicode_runtime::{CallContext, Module, ModuleId, Registrar};

const PUSH_TOKEN_BYTES: u64 = 256;

#[async_trait]
pub trait DeviceDirectory: Send + Sync {
    async fn name(&self, device_id: &str) -> Result<Option<String>, BackendError>;
}

pub trait ChangeFeed: Send + Sync {
    fn follow<'a>(
        &'a self,
        changed: &'a (dyn Fn(AppId) + Send + Sync),
        stop: CancellationToken,
    ) -> BoxFuture<'a, ()>;
}

pub struct PushModule {
    service: PushService,
    freshness: Arc<dyn RowFreshness>,
    changes: Arc<dyn ChangeFeed>,
}

impl PushModule {
    pub fn new(
        service: PushService,
        freshness: Arc<dyn RowFreshness>,
        changes: Arc<dyn ChangeFeed>,
    ) -> Arc<PushModule> {
        Arc::new(PushModule {
            service,
            freshness,
            changes,
        })
    }
}

impl Module for PushModule {
    const ID: ModuleId = "push";
    const SCHEMA: &'static str = SCHEMA;

    fn api(api: &mut Registrar<Self>) {
        api.method::<PushRegister, _, _>(|m, ctx, params| async move {
            let (device, app) = phone(&ctx)?;
            check_token(&params.token)?;
            m.service
                .register(device, app, params.token, params.alerts)
                .await?;
            Ok(PushRegistration {})
        });
        api.method::<PushUnregister, _, _>(|m, ctx, _params| async move {
            let (device, _) = phone(&ctx)?;
            m.service.unregister(device).await?;
            Ok(PushRegistration {})
        });
        api.method::<PushStatus, _, _>(|m, ctx, params| async move {
            let app = match (ctx.client.app, params.app) {
                (None, None) => None,
                (_, asked) => Some(ctx.owner(asked.as_ref())?),
            };
            let phones: Vec<PushPhone> = m.service.phones(app).await?;
            Ok(PushStatusResult { phones })
        });
        api.job("sender", |m, ctx, stop| {
            async move {
                match load_identity(&ctx.store, ctx.namespace).await {
                    Ok(identity) => {
                        let freshness = Arc::clone(&m.freshness);
                        m.service
                            .run(identity.environment_id, freshness, stop)
                            .await;
                    }
                    Err(error) => tracing::error!(
                        error_kind = %error.cause(),
                        event = "push.start",
                        subsystem = "push",
                        outcome = "error",
                        "phone alerts can't start without the machine's identity: {error}"
                    ),
                }
            }
            .boxed()
        });
        api.job("nudges", |m, _ctx, stop| {
            async move {
                let service = m.service.clone();
                let nudge = move |app| service.nudge(app);
                m.changes.follow(&nudge, stop).await;
            }
            .boxed()
        });
    }
}

fn phone(ctx: &CallContext) -> Result<(String, AppId), BackendError> {
    match (&ctx.client.device, ctx.client.kind, ctx.client.app) {
        (Some(device), ClientKind::Mobile, Some(app)) => Ok((device.clone(), app)),
        _ => Err(BackendError::new(
            ErrorCode::Forbidden,
            "only a paired phone registers for alerts",
        )
        .with_reason(PUSH_PHONE_ONLY)),
    }
}

fn check_token(token: &str) -> Result<(), BackendError> {
    let actual = u64::try_from(token.len()).unwrap_or(u64::MAX);
    if actual > PUSH_TOKEN_BYTES {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "push_token_bytes",
                limit: PUSH_TOKEN_BYTES,
                actual,
            },
            "The push token is too long:",
        ));
    }
    let inner = token
        .strip_prefix("ExponentPushToken[")
        .or_else(|| token.strip_prefix("ExpoPushToken["))
        .and_then(|rest| rest.strip_suffix(']'));
    let valid = inner.is_some_and(|inner| {
        !inner.is_empty()
            && inner
                .chars()
                .all(|c| c.is_ascii_graphic() && c != '[' && c != ']')
    });
    if valid {
        Ok(())
    } else {
        Err(BackendError::new(
            ErrorCode::BadRequest,
            "the token isn't an Expo push token",
        ))
    }
}

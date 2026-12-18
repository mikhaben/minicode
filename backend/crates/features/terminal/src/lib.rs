pub(crate) mod ledger;
pub mod manager;
pub(crate) mod output;
pub(crate) mod replay;
pub(crate) mod ring;
pub(crate) mod shell;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::Value;

use self::manager::{TerminalDeps, TerminalManager, dimensions};
use self::output::input_refusal;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, EnvMap, GuardConfig};
use minicode_platform::process::LoginEnvironment;
use minicode_protocol::terminals::{
    TerminalCreateParams, TerminalCreated, TerminalKillReason, TerminalKilled, TerminalTopic,
    TerminalsCreate, TerminalsKill, TerminalsResize, TerminalsStatus, TerminalsTopic,
};
use minicode_protocol::{AppId, Method};
use minicode_runtime::paths::PathLifecycle;
use minicode_runtime::receipts::{InFlight, signature};
use minicode_runtime::relay::TopicRelay;
use minicode_runtime::{
    Admitted, BINARY_FEATURE, CallContext, Module, ModuleId, Registrar, TERMINAL_FEATURE,
    TopicHandler, TopicItem, TopicStream, WorkFence, WorkKind, topic_params,
};

pub(crate) const WORK_TERMINAL: WorkKind = WorkKind::new("terminal");

const CAPABILITY: &str = "terminals";

pub struct TerminalsModule {
    manager: TerminalManager,
    available: bool,
    creates: InFlight<TerminalCreated>,
}

impl TerminalsModule {
    pub fn new(manager: TerminalManager, available: bool) -> Arc<TerminalsModule> {
        Arc::new(TerminalsModule {
            manager,
            available,
            creates: InFlight::new(),
        })
    }

    fn admit_create(
        &self,
        command_id: &CommandId,
        params: TerminalCreateParams,
    ) -> Result<Admitted<TerminalCreated>, BackendError> {
        dimensions(params.cols, params.rows)?;
        self.manager.check_open()?;
        let hashed = signature(TerminalsCreate::NAME, &params);
        let manager = self.manager.clone();
        self.creates.admit(command_id, hashed, move || {
            async move { manager.create(params).await }.boxed()
        })
    }
}

impl Module for TerminalsModule {
    const ID: ModuleId = "terminals";

    fn api(api: &mut Registrar<Self>) {
        api.relay_topic::<TerminalTopic>(TopicRelay {
            admit: terminal_features,
            refusal: input_refusal,
        });
        api.capability(CAPABILITY);
        api.command::<TerminalsCreate, _, _>(|m, ctx, command_id, mut params| {
            let admitted = terminal_app(&ctx, params.app).and_then(|app| {
                params.app = app;
                m.admit_create(&command_id, params)
            });
            async move { admitted }
        });
        api.method::<TerminalsResize, _, _>(|m, ctx, params| async move {
            m.manager
                .authorize(&params.terminal_id, terminal_app(&ctx, params.app)?)?;
            m.manager
                .resize(&params.terminal_id, params.cols, params.rows)
                .await
        });
        api.method::<TerminalsKill, _, _>(|m, ctx, params| async move {
            let app = terminal_app(&ctx, params.app)?;
            if m.manager.authorize(&params.terminal_id, app).is_err() {
                return Ok(TerminalKilled {
                    reason: Some(TerminalKillReason::UnknownTerminal),
                });
            }
            Ok(m.manager.kill(&params.terminal_id))
        });
        api.method::<TerminalsStatus, _, _>(|m, ctx, params| async move {
            m.manager
                .authorize(&params.terminal_id, terminal_app(&ctx, params.app)?)?;
            Ok(m.manager.status(&params.terminal_id).await)
        });
        api.watch_topic::<TerminalsTopic, _, _>(|m, ctx, params| async move {
            Ok(m.manager.list(terminal_app(&ctx, params.app)?))
        });
        api.topic::<TerminalTopic>(|m| Arc::new(TerminalHandler(m.manager.clone())));
    }

    fn serves(&self) -> bool {
        self.available
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        self.manager.close().boxed()
    }
}

pub struct TestTerminals {
    manager: TerminalManager,
}

impl TestTerminals {
    pub fn new(guard: GuardConfig, home: PathBuf, env: EnvMap, fence: WorkFence) -> TestTerminals {
        let manager = TerminalManager::new(TerminalDeps {
            guard,
            home,
            login: Arc::new(LoginEnvironment::new(None, true).with_inherited(env)),
            lifecycle: Arc::new(PathLifecycle::new()),
            fence,
        });
        TestTerminals { manager }
    }

    pub async fn create(
        &self,
        params: TerminalCreateParams,
    ) -> Result<TerminalCreated, BackendError> {
        self.manager.create(params).await
    }

    pub fn open(
        &self,
        terminal_id: &str,
        cursor: Option<&str>,
        input_stream: Option<&str>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        self.manager.open(terminal_id, cursor, input_stream)
    }

    pub async fn close(&self) {
        self.manager.close().await;
    }
}

struct TerminalHandler(TerminalManager);

#[async_trait]
impl TopicHandler for TerminalHandler {
    async fn open(
        &self,
        ctx: CallContext,
        params: Value,
        cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let params = topic_params::<TerminalTopic>(params)?;
        terminal_features(&ctx)?;
        self.0
            .authorize(&params.terminal_id, terminal_app(&ctx, params.app)?)?;
        self.0.open(
            &params.terminal_id,
            cursor.as_deref(),
            params.input_stream.as_deref(),
        )
    }
}

fn terminal_app(ctx: &CallContext, app: Option<AppId>) -> Result<Option<AppId>, BackendError> {
    if ctx.client.app.is_none() && app.is_none() {
        Ok(None)
    } else {
        ctx.owner(app.as_ref()).map(Some)
    }
}

fn terminal_features(ctx: &CallContext) -> Result<(), BackendError> {
    if !ctx.client.has_feature(BINARY_FEATURE) {
        return Err(BackendError::new(
            ErrorCode::Unsupported,
            "the terminal topic sends binary frames; say `binary` in hello.features",
        )
        .with_reason("binary_required"));
    }
    if !ctx.client.has_feature(TERMINAL_FEATURE) {
        return Err(BackendError::new(
            ErrorCode::Unsupported,
            format!(
                "the terminal topic sends replay and refusals a client must read; say \
                 `{TERMINAL_FEATURE}` in hello.features"
            ),
        )
        .with_reason("terminal_feature_required"));
    }
    Ok(())
}

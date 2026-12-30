use std::time::Duration;

use serde_json::Value;
use tokio::sync::oneshot;

use super::acp::{self, ModePlan, Selector, SessionConfig};
use super::core_ask::remote_failure;
use super::policy::{enforceable, refused, unenforceable};
use super::session::Shared;
use minicode_harness::api::{HarnessError, TurnConfig};
use minicode_harness::shared::jsonrpc::RpcError;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::lock;
use minicode_protocol::sessions::{FallbackReason, RuntimeMode};

const CONFIG_TIMEOUT: Duration = Duration::from_secs(15);
const SETTING_UNAVAILABLE: &str = "setting_unavailable";

#[derive(Clone, Copy)]
pub(super) enum Choice {
    Model,
    Effort,
    Mode,
}

pub(super) struct Configuring {
    pub(super) choice: Choice,
    pub(super) value: String,
    pub(super) applied: oneshot::Sender<Result<(), RpcError>>,
}

impl Choice {
    fn selector(self, config: &SessionConfig) -> Option<&Selector> {
        match self {
            Choice::Model => config.model.as_ref(),
            Choice::Effort => config.effort.as_ref(),
            Choice::Mode => config.mode.as_ref(),
        }
    }

    fn selector_mut(self, config: &mut SessionConfig) -> Option<&mut Selector> {
        match self {
            Choice::Model => config.model.as_mut(),
            Choice::Effort => config.effort.as_mut(),
            Choice::Mode => config.mode.as_mut(),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Choice::Model => "model",
            Choice::Effort => "thinking level",
            Choice::Mode => "mode",
        }
    }

    fn unavailable(self, value: &str) -> HarnessError {
        let way_out = match self {
            Choice::Effort => "Clear the thinking level to run on agy's own.",
            Choice::Model | Choice::Mode => "Update agy, or start a new chat.",
        };
        HarnessError::Refused(
            BackendError::new(
                ErrorCode::Unsupported,
                format!(
                    "Antigravity offers no {} choice here, so Minicode can't apply {value:?}. Nothing was sent. {way_out}",
                    self.label()
                ),
            )
            .with_reason(SETTING_UNAVAILABLE),
        )
    }

    fn legacy(self) -> Option<(&'static str, &'static str)> {
        match self {
            Choice::Model => Some(("session/set_model", "modelId")),
            Choice::Effort => None,
            Choice::Mode => Some(("session/set_mode", "modeId")),
        }
    }
}

pub(super) async fn apply_config(
    shared: &Shared,
    session: &str,
    config: &TurnConfig,
) -> Result<(), HarnessError> {
    enforceable(&shared.env, shared.app_dir, config.runtime_mode).await?;
    let plan = acp::mode_plan(shared.core().config.mode.as_ref(), config.runtime_mode);
    match plan {
        ModePlan::Keep => {}
        ModePlan::Set(mode) => {
            choose(shared, session, Choice::Mode, &mode).await?;
            admissible(&shared.core().config, config.runtime_mode)?;
        }
        ModePlan::Missing { offered } => return Err(unenforceable(config.runtime_mode, &offered)),
    }
    if let Some(model) = config.model.as_deref() {
        choose(shared, session, Choice::Model, model).await?;
    }
    if let Some(effort) = config.model_settings.get(acp::EFFORT) {
        choose(shared, session, Choice::Effort, effort).await?;
    }
    shared.core().runtime_mode = config.runtime_mode;
    Ok(())
}

pub(super) fn admissible(
    config: &SessionConfig,
    runtime_mode: RuntimeMode,
) -> Result<(), HarnessError> {
    if runtime_mode == RuntimeMode::FullAccess {
        return Ok(());
    }
    match acp::mode_plan(config.mode.as_ref(), runtime_mode) {
        ModePlan::Keep => Ok(()),
        ModePlan::Set(_) => {
            let found = config
                .mode
                .as_ref()
                .map_or("none", |selector| selector.current.as_str());
            let message = if runtime_mode == RuntimeMode::Auto {
                format!(
                    "agy reports mode {found:?} instead of \"auto\". Nothing was sent. Try again, or choose another access mode."
                )
            } else {
                format!(
                    "agy reports mode {found:?}, which doesn't ask before acting. Nothing was sent. Try again, or choose Full access."
                )
            };
            Err(refused(message))
        }
        ModePlan::Missing { offered } => Err(unenforceable(runtime_mode, &offered)),
    }
}

async fn choose(
    shared: &Shared,
    session: &str,
    choice: Choice,
    value: &str,
) -> Result<(), HarnessError> {
    let Some(selector) = choice.selector(&shared.core().config).cloned() else {
        return Err(choice.unavailable(value));
    };
    if acp::is_placeholder(value) {
        return Err(HarnessError::Failed {
            message: format!(
                "Antigravity reported the internal model placeholder {value}. Choose another model and send again."
            ),
        });
    }
    if selector.current == value {
        return Ok(());
    }
    if !selector.choices.iter().any(|known| known.value == value) {
        let message = format!(
            "Antigravity doesn't offer {value:?} here; it offers {}",
            selector
                .choices
                .iter()
                .map(|known| known.value.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
        return Err(match choice {
            Choice::Model => HarnessError::Unavailable {
                message,
                reason: FallbackReason::ModelUnavailable,
            },
            Choice::Effort | Choice::Mode => HarnessError::Failed { message },
        });
    }
    let Some((method, params)) = acp::set_option_call(session, &selector, value, choice.legacy())
    else {
        return Err(choice.unavailable(value));
    };
    configured(shared, method, params, choice, value)
        .await
        .map_err(|error| match error {
            RpcError::Remote {
                code,
                message,
                data,
                ..
            } => remote_failure(code, &message, data.as_deref()),
            other => HarnessError::Protocol {
                message: other.to_string(),
            },
        })
}

async fn configured(
    shared: &Shared,
    method: &str,
    params: Value,
    choice: Choice,
    value: &str,
) -> Result<(), RpcError> {
    let (applied, reply) = oneshot::channel();
    let id = {
        let _core = shared.core();
        let id = shared.rpc.call_in_order(method, params)?;
        let call = Configuring {
            choice,
            value: value.to_owned(),
            applied,
        };
        lock(&shared.configuring).insert(id, call);
        id
    };
    let closed = || RpcError::Closed {
        method: method.to_owned(),
    };
    tokio::select! {
        reply = tokio::time::timeout(CONFIG_TIMEOUT, reply) => match reply {
            Ok(applied) => applied.unwrap_or_else(|_| Err(closed())),
            Err(_) => {
                lock(&shared.configuring).remove(&id);
                Err(RpcError::Timeout {
                    method: method.to_owned(),
                    limit_ms: u64::try_from(CONFIG_TIMEOUT.as_millis()).unwrap_or(u64::MAX),
                })
            }
        },
        () = shared.stop.cancelled() => Err(closed()),
    }
}

pub(super) fn apply_reply(config: &mut SessionConfig, call: &Configuring, reply: &Value) {
    if let Some(known) = call.choice.selector_mut(config) {
        call.value.clone_into(&mut known.current);
    }
    config.absorb(reply);
}

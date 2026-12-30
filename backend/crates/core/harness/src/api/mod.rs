use minicode_kernel::LogCause;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use minicode_kernel::error::BackendError;
use minicode_kernel::{EnvMap, GuardConfig, ProcessIdentity, SessionId};
use minicode_protocol::sessions::{FallbackReason, RequestId, RuntimeMode};

pub mod accounts;
mod admin;
mod auth;
mod catalog;
mod config;
pub use config::OBJECTIVES_REMOVED;
mod control;
mod edit_gate;
pub mod harness_event;
pub mod json_text;
mod mcp;
mod native;
mod services;
mod signal;
mod skills;
pub mod stream_text;
pub mod tool_preview;
mod usage_observation;

pub use admin::{TextModelPick, TextRunSpec, UpdateSource, UpdateSpec};
pub use auth::is_auth_failure;
pub use catalog::{
    CatalogContext, ModelCatalog, ModelInfo, ModelSetting, SettingChoice, SettingKind,
};
pub use config::{
    AttachmentKind, InPlaceFields, Launched, SteerInput, TurnAttachment, TurnConfig, TurnInput,
};
pub use control::{
    ControlOutcome, InputWrite, InteractionReply, PermissionDecision, SessionControl, SteerOutcome,
    UserQuestionReply,
};
pub use edit_gate::{
    CallEnd, DiffHunk, EditGate, EditGateSlot, EditReceipt, GATE_BUDGET, GATE_TIMEOUT_S, GateCall,
    PatchRule, Written,
};
pub use harness_event::{GeneratedImage, HarnessEvent, QuestionDecision};
pub use mcp::{MCP_LIST_LIMIT, McpCall, McpConfig, McpPlace};
pub use native::{
    NativeAction, NativeAdmission, NativeAgentControl, NativeAgentObservation,
    NativeAgentOperation, NativeAgentPolicy, NativeExecutionObservation,
    NativeInteractionObservation, NativeRefusal,
};
pub use services::{
    AccountBinding, AccountEnv, AgentGrant, BeforeDispatch, CLI_ENDPOINT_ENV, CLI_TOKEN_ENV,
    CodeCheck, CodeRefusal, CodeSignIn, GeneratedMediaSink, HistoryContext, HistoryReader,
    MediaSink, NativeAuth, NativeCommand, NativeCommands, PROBE_DISCOVERY, PROBE_REQUEST,
    ProbeSpawn, RestoreState, ResumeAccount, SavedImage, TEXT_RUN_ENV, TextRunRequest,
    TextRunSignal, TextRunner, UsageProbe, apply_grant_env, point_at_place,
};
pub use signal::{HarnessSignal, TurnOutcome};
pub use skills::{SkillRoot, project_skill_roots, user_agents_skill_root, valid_skill_name};
pub use usage_observation::{AccountUsage, UsageIdentity, UsageObservation, UsageObserver};

pub use minicode_protocol::HarnessId;

pub const SIGNAL_CHANNEL_CAPACITY: usize = 1024;

pub const MODEL_CATALOG_ENV: &str = "MINICODE_MODEL_CATALOG";

pub const HOOKS_PROBE_ENV: &str = "MINICODE_HOOKS_PROBE";

pub const VERSION_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleCompactionOwner {
    Unknown,
    Native,
    Host,
}

#[async_trait]
pub trait Harness: Send + Sync + 'static {
    fn descriptor(&self) -> &HarnessDescriptor;
    fn safe_input(&self) -> bool {
        false
    }
    fn steer_requires_receipt(&self) -> bool {
        false
    }
    fn retain_steer(&self) -> bool {
        false
    }
    fn idle_compaction_owner(&self) -> IdleCompactionOwner {
        IdleCompactionOwner::Unknown
    }
    fn rotation_place(
        &self,
        _model: &str,
        provider: minicode_protocol::accounts::AccountProvider,
    ) -> Option<&'static str> {
        let name = match provider {
            minicode_protocol::accounts::AccountProvider::Claude => "claude",
            minicode_protocol::accounts::AccountProvider::Codex => "codex",
            minicode_protocol::accounts::AccountProvider::Opencode => "opencode",
            minicode_protocol::accounts::AccountProvider::Antigravity => "antigravity",
            minicode_protocol::accounts::AccountProvider::Unknown => return None,
        };
        (self.descriptor().account_provider == Some(name)).then_some(crate::admission::NATIVE_PLACE)
    }
    async fn open(&self, req: OpenRequest) -> Result<OpenedSession, HarnessError>;
    async fn catalog(&self, _ctx: CatalogContext) -> Result<ModelCatalog, HarnessError> {
        Err(HarnessError::Unsupported {
            operation: "catalog",
        })
    }
    fn scope_models(
        &self,
        _env: &minicode_kernel::EnvMap,
        _cwd: &std::path::Path,
        _models: &mut Vec<minicode_protocol::sessions::AgentModel>,
    ) {
    }
    fn commands(&self) -> Option<&dyn NativeCommands> {
        None
    }
    fn history(&self) -> Option<&dyn HistoryReader> {
        None
    }
    fn usage(&self) -> Option<&dyn UsageProbe> {
        None
    }
    fn native_auth(&self) -> Option<&dyn NativeAuth> {
        None
    }
    fn text_runner(&self) -> Option<&dyn TextRunner> {
        None
    }
    fn skill_roots(
        &self,
        _project: &Path,
        _folders: &[PathBuf],
        _home: Option<&Path>,
        _env: &EnvMap,
    ) -> Result<Vec<SkillRoot>, BackendError> {
        Ok(Vec::new())
    }

    fn login_slot(&self, _ctx: accounts::SlotContext) -> Option<Box<dyn accounts::LoginSlot>> {
        None
    }

    fn mcp(&self) -> Option<&dyn McpConfig> {
        None
    }

    fn config_files(
        &self,
        _env: &EnvMap,
        _home: Option<&Path>,
        _project: Option<&Path>,
    ) -> Vec<PathBuf> {
        Vec::new()
    }

    fn account_env(&self) -> Option<&dyn AccountEnv> {
        None
    }
}

#[async_trait]
pub trait HarnessSession: Send + Sync {
    async fn submit(&self, input: TurnInput) -> Admission;
    async fn submit_with_stop(&self, input: TurnInput, stop: CancellationToken) -> Admission {
        if stop.is_cancelled() {
            return Admission::rejected_by(HarnessError::Cancelled);
        }
        self.submit(input).await
    }
    async fn steer(&self, _input: SteerInput) -> Result<SteerOutcome, HarnessError> {
        Err(HarnessError::Unsupported { operation: "steer" })
    }
    async fn safe_input(&self, _id: String, _input: SteerInput) -> InputWrite {
        InputWrite::Refused {
            reason: "safe input is unsupported".into(),
        }
    }
    async fn interrupt(&self) -> Result<(), HarnessError>;
    async fn interrupt_work(&self, _run_id: Option<&str>) -> Result<(), HarnessError> {
        self.interrupt().await
    }
    fn validate_answer(
        &self,
        _request: &RequestId,
        _reply: &UserQuestionReply,
    ) -> Result<(), HarnessError> {
        Ok(())
    }
    async fn respond(
        &self,
        request: RequestId,
        reply: InteractionReply,
    ) -> Result<(), HarnessError>;
    async fn control(&self, op: SessionControl) -> Result<ControlOutcome, HarnessError> {
        Err(HarnessError::Unsupported {
            operation: op.name(),
        })
    }
    async fn park(&self) -> ParkReceipt {
        ParkReceipt {
            exit: self.close().await,
            resume: None,
            empty: false,
        }
    }
    async fn close(&self) -> ExitReceipt;
    fn replaces_process(&self, _config: &TurnConfig, _instructions: Option<&str>) -> bool {
        false
    }
    fn native_agents(&self) -> Option<&dyn NativeAgentControl> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessDescriptor {
    pub id: HarnessId,
    pub display_name: String,
    pub binary: BinarySpec,
    pub models: ModelRules,
    pub account_provider: Option<&'static str>,
    pub account_folder: Option<AccountFolder>,
    pub login_place: Option<&'static str>,
    pub capabilities: Capabilities,
    pub access_fallbacks: Vec<(RuntimeMode, RuntimeMode)>,
    pub in_place: InPlaceFields,
    pub text_runs: Option<TextRunSpec>,
    pub update: Option<UpdateSpec>,
    pub native_agents: NativeAgentPolicy,
}

impl From<&HarnessDescriptor> for minicode_protocol::backend::HarnessInfo {
    fn from(descriptor: &HarnessDescriptor) -> Self {
        use minicode_protocol::backend::{AccessFallback, HarnessCapabilities, HarnessInPlace};
        let capabilities = &descriptor.capabilities;
        let in_place = &descriptor.in_place;
        minicode_protocol::backend::HarnessInfo {
            id: descriptor.id,
            display_name: descriptor.display_name.clone(),
            access_modes: capabilities.access_modes.clone(),
            access_fallbacks: descriptor
                .access_fallbacks
                .iter()
                .map(|&(from, to)| AccessFallback { from, to })
                .collect(),
            capabilities: HarnessCapabilities {
                steer: capabilities.steer,
                compact: capabilities.compact,
                rewind: capabilities.rewind,
                native_commands: capabilities.native_commands,
                raw_slash_commands: capabilities.raw_slash_commands,
                rewind_by_turn_id: capabilities.rewind_by_turn_id,
                user_hooks: capabilities.user_hooks,
                builtin_subagents: capabilities.builtin_subagents,
            },
            in_place: HarnessInPlace {
                model: in_place.model,
                model_settings: in_place.model_settings,
                runtime_mode: in_place.runtime_mode,
                instructions: in_place.instructions,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    pub steer: bool,
    pub compact: bool,
    pub access_modes: Vec<RuntimeMode>,
    pub rewind: bool,
    pub native_commands: bool,
    pub raw_slash_commands: bool,
    pub rewind_by_turn_id: bool,
    pub user_hooks: bool,
    pub builtin_subagents: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinarySpec {
    pub name: &'static str,
    pub also: &'static [&'static str],
    pub version_names_itself: bool,
    pub markers: &'static [&'static str],
    pub package_names: &'static [&'static str],
    pub help_markers: &'static [&'static str],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundledModel {
    pub id: &'static str,
    pub name: &'static str,
    pub native_id: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelAlias {
    pub slug: &'static str,
    pub name: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModelRules {
    pub bundled: &'static [BundledModel],
    pub default_id: &'static str,
    pub preferred_natives: &'static [&'static str],
    pub default_first_discovered: bool,
    pub aliases: &'static [ModelAlias],
    pub native_prefix: Option<&'static str>,
    pub keep_unknown_versions: bool,
    pub single_unversioned_fallback: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountFolder {
    pub env: &'static str,
    pub default_rel: &'static str,
    pub first_of_list: bool,
    pub place_env: &'static [&'static str],
    pub markers: &'static [&'static str],
}

impl AccountFolder {
    pub fn named_by(&self, raw: &str, home: &Path) -> Option<PathBuf> {
        let raw = if self.first_of_list {
            raw.split(',').next().unwrap_or_default()
        } else {
            raw
        };
        let raw = raw.trim();
        if raw == "~" {
            return Some(home.to_owned());
        }
        if let Some(rest) = raw.strip_prefix("~/") {
            return Some(home.join(rest));
        }
        let path = Path::new(raw);
        (!raw.is_empty() && path.is_absolute()).then(|| path.to_owned())
    }

    pub fn named(&self, env: &EnvMap, home: &Path) -> Option<PathBuf> {
        let raw = env.0.get(std::ffi::OsStr::new(self.env))?.to_str()?;
        self.named_by(raw, home)
    }

    pub fn resolve(&self, env: &EnvMap, home: &Path) -> PathBuf {
        self.named(env, home)
            .unwrap_or_else(|| home.join(self.default_rel))
    }
}

#[derive(Clone, Default)]
pub struct HarnessRegistry {
    harnesses: Arc<BTreeMap<HarnessId, Arc<dyn Harness>>>,
}

impl std::fmt::Debug for HarnessRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.harnesses.keys()).finish()
    }
}

impl HarnessRegistry {
    pub fn new(harnesses: impl IntoIterator<Item = Arc<dyn Harness>>) -> HarnessRegistry {
        HarnessRegistry {
            harnesses: Arc::new(
                harnesses
                    .into_iter()
                    .map(|harness| (harness.descriptor().id, harness))
                    .collect(),
            ),
        }
    }

    pub fn get(&self, id: HarnessId) -> Option<&HarnessDescriptor> {
        self.harnesses.get(&id).map(|harness| harness.descriptor())
    }

    pub fn iter(&self) -> impl Iterator<Item = &HarnessDescriptor> {
        self.harnesses.values().map(|harness| harness.descriptor())
    }

    pub fn for_account_provider(&self, provider: &str) -> Option<&Arc<dyn Harness>> {
        self.harnesses
            .values()
            .find(|harness| harness.descriptor().account_provider == Some(provider))
    }

    pub fn for_login_place(&self, place: &str) -> Option<&Arc<dyn Harness>> {
        self.harnesses
            .values()
            .find(|harness| harness.descriptor().login_place == Some(place))
    }
}

#[derive(Debug, Clone)]
pub struct OpenRequest {
    pub cwd: PathBuf,
    pub binary: PathBuf,
    pub env: EnvMap,
    pub config: TurnConfig,
    pub instructions: Option<String>,
    pub objectives_delivered: Option<String>,
    pub account: Option<AccountBinding>,
    pub grant: Option<AgentGrant>,
    pub resume: Option<ResumeRef>,
    pub fork_from: Option<ResumeRef>,
    pub resume_empty: bool,
    pub new_session_id: Option<String>,
    pub resume_required: bool,
    pub restore: Option<RestoreState>,
    pub media: MediaSink,
    pub edits: EditGateSlot,
    pub user_hooks: bool,
    pub disable_builtin_subagents: bool,
    pub session_id: SessionId,
    pub terminate: CancellationToken,
    pub guard: GuardConfig,
    pub state_dir: PathBuf,
    pub reconnect_delay: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Continuity {
    Resumed,
    Fresh { reason: FreshReason },
    FirstStart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreshReason {
    ConversationMissing,
    OtherConversation,
    ResumeFailed,
}

pub struct OpenedSession {
    pub session: Arc<dyn HarnessSession>,
    pub signals: mpsc::Receiver<HarnessSignal>,
    pub process: Option<ProcessIdentity>,
    pub continuity: Continuity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Accepted,
    Rejected {
        reason: String,
        cause: Option<HarnessError>,
    },
    Unknown {
        reason: String,
    },
}

impl Admission {
    pub fn rejected(reason: impl Into<String>) -> Admission {
        Admission::Rejected {
            reason: reason.into(),
            cause: None,
        }
    }

    pub fn rejected_by(cause: HarnessError) -> Admission {
        Admission::Rejected {
            reason: cause.to_string(),
            cause: Some(cause),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HarnessError {
    #[error("could not start the harness: {message}")]
    Spawn { message: String },
    #[error("could not start the harness: {message}")]
    StartTimedOut { message: String },
    #[error("harness protocol error: {message}")]
    Protocol { message: String },
    #[error("the harness session is closed")]
    Closed,
    #[error("{operation} is not supported by this harness")]
    Unsupported { operation: &'static str },
    #[error("the harness hit a limit: {0}")]
    LimitExceeded(minicode_kernel::LimitExceeded),
    #[error("{what} did not finish within {} s", .after.as_secs())]
    TimedOut { what: &'static str, after: Duration },
    #[error("cancelled")]
    Cancelled,
    #[error("{message}")]
    Failed { message: String },
    #[error("version {found} is not supported; this needs {supported}")]
    VersionUnsupported { found: String, supported: String },
    #[error("{hint}")]
    NotAuthenticated { hint: String },
    #[error("{message}")]
    ConversationLost { message: String },
    #[error("{message}")]
    Unavailable {
        message: String,
        reason: FallbackReason,
    },
    #[error("{message}")]
    Unanswered { message: String },
    #[error(transparent)]
    Refused(BackendError),
}

impl LogCause for HarnessError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            HarnessError::Refused(error) => error.cause(),
            HarnessError::LimitExceeded(limit) => limit.cause(),
            HarnessError::Unsupported { operation } => {
                format!("harness.Unsupported.{operation}").into()
            }
            other => minicode_kernel::cause::variant("harness", other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitReceipt {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

impl From<minicode_platform::process::ExitInfo> for ExitReceipt {
    fn from(exit: minicode_platform::process::ExitInfo) -> Self {
        Self {
            code: exit.code,
            signal: exit.signal,
        }
    }
}

pub fn turn_metrics(
    input: u64,
    output: u64,
    read: u64,
    write: u64,
    cache_reported: bool,
) -> Option<minicode_protocol::sessions::TurnMetrics> {
    let cacheable = input + read + write;
    if input == 0 && output == 0 && cacheable == 0 {
        return None;
    }
    let nonzero = |count| (count > 0).then_some(count);
    Some(minicode_protocol::sessions::TurnMetrics {
        input_tokens: nonzero(input),
        output_tokens: nonzero(output),
        cache_read_tokens: nonzero(read),
        cache_write_tokens: nonzero(write),
        cache_hit_percent: (cache_reported && cacheable > 0)
            .then(|| read as f64 / cacheable as f64 * 100.0),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParkReceipt {
    pub exit: ExitReceipt,
    pub resume: Option<ResumeRef>,
    pub empty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResumeRef(pub String);

#[cfg(test)]
mod default_bodies {
    use super::*;

    struct Bare;

    #[async_trait]
    impl HarnessSession for Bare {
        async fn submit(&self, _input: TurnInput) -> Admission {
            Admission::Accepted
        }
        async fn interrupt(&self) -> Result<(), HarnessError> {
            Ok(())
        }
        async fn respond(
            &self,
            _request: RequestId,
            _reply: InteractionReply,
        ) -> Result<(), HarnessError> {
            Ok(())
        }
        async fn close(&self) -> ExitReceipt {
            ExitReceipt {
                code: Some(0),
                signal: None,
            }
        }
    }

    #[tokio::test]
    async fn steer_and_controls_default_to_unsupported_naming_the_operation() {
        let steer = SteerInput {
            text: "more".into(),
            attachments: Vec::new(),
        };
        assert_eq!(
            Bare.steer(steer).await,
            Err(HarnessError::Unsupported { operation: "steer" })
        );
        let compact = SessionControl::Compact {
            config: TurnConfig::default(),
            instructions: None,
            objectives: None,
        };
        let rewind = SessionControl::Rewind {
            provider_turn_id: None,
        };
        let keep = SessionControl::KeepQuestionOpen {
            request_id: RequestId("q1".into()),
        };
        for (op, name) in [
            (compact, "compact"),
            (rewind, "rewind"),
            (keep, "keep_question_open"),
        ] {
            assert_eq!(
                Bare.control(op).await,
                Err(HarnessError::Unsupported { operation: name })
            );
        }
    }

    #[test]
    fn a_limit_error_ends_with_the_limit() {
        let error = HarnessError::LimitExceeded(minicode_kernel::LimitExceeded {
            name: "harness_line_bytes",
            limit: 16,
            actual: 17,
        });
        assert!(
            error
                .to_string()
                .ends_with("harness_line_bytes=16, asked for 17"),
            "{error}"
        );
    }
}

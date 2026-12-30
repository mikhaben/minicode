use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::future::BoxFuture;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{CatalogContext, HarnessError, HarnessEvent};
use minicode_kernel::error::BackendError;
use minicode_kernel::{EnvMap, GuardConfig, SessionId};
use minicode_protocol::sessions::TasksBlock;

#[async_trait]
pub trait NativeCommands: Send + Sync {
    async fn discover(&self, ctx: CatalogContext) -> Result<Vec<NativeCommand>, HarnessError>;

    fn replaces_file_skills(&self) -> bool {
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeCommand {
    pub name: String,
    pub description: Option<String>,
    pub hint: Option<String>,
}

#[async_trait]
pub trait TextRunner: Send + Sync {
    async fn run(
        &self,
        req: TextRunRequest,
        signals: mpsc::Sender<TextRunSignal>,
    ) -> Result<String, HarnessError>;
}

pub const TEXT_RUN_ENV: &str = "MINICODE_TEXT_RUN";

#[derive(Debug, Clone)]
pub struct TextRunRequest {
    pub cwd: PathBuf,
    pub binary: PathBuf,
    pub env: EnvMap,
    pub prompt: String,
    pub model: Option<String>,
    pub settings: BTreeMap<String, String>,
    pub thread: Option<String>,
    pub ephemeral: bool,
    pub timeout: Duration,
    pub cancel: CancellationToken,
    pub guard: GuardConfig,
    pub state_dir: PathBuf,
    pub account: Option<AccountBinding>,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(
    clippy::large_enum_variant,
    reason = "almost every signal is an `Event`; boxing it would allocate per event to shrink the one thread"
)]
pub enum TextRunSignal {
    Event(HarnessEvent),
    Thread(String),
}

#[async_trait]
pub trait HistoryReader: Send + Sync {
    async fn shell_commands(
        &self,
        ctx: HistoryContext,
        provider_session: &str,
        tool_ids: &[String],
    ) -> Result<BTreeMap<String, String>, HarnessError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryContext {
    pub root: PathBuf,
}

#[async_trait]
pub trait UsageProbe: Send + Sync {
    async fn read_rate_limits(&self, spawn: ProbeSpawn) -> Result<Value, HarnessError>;

    async fn consume_reset_credit(
        &self,
        spawn: ProbeSpawn,
        params: Value,
        before_dispatch: BeforeDispatch,
    ) -> Result<Value, HarnessError>;
}

#[async_trait]
pub trait NativeAuth: Send + Sync {
    async fn start_code_sign_in(&self, spawn: ProbeSpawn) -> Result<CodeSignIn, HarnessError>;

    fn private_home_env(&self, env: &EnvMap, home: &Path) -> EnvMap;

    fn private_home_login(&self, home: &Path) -> PathBuf;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeRefusal {
    Malformed,
    StateMismatch,
}

pub type CodeCheck = Box<dyn Fn(&str) -> Result<String, CodeRefusal> + Send + Sync>;

pub struct CodeSignIn {
    pub url: String,
    pub check: CodeCheck,
    pub code: tokio::sync::oneshot::Sender<String>,
    pub finished: BoxFuture<'static, Result<(), HarnessError>>,
}

pub type BeforeDispatch = Box<dyn FnOnce() -> BoxFuture<'static, Result<(), BackendError>> + Send>;

pub struct ProbeSpawn {
    pub binary: PathBuf,
    pub env: EnvMap,
    pub cwd: PathBuf,
    pub guard: GuardConfig,
    pub cancel: CancellationToken,
    pub discovery: Duration,
    pub request: Duration,
}

pub const PROBE_DISCOVERY: Duration = Duration::from_secs(15);
pub const PROBE_REQUEST: Duration = Duration::from_secs(12);

impl fmt::Debug for ProbeSpawn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProbeSpawn")
            .field("binary", &self.binary)
            .field("env", &self.env.0.keys().collect::<Vec<_>>())
            .field("cwd", &self.cwd)
            .field("guard", &self.guard)
            .field("discovery", &self.discovery)
            .field("request", &self.request)
            .finish_non_exhaustive()
    }
}

#[async_trait]
pub trait GeneratedMediaSink: Send + Sync + fmt::Debug {
    async fn save_image(
        &self,
        session_id: &SessionId,
        data: &str,
        name: &str,
    ) -> Result<SavedImage, String>;

    async fn save_image_bytes(
        &self,
        session_id: &SessionId,
        bytes: Vec<u8>,
        name: &str,
    ) -> Result<SavedImage, String> {
        let encoded = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes);
        self.save_image(session_id, &encoded, name).await
    }

    async fn discard(&self, session_id: &SessionId, blob_ids: &[String]);
}

pub type MediaSink = Option<Arc<dyn GeneratedMediaSink>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedImage {
    pub blob_id: String,
    pub mime_type: &'static str,
    pub size: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct AccountBinding {
    pub usage: Option<super::UsageObservation>,
    pub account_id: Option<String>,
    pub place_id: String,
    pub folder: Option<PathBuf>,
    pub oauth_token: Option<String>,
    pub resume: Option<ResumeAccount>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeAccount {
    pub id: String,
    pub generation: String,
}

impl fmt::Debug for AccountBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountBinding")
            .field("place_id", &self.place_id)
            .field("folder", &self.folder)
            .field(
                "oauth_token",
                &self.oauth_token.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

pub trait AccountEnv: Send + Sync {
    fn apply(&self, binding: Option<&AccountBinding>, env: &mut EnvMap);
}

pub fn point_at_place(env: &mut EnvMap, folder: &Path, variables: &[&str], foreign: &[&str]) {
    for key in variables {
        env.0.insert(key.into(), folder.as_os_str().to_owned());
    }
    for key in foreign {
        env.0.remove(OsStr::new(key));
    }
}

pub const CLI_ENDPOINT_ENV: &str = "MINICODE_CLI_ENDPOINT";
pub const CLI_TOKEN_ENV: &str = "MINICODE_CLI_TOKEN";

pub fn apply_grant_env(env: &mut EnvMap, grant: &AgentGrant) {
    let mut path = grant.bin_dir.clone().into_os_string();
    if let Some(rest) = env
        .0
        .get(OsStr::new("PATH"))
        .filter(|rest| !rest.is_empty())
    {
        path.push(":");
        path.push(rest);
    }
    env.0.insert("PATH".into(), path);
    env.0
        .insert(CLI_ENDPOINT_ENV.into(), grant.endpoint.clone().into());
    env.0
        .insert(CLI_TOKEN_ENV.into(), grant.token.clone().into());
}

#[derive(Clone, PartialEq, Eq)]
pub struct AgentGrant {
    pub endpoint: String,
    pub token: String,
    pub bin_dir: PathBuf,
}

impl fmt::Debug for AgentGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentGrant")
            .field("endpoint", &self.endpoint)
            .field("token", &"<redacted>")
            .field("bin_dir", &self.bin_dir)
            .finish()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoreState {
    pub task_lists: Vec<TasksBlock>,
}

#[cfg(test)]
mod grant_tests {
    use super::*;

    fn grant() -> AgentGrant {
        AgentGrant {
            endpoint: "/data/server/host.sock".into(),
            token: "grant-token".into(),
            bin_dir: PathBuf::from("/data/runtime/bin"),
        }
    }

    fn var<'a>(env: &'a EnvMap, key: &str) -> Option<&'a str> {
        env.0.get(OsStr::new(key)).and_then(|value| value.to_str())
    }

    #[test]
    fn the_grant_puts_the_cli_first_on_path_with_its_endpoint_and_token() {
        let mut env = EnvMap::default();
        env.0.insert("PATH".into(), "/usr/bin:/bin".into());
        apply_grant_env(&mut env, &grant());
        assert_eq!(var(&env, "PATH"), Some("/data/runtime/bin:/usr/bin:/bin"));
        assert_eq!(var(&env, CLI_ENDPOINT_ENV), Some("/data/server/host.sock"));
        assert_eq!(var(&env, CLI_TOKEN_ENV), Some("grant-token"));
        for empty in [None, Some("")] {
            let mut env = EnvMap::default();
            if let Some(path) = empty {
                env.0.insert("PATH".into(), path.into());
            }
            apply_grant_env(&mut env, &grant());
            assert_eq!(var(&env, "PATH"), Some("/data/runtime/bin"), "{empty:?}");
        }
    }

    #[test]
    fn a_grant_prints_no_token() {
        let printed = format!("{:?}", grant());
        assert!(!printed.contains("grant-token"), "{printed}");
    }
}

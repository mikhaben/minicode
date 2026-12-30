use async_trait::async_trait;

use std::path::{Path, PathBuf};
use std::time::Duration;

use minicode_harness::api::accounts::{LoginSlot, SlotContext};
use minicode_harness::api::{
    AccountFolder, BinarySpec, Capabilities, CatalogContext, Harness, HarnessDescriptor,
    HarnessError, HarnessId, IdleCompactionOwner, InPlaceFields, McpConfig, ModelCatalog,
    ModelRules, NativeAgentPolicy, NativeAuth, NativeCommands, OpenRequest, OpenedSession,
    SkillRoot, TextModelPick, TextRunSpec, TextRunner, UpdateSource, UpdateSpec, UsageProbe,
};
use minicode_kernel::EnvMap;
use minicode_kernel::error::BackendError;
use minicode_protocol::sessions::RuntimeMode;

mod acp;
mod auth;
mod catalog;
mod commands;
mod core;
mod core_ask;
mod discovery;
mod elicitation;
mod gates;
mod images;
mod managed;
mod policy;
mod prompt;
mod quota;
mod session;
mod session_config;
mod session_parts;
mod slot;
mod text;
mod usage;

pub use managed::data_folder;

pub const ID: HarnessId = HarnessId::new("antigravity");

pub(super) const ACCOUNT_FOLDER: AccountFolder = AccountFolder {
    env: "ANTIGRAVITY_APP_DATA_DIR",
    default_rel: ".gemini/antigravity-cli",
    first_of_list: false,
    place_env: &[],
    markers: &["antigravity-oauth-token", "settings.json"],
};

const TEXT_RUN_TIMEOUT: Duration = Duration::from_secs(45);
const TEXT_RUN_MODEL: &str = "gemini-4-hydrogen";

const RELEASES_URL: &str = "https://antigravity.google/api/releases.json";
const RELEASE_PRODUCT: &str = "cli";
const UPDATE_ARGS: [&str; 1] = ["update"];

const BINARY: BinarySpec = BinarySpec {
    name: "agy",
    also: &[],
    version_names_itself: false,
    markers: &[],
    package_names: &[],
    help_markers: &[],
};

const MODELS: ModelRules = ModelRules {
    bundled: &[],
    default_id: "",
    preferred_natives: &[],
    default_first_discovered: true,
    aliases: &[],
    native_prefix: None,
    keep_unknown_versions: false,
    single_unversioned_fallback: true,
};

pub fn harness() -> Box<dyn Harness> {
    let last_commands = commands::LastCommands::default();
    Box::new(AntigravityHarness {
        usage: usage::AntigravityUsage::default(),
        poisoned: session_parts::PoisonedConversations::default(),
        commands: commands::AntigravityCommands::new(last_commands.clone()),
        last_commands,
        descriptor: HarnessDescriptor {
            id: ID,
            display_name: "Antigravity".into(),
            binary: BINARY,
            models: MODELS,
            account_provider: Some("antigravity"),
            account_folder: Some(ACCOUNT_FOLDER),
            login_place: None,
            capabilities: Capabilities {
                steer: true,
                compact: true,
                access_modes: vec![
                    RuntimeMode::Supervised,
                    RuntimeMode::AutoAcceptEdits,
                    RuntimeMode::Auto,
                    RuntimeMode::FullAccess,
                ],
                rewind: false,
                native_commands: true,
                raw_slash_commands: false,
                rewind_by_turn_id: false,
                user_hooks: false,
                builtin_subagents: false,
            },
            access_fallbacks: Vec::new(),
            in_place: InPlaceFields {
                model: true,
                model_settings: true,
                runtime_mode: true,
                instructions: false,
            },
            text_runs: Some(TextRunSpec {
                timeout: TEXT_RUN_TIMEOUT,
                threads: false,
                default_model: Some(TEXT_RUN_MODEL.into()),
                borrowable: true,
                model_pick: Some(TextModelPick {
                    hints: &["hydrogen", "flash-lite", "flash"],
                    native_needs_slash: false,
                }),
            }),
            update: Some(UpdateSpec {
                source: UpdateSource::ReleaseFeed {
                    url: RELEASES_URL.into(),
                    product: RELEASE_PRODUCT.into(),
                },
                args: UPDATE_ARGS.map(String::from).to_vec(),
            }),
            native_agents: NativeAgentPolicy::default(),
        },
    })
}

struct AntigravityHarness {
    descriptor: HarnessDescriptor,
    usage: usage::AntigravityUsage,
    poisoned: session_parts::PoisonedConversations,
    commands: commands::AntigravityCommands,
    last_commands: commands::LastCommands,
}

#[async_trait]
impl Harness for AntigravityHarness {
    fn descriptor(&self) -> &HarnessDescriptor {
        &self.descriptor
    }

    fn idle_compaction_owner(&self) -> IdleCompactionOwner {
        IdleCompactionOwner::Host
    }

    async fn open(&self, req: OpenRequest) -> Result<OpenedSession, HarnessError> {
        session::open(req, self.poisoned.clone(), self.last_commands.clone()).await
    }

    async fn catalog(&self, ctx: CatalogContext) -> Result<ModelCatalog, HarnessError> {
        catalog::discover(ctx).await
    }

    fn usage(&self) -> Option<&dyn UsageProbe> {
        Some(&self.usage)
    }

    fn skill_roots(
        &self,
        _project: &Path,
        folders: &[PathBuf],
        home: Option<&Path>,
        _env: &EnvMap,
    ) -> Result<Vec<SkillRoot>, BackendError> {
        Ok(discovery::skill_roots(folders, home))
    }

    fn mcp(&self) -> Option<&dyn McpConfig> {
        Some(&discovery::AntigravityMcp)
    }

    fn native_auth(&self) -> Option<&dyn NativeAuth> {
        Some(&auth::AntigravityAuth)
    }

    fn text_runner(&self) -> Option<&dyn TextRunner> {
        Some(&text::AntigravityText)
    }

    fn commands(&self) -> Option<&dyn NativeCommands> {
        Some(&self.commands)
    }

    fn login_slot(&self, ctx: SlotContext) -> Option<Box<dyn LoginSlot>> {
        Some(Box::new(slot::AntigravitySlot::new(ctx)))
    }
}

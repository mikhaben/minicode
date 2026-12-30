use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;

use minicode_harness::api::NativeAgentPolicy;
use minicode_harness::api::accounts::{LoginSlot, SlotContext};
use minicode_harness::api::{AccountFolder, BinarySpec, BundledModel, ModelRules, TextModelPick};
use minicode_harness::api::{
    Capabilities, CatalogContext, Harness, HarnessDescriptor, HarnessError, HarnessId,
    InPlaceFields, ModelCatalog, NativeCommands, OpenRequest, OpenedSession, TextRunSpec,
    TextRunner, UpdateSource, UpdateSpec, apply_grant_env,
};
use minicode_harness::api::{SkillRoot, project_skill_roots, user_agents_skill_root};
use minicode_kernel::EnvMap;
use minicode_kernel::error::BackendError;
use minicode_protocol::context::SkillScope;
use minicode_protocol::sessions::{NativeControlProfile, RuntimeMode};

mod catalog;
mod core;
mod extension;
mod gates;
mod glob;
mod protocol;
mod rpc;
mod scope;
mod session;
mod slot;
mod steering;
mod subagents;
mod text;
mod tools;

const INIT_TIMEOUT: Duration = Duration::from_secs(45);
const TEXT_INIT_TIMEOUT: Duration = Duration::from_secs(15);
const STATS_TIMEOUT: Duration = Duration::from_secs(4);
const COMPACT_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const ABORT_TIMEOUT: Duration = Duration::from_secs(5);
const PROMPT_ACK_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(45);
const TEXT_RUN_TIMEOUT: Duration = Duration::from_secs(45);

const NPM_PACKAGE: &str = "@earendil-works/pi-coding-agent";
const UPDATE_ARGS: [&str; 2] = ["update", "--self"];

pub const ID: HarnessId = HarnessId::new("pi");

const PI_MARKERS: [&str; 4] = [
    "pi-coding-agent",
    "@earendil-works/pi",
    "@mariozechner/pi-coding-agent",
    "pi_coding_agent",
];

const PI_HELP: [&str; 2] = ["--mode", "rpc"];

const BINARY: BinarySpec = BinarySpec {
    name: "pi",
    also: &["pi-coding-agent"],
    version_names_itself: false,
    markers: &PI_MARKERS,
    package_names: &[
        "@earendil-works/pi-coding-agent",
        "@mariozechner/pi-coding-agent",
    ],
    help_markers: &PI_HELP,
};

const MODELS: ModelRules = ModelRules {
    bundled: &[BundledModel {
        id: "pi:default",
        name: "Default",
        native_id: Some(""),
    }],
    default_id: "pi:default",
    preferred_natives: &[],
    default_first_discovered: false,
    aliases: &[],
    native_prefix: None,
    keep_unknown_versions: false,
    single_unversioned_fallback: true,
};

const ACCOUNT_FOLDER: AccountFolder = AccountFolder {
    env: "PI_CODING_AGENT_DIR",
    default_rel: ".pi/agent",
    first_of_list: false,
    place_env: &[],
    markers: &["auth.json", "settings.json"],
};

pub fn harness() -> Box<dyn Harness> {
    Box::new(PiHarness {
        descriptor: HarnessDescriptor {
            id: ID,
            display_name: "Pi".into(),
            binary: BINARY,
            models: MODELS,
            account_provider: None,
            account_folder: Some(ACCOUNT_FOLDER),
            login_place: Some("@pi"),
            capabilities: Capabilities {
                steer: true,
                compact: true,
                access_modes: vec![
                    RuntimeMode::Supervised,
                    RuntimeMode::AutoAcceptEdits,
                    RuntimeMode::FullAccess,
                ],
                rewind: true,
                native_commands: true,
                raw_slash_commands: false,
                rewind_by_turn_id: false,
                user_hooks: false,
                builtin_subagents: false,
            },
            access_fallbacks: vec![(RuntimeMode::Auto, RuntimeMode::Supervised)],
            in_place: InPlaceFields {
                model: true,
                model_settings: true,
                runtime_mode: false,
                instructions: false,
            },
            text_runs: Some(TextRunSpec {
                timeout: TEXT_RUN_TIMEOUT,
                threads: false,
                default_model: None,
                borrowable: false,
                model_pick: Some(TextModelPick {
                    hints: &["haiku", "mini", "flash", "nano", "lite", "luna"],
                    native_needs_slash: true,
                }),
            }),
            update: Some(UpdateSpec {
                source: UpdateSource::Npm {
                    package: NPM_PACKAGE.into(),
                },
                args: UPDATE_ARGS.map(String::from).to_vec(),
            }),
            native_agents: NativeAgentPolicy {
                profiles: &[NativeControlProfile::StopOnly],
                reporter: minicode_protocol::sessions::NativeReporter::Harness,
            },
        },
    })
}

struct PiHarness {
    descriptor: HarnessDescriptor,
}

#[async_trait]
impl Harness for PiHarness {
    fn retain_steer(&self) -> bool {
        true
    }

    fn idle_compaction_owner(&self) -> minicode_harness::api::IdleCompactionOwner {
        minicode_harness::api::IdleCompactionOwner::Host
    }

    fn rotation_place(
        &self,
        model: &str,
        provider: minicode_protocol::accounts::AccountProvider,
    ) -> Option<&'static str> {
        let (model_provider, _) = protocol::model_ref(model.strip_prefix("pi:").unwrap_or(model))?;
        let matched = matches!(
            (provider, model_provider),
            (
                minicode_protocol::accounts::AccountProvider::Claude,
                "anthropic"
            ) | (
                minicode_protocol::accounts::AccountProvider::Codex,
                "openai-codex"
            )
        );
        matched.then_some("@pi")
    }

    fn descriptor(&self) -> &HarnessDescriptor {
        &self.descriptor
    }

    fn login_slot(&self, ctx: SlotContext) -> Option<Box<dyn LoginSlot>> {
        slot::PiSlot::new(ctx).map(|slot| Box::new(slot) as Box<dyn LoginSlot>)
    }

    fn skill_roots(
        &self,
        _project: &Path,
        folders: &[PathBuf],
        home: Option<&Path>,
        env: &EnvMap,
    ) -> Result<Vec<SkillRoot>, BackendError> {
        let mut roots = project_skill_roots(&folders[..folders.len().min(1)], ".pi/skills");
        roots.extend(project_skill_roots(folders, ".agents/skills"));
        if let (Some(home), Some(folder)) = (home, self.descriptor.account_folder) {
            roots.push(SkillRoot::new(
                folder.resolve(env, home).join("skills"),
                SkillScope::User,
            ));
        }
        if let Some(home) = home {
            roots.push(user_agents_skill_root(home));
        }
        Ok(roots)
    }

    async fn open(&self, req: OpenRequest) -> Result<OpenedSession, HarnessError> {
        let mut env = req.env;
        env.0.remove(OsStr::new(extension::MODE_ENV));
        if let Some(grant) = &req.grant {
            apply_grant_env(&mut env, grant);
        }
        let spawner = session::Spawner {
            cwd: req.cwd,
            binary: req.binary,
            env,
            guard: req.guard,
            state_dir: req.state_dir,
            isolated: false,
            in_place: self.descriptor.in_place,
            edits: req.edits.clone(),
        };
        let opening = session::Opening {
            objectives_delivered: req.objectives_delivered.as_deref(),
            terminate: &req.terminate,
            launched: session::Launched {
                config: req.config,
                instructions: req.instructions,
            },
            resume: req.resume.as_ref().map(|resume| resume.0.as_str()),
            resume_empty: req.resume_empty,
            resume_required: req.resume_required,
        };
        session::open(spawner, opening).await.map(Into::into)
    }

    async fn catalog(&self, ctx: CatalogContext) -> Result<ModelCatalog, HarnessError> {
        catalog::discover(ctx).await
    }

    fn scope_models(
        &self,
        env: &minicode_kernel::EnvMap,
        cwd: &std::path::Path,
        models: &mut Vec<minicode_protocol::sessions::AgentModel>,
    ) {
        scope::scope_list(env, cwd, models);
    }

    fn commands(&self) -> Option<&dyn NativeCommands> {
        Some(&catalog::PiSkills)
    }

    fn text_runner(&self) -> Option<&dyn TextRunner> {
        Some(&text::PiText)
    }
}

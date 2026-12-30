use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;

use minicode_harness::api::McpConfig;
use minicode_harness::api::NativeAgentPolicy;
use minicode_harness::api::{BinarySpec, BundledModel, ModelRules};
use minicode_harness::api::{
    Capabilities, CatalogContext, Harness, HarnessDescriptor, HarnessError, HarnessId,
    InPlaceFields, ModelCatalog, OpenRequest, OpenedSession, TextRunSpec, TextRunner, UpdateSource,
    UpdateSpec,
};
use minicode_harness::api::{SkillRoot, project_skill_roots, user_agents_skill_root};
use minicode_kernel::EnvMap;
use minicode_kernel::error::BackendError;
use minicode_protocol::context::SkillScope;
use minicode_protocol::sessions::{NativeControlProfile, RuntimeMode};

mod api;
mod background;
mod catalog;
mod config;
pub mod credentials;
mod events;
mod gates;
mod mcp;
mod permissions;
mod protocol;
mod questions;
mod server;
mod session;
mod text;
mod v2;

pub struct CapturedEvents(events::Stream);

impl CapturedEvents {
    pub fn new(session_id: &str) -> Self {
        let mut stream = events::Stream::new(session_id);
        let seq = stream.begin(
            events::TurnKind::Prompt,
            events::Settings {
                model: protocol::ModelSlug {
                    provider: "opencode".into(),
                    model: "test-model".into(),
                },
                agent: "build".into(),
                variant: None,
                mode: RuntimeMode::FullAccess,
            },
        );
        stream.accept(
            seq,
            tokio::time::Instant::now(),
            &mut events::Out::default(),
        );
        Self(stream)
    }

    pub fn frame(
        &mut self,
        frame: &serde_json::Value,
    ) -> Vec<minicode_harness::api::HarnessSignal> {
        let mut out = events::Out::default();
        self.0.frame(frame, &mut out);
        out.signals
    }
}

const TEXT_RUN_TIMEOUT: Duration = Duration::from_secs(45);

const NPM_PACKAGE: &str = "@opencode/cli";
const UPDATE_ARGS: [&str; 1] = ["upgrade"];

pub const ID: HarnessId = HarnessId::new("opencode");

pub fn data_folder(env: &EnvMap, home: &Path) -> PathBuf {
    let xdg = env
        .0
        .get(std::ffi::OsStr::new("XDG_DATA_HOME"))
        .and_then(|value| value.to_str())
        .map(Path::new);
    match xdg {
        Some(root) if root.is_absolute() => root.join("opencode"),
        _ => home.join(".local/share/opencode"),
    }
}

const BINARY: BinarySpec = BinarySpec {
    name: "opencode",
    also: &[],
    version_names_itself: false,
    markers: &[],
    package_names: &[],
    help_markers: &[],
};

const MODELS: ModelRules = ModelRules {
    bundled: &[
        BundledModel {
            id: "opencode:glm-5",
            name: "GLM 5",
            native_id: None,
        },
        BundledModel {
            id: "opencode:minimax-m2.5",
            name: "MiniMax M2.5",
            native_id: None,
        },
        BundledModel {
            id: "opencode:kimi-k2.5",
            name: "Kimi K2.5",
            native_id: None,
        },
        BundledModel {
            id: "opencode:deepseek-v4-flash",
            name: "DeepSeek V4 Flash",
            native_id: None,
        },
        BundledModel {
            id: "opencode:qwen-3.5",
            name: "Qwen 3.5",
            native_id: None,
        },
        BundledModel {
            id: "opencode:grok-4.5",
            name: "Grok 4.5",
            native_id: None,
        },
        BundledModel {
            id: "opencode:claude-sonnet-4.6",
            name: "Claude Sonnet 4.6",
            native_id: None,
        },
        BundledModel {
            id: "opencode:gpt-5.4",
            name: "GPT-5.4",
            native_id: None,
        },
    ],
    default_id: "opencode:glm-5",
    preferred_natives: &[],
    default_first_discovered: false,
    aliases: &[],
    native_prefix: None,
    keep_unknown_versions: false,
    single_unversioned_fallback: true,
};

pub fn harness() -> Box<dyn Harness> {
    Box::new(OpenCodeHarness {
        descriptor: HarnessDescriptor {
            id: ID,
            display_name: "OpenCode".into(),
            binary: BINARY,
            models: MODELS,
            account_provider: None,
            account_folder: None,
            login_place: None,
            capabilities: Capabilities {
                steer: true,
                compact: true,
                access_modes: vec![
                    RuntimeMode::Supervised,
                    RuntimeMode::AutoAcceptEdits,
                    RuntimeMode::FullAccess,
                ],
                rewind: true,
                native_commands: false,
                raw_slash_commands: false,
                rewind_by_turn_id: false,
                user_hooks: false,
                builtin_subagents: true,
            },
            access_fallbacks: vec![(RuntimeMode::Auto, RuntimeMode::AutoAcceptEdits)],
            in_place: InPlaceFields {
                model: true,
                model_settings: true,
                runtime_mode: true,
                instructions: true,
            },
            text_runs: Some(TextRunSpec {
                timeout: TEXT_RUN_TIMEOUT,
                threads: false,
                default_model: None,
                borrowable: true,
                model_pick: None,
            }),
            update: Some(UpdateSpec {
                source: UpdateSource::Npm {
                    package: NPM_PACKAGE.into(),
                },
                args: UPDATE_ARGS.map(String::from).to_vec(),
            }),
            native_agents: NativeAgentPolicy {
                profiles: &[
                    NativeControlProfile::StopOnly,
                    NativeControlProfile::DirectConversation,
                ],
                reporter: minicode_protocol::sessions::NativeReporter::Harness,
            },
        },
        windows: catalog::Windows::default(),
    })
}

struct OpenCodeHarness {
    descriptor: HarnessDescriptor,
    windows: catalog::Windows,
}

#[async_trait]
impl Harness for OpenCodeHarness {
    fn safe_input(&self) -> bool {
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
        (provider == minicode_protocol::accounts::AccountProvider::Opencode
            && model
                .strip_prefix("opencode:")
                .unwrap_or(model)
                .starts_with("opencode-go/"))
        .then_some(minicode_harness::admission::NATIVE_PLACE)
    }

    fn descriptor(&self) -> &HarnessDescriptor {
        &self.descriptor
    }

    fn mcp(&self) -> Option<&dyn McpConfig> {
        Some(&mcp::OpencodeMcp)
    }

    fn config_files(
        &self,
        env: &EnvMap,
        home: Option<&Path>,
        project: Option<&Path>,
    ) -> Vec<PathBuf> {
        config::config_files(env, home, project)
            .into_iter()
            .map(|(path, _)| path)
            .collect()
    }

    fn skill_roots(
        &self,
        _project: &Path,
        folders: &[PathBuf],
        home: Option<&Path>,
        env: &EnvMap,
    ) -> Result<Vec<SkillRoot>, BackendError> {
        let folders = if config::project_config_off(env) {
            &[]
        } else {
            folders
        };
        let mut roots = Vec::new();
        for relative in [
            ".opencode/skill",
            ".opencode/skills",
            ".claude/skills",
            ".agents/skills",
        ] {
            roots.extend(project_skill_roots(folders, relative));
        }
        if let Some(config) = config::config_dir(env, home) {
            for name in ["skill", "skills"] {
                roots.push(SkillRoot::new(config.join(name), SkillScope::User));
            }
        }
        if let Some(home) = home {
            for relative in [".opencode/skill", ".opencode/skills"] {
                roots.push(SkillRoot::new(home.join(relative), SkillScope::User));
            }
            roots.push(SkillRoot::new(
                home.join(".claude/skills"),
                SkillScope::User,
            ));
            roots.push(user_agents_skill_root(home));
        }
        Ok(roots)
    }

    async fn open(&self, req: OpenRequest) -> Result<OpenedSession, HarnessError> {
        session::open(req, self.windows.clone()).await
    }

    async fn catalog(&self, ctx: CatalogContext) -> Result<ModelCatalog, HarnessError> {
        let catalog = catalog::discover(ctx).await?;
        self.windows.record(&catalog);
        Ok(catalog)
    }

    fn text_runner(&self) -> Option<&dyn TextRunner> {
        Some(&text::OpenCodeText)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_is_applied_as_accept_edits() {
        let descriptor = harness().descriptor().clone();
        assert!(
            !descriptor
                .capabilities
                .access_modes
                .contains(&RuntimeMode::Auto)
        );
        assert_eq!(
            descriptor.access_fallbacks,
            [(RuntimeMode::Auto, RuntimeMode::AutoAcceptEdits)]
        );
    }

    #[test]
    fn opencode_runs_text_on_its_own_default_model() {
        let opencode = harness();
        let spec = opencode.descriptor().text_runs.clone().expect("text runs");
        assert_eq!((spec.default_model, spec.model_pick), (None, None));
        assert_eq!(spec.timeout, Duration::from_secs(45));
        assert!(opencode.text_runner().is_some());
    }

    #[test]
    fn the_user_skill_root_follows_the_global_config_folder() {
        let mut env = EnvMap::default();
        env.0.insert("OPENCODE_CONFIG_DIR".into(), "/cfg".into());
        let roots = harness()
            .skill_roots(
                Path::new("/p"),
                &[PathBuf::from("/p")],
                Some(Path::new("/home/u")),
                &env,
            )
            .expect("roots");
        assert!(
            roots
                .iter()
                .any(|root| root.root == Path::new("/cfg/skills"))
        );
        assert!(
            roots
                .iter()
                .all(|root| !root.root.starts_with("/home/u/.config"))
        );
    }
}

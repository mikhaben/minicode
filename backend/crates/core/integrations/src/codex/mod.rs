use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;

use minicode_harness::api::McpConfig;
use minicode_harness::api::NativeAgentPolicy;
use minicode_harness::api::accounts::{LoginSlot, SlotContext};
use minicode_harness::api::{
    AccountEnv, Capabilities, CatalogContext, Harness, HarnessDescriptor, HarnessError, HarnessId,
    InPlaceFields, ModelCatalog, OpenRequest, OpenedSession, TextRunSpec, TextRunner, UpdateSource,
    UpdateSpec, UsageProbe, apply_grant_env,
};
use minicode_harness::api::{AccountFolder, BinarySpec, ModelRules, TextModelPick};
use minicode_harness::api::{SkillRoot, project_skill_roots, user_agents_skill_root};
use minicode_kernel::EnvMap;
use minicode_kernel::error::BackendError;
use minicode_protocol::context::SkillScope;
use minicode_protocol::sessions::{NativeControlProfile, RuntimeMode};

mod account;
mod approvals;
mod catalog;
mod core;
mod gates;
mod inputs;
mod mcp;
mod probe;
mod protocol;
mod questions;
mod session;
mod slot;
mod subagents;
mod text;
mod usage;

use session::{Opening, Thread};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodexTimings {
    pub init: Duration,
    pub question_auto_resolve: Duration,
}

pub const CODEX_TIMINGS: CodexTimings = CodexTimings {
    init: Duration::from_secs(60),
    question_auto_resolve: Duration::from_secs(120),
};

const TEXT_RUN_TIMEOUT: Duration = Duration::from_secs(45);

const TEXT_RUN_MODEL: &str = "gpt-6-luna";

const NPM_PACKAGE: &str = "@openai/codex";
const UPDATE_ARGS: [&str; 1] = ["update"];

pub const ID: HarnessId = HarnessId::new("codex");

pub(crate) const ACCOUNT_FOLDER: AccountFolder = AccountFolder {
    env: "CODEX_HOME",
    default_rel: ".codex",
    first_of_list: true,
    place_env: &[],
    markers: &["config.toml", "auth.json"],
};

const BINARY: BinarySpec = BinarySpec {
    name: "codex",
    also: &[],
    version_names_itself: true,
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
    harness_with(CODEX_TIMINGS)
}

pub fn harness_with(timings: CodexTimings) -> Box<dyn Harness> {
    Box::new(CodexHarness {
        timings,
        text: text::CodexText { timings },
        descriptor: HarnessDescriptor {
            id: ID,
            display_name: "Codex".into(),
            binary: BINARY,
            models: MODELS,
            account_provider: Some("codex"),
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
                rewind: true,
                native_commands: false,
                raw_slash_commands: false,
                rewind_by_turn_id: true,
                user_hooks: false,
                builtin_subagents: true,
            },
            access_fallbacks: Vec::new(),
            in_place: InPlaceFields {
                model: true,
                model_settings: true,
                runtime_mode: true,
                instructions: true,
            },
            text_runs: Some(TextRunSpec {
                timeout: TEXT_RUN_TIMEOUT,
                threads: true,
                default_model: Some(TEXT_RUN_MODEL.into()),
                borrowable: true,
                model_pick: Some(TextModelPick {
                    hints: &["gpt-6-luna"],
                    native_needs_slash: false,
                }),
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
                reporter: minicode_protocol::sessions::NativeReporter::Daemon,
            },
        },
    })
}

struct CodexHarness {
    timings: CodexTimings,
    text: text::CodexText,
    descriptor: HarnessDescriptor,
}

#[async_trait]
impl Harness for CodexHarness {
    fn safe_input(&self) -> bool {
        true
    }

    fn steer_requires_receipt(&self) -> bool {
        true
    }

    fn idle_compaction_owner(&self) -> minicode_harness::api::IdleCompactionOwner {
        minicode_harness::api::IdleCompactionOwner::Host
    }

    fn descriptor(&self) -> &HarnessDescriptor {
        &self.descriptor
    }

    fn login_slot(&self, ctx: SlotContext) -> Option<Box<dyn LoginSlot>> {
        Some(Box::new(slot::CodexSlot::new(ctx)))
    }

    fn mcp(&self) -> Option<&dyn McpConfig> {
        Some(&mcp::CodexMcp)
    }

    fn skill_roots(
        &self,
        _project: &Path,
        folders: &[PathBuf],
        home: Option<&Path>,
        env: &EnvMap,
    ) -> Result<Vec<SkillRoot>, BackendError> {
        let repository = folders
            .last()
            .is_some_and(|folder| folder.join(".git").exists());
        let folders = if repository {
            folders
        } else {
            &folders[..folders.len().min(1)]
        };
        let mut roots = project_skill_roots(folders, ".agents/skills");
        roots.extend(project_skill_roots(folders, ".codex/skills"));
        if let Some(home) = home {
            roots.push(SkillRoot::new(
                ACCOUNT_FOLDER.resolve(env, home).join("skills"),
                SkillScope::User,
            ));
            roots.push(user_agents_skill_root(home));
        }
        Ok(roots)
    }

    async fn open(&self, req: OpenRequest) -> Result<OpenedSession, HarnessError> {
        let mut env = req.env;
        account::CodexAccountEnv.apply(req.account.as_ref(), &mut env);
        if let Some(grant) = &req.grant {
            apply_grant_env(&mut env, grant);
        }
        let thread = match req.resume {
            Some(resume) => Thread::Resume(resume.0),
            None => Thread::Start,
        };
        session::open(Opening {
            usage: req
                .account
                .as_ref()
                .and_then(|account| account.usage.clone()),
            objectives_delivered: req.objectives_delivered,
            cwd: req.cwd,
            binary: req.binary,
            env,
            guard: req.guard,
            terminate: req.terminate,
            config: req.config,
            controls_agents: req.grant.is_some(),
            disable_subagents: req.disable_builtin_subagents,
            thread,
            resume_required: req.resume_required,
            resume_empty: req.resume_empty,
            text_run: false,
            ephemeral: false,
            media: req.media.map(|sink| (sink, req.session_id)),
            edits: req.edits,
            state_dir: req.state_dir,
            timings: self.timings,
        })
        .await
    }

    async fn catalog(&self, ctx: CatalogContext) -> Result<ModelCatalog, HarnessError> {
        catalog::discover(ctx).await
    }

    fn text_runner(&self) -> Option<&dyn TextRunner> {
        Some(&self.text)
    }

    fn usage(&self) -> Option<&dyn UsageProbe> {
        Some(&usage::CodexUsage)
    }

    fn account_env(&self) -> Option<&dyn AccountEnv> {
        Some(&account::CodexAccountEnv)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_skill_roots_span_every_folder_only_inside_a_repository() {
        let dir = tempfile::tempdir().expect("root");
        let folders = [dir.path().join("repo/app"), dir.path().join("repo")];
        let roots = |folders: &[PathBuf]| -> Vec<PathBuf> {
            harness()
                .skill_roots(Path::new("/work"), folders, None, &EnvMap::default())
                .expect("roots")
                .into_iter()
                .map(|root| root.root)
                .collect()
        };
        let app = &folders[0];
        assert_eq!(
            roots(&folders),
            [app.join(".agents/skills"), app.join(".codex/skills")]
        );
        std::fs::create_dir_all(folders[1].join(".git")).expect("repository");
        let repo = &folders[1];
        assert_eq!(
            roots(&folders),
            [
                app.join(".agents/skills"),
                repo.join(".agents/skills"),
                app.join(".codex/skills"),
                repo.join(".codex/skills"),
            ]
        );
        assert!(roots(&[]).is_empty());
    }

    #[test]
    fn the_descriptor_matches_the_capability_table() {
        let codex = harness();
        let descriptor = codex.descriptor();
        assert_eq!(descriptor.id, ID);
        assert_eq!(descriptor.capabilities.access_modes.len(), 4);
        assert!(descriptor.access_fallbacks.is_empty());
        assert_eq!(
            descriptor.in_place,
            InPlaceFields {
                model: true,
                model_settings: true,
                runtime_mode: true,
                instructions: true,
            }
        );
        assert_eq!(
            descriptor.text_runs,
            Some(TextRunSpec {
                timeout: Duration::from_secs(45),
                threads: true,
                default_model: Some("gpt-6-luna".into()),
                borrowable: true,
                model_pick: Some(TextModelPick {
                    hints: &["gpt-6-luna"],
                    native_needs_slash: false,
                }),
            })
        );
        assert!(codex.text_runner().is_some());
    }
}

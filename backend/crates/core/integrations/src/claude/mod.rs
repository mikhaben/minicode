use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;

use minicode_harness::api::McpConfig;
use minicode_harness::api::NativeAgentPolicy;
use minicode_harness::api::SkillRoot;
use minicode_harness::api::accounts::{LoginSlot, SlotContext};
use minicode_harness::api::{
    AccountEnv, Capabilities, CatalogContext, Harness, HarnessDescriptor, HarnessError, HarnessId,
    HistoryReader, InPlaceFields, ModelCatalog, OpenRequest, OpenedSession, TextRunSpec,
    TextRunner, UpdateSource, UpdateSpec, apply_grant_env,
};
use minicode_harness::api::{
    AccountFolder, BinarySpec, BundledModel, ModelAlias, ModelRules, TextModelPick,
};
use minicode_kernel::EnvMap;
use minicode_kernel::error::BackendError;
use minicode_platform::{HostOs, host_os};
use minicode_protocol::sessions::{NativeControlProfile, RuntimeMode};

mod account;
mod agents;
mod catalog;
mod content;
mod core;
mod gates;
mod history;
mod keychain;
mod limits;
mod mcp;
mod profile;
mod questions;
mod session;
mod settle;
mod skills;
mod slot;
mod subagent;
mod tasks;
mod text;
mod tools;
mod wire;

const TEXT_RUN_TIMEOUT: Duration = Duration::from_secs(45);

const TEXT_RUN_MODEL: &str = "claude-haiku-5-5";

const NPM_PACKAGE: &str = "@anthropic-ai/claude-code";
const UPDATE_ARGS: [&str; 1] = ["update"];

pub const ID: HarnessId = HarnessId::new("claude");

pub const CONFIG_DIR: &str = "CLAUDE_CONFIG_DIR";

pub const SECURE_STORAGE_DIR: &str = "CLAUDE_SECURESTORAGE_CONFIG_DIR";

const ACCOUNT_FOLDER: AccountFolder = AccountFolder {
    env: CONFIG_DIR,
    default_rel: ".claude",
    first_of_list: false,
    place_env: &[CONFIG_DIR, SECURE_STORAGE_DIR],
    markers: &[".claude.json", "settings.json"],
};

pub(crate) fn user_files(env: &EnvMap, home: &Path) -> (PathBuf, PathBuf) {
    match ACCOUNT_FOLDER.named(env, home) {
        Some(dir) => (dir.clone(), dir.join(".claude.json")),
        None => (home.join(".claude"), home.join(".claude.json")),
    }
}

const BINARY: BinarySpec = BinarySpec {
    name: "claude",
    also: &[],
    version_names_itself: true,
    markers: &[],
    package_names: &[],
    help_markers: &[],
};

const MODELS: ModelRules = ModelRules {
    bundled: &[
        BundledModel {
            id: "claude:sonnet-5",
            name: "Claude Sonnet 5",
            native_id: Some("claude-sonnet-5"),
        },
        BundledModel {
            id: "claude:opus-5",
            name: "Claude Opus 5",
            native_id: Some("claude-opus-5"),
        },
        BundledModel {
            id: "claude:opus-5-5",
            name: "Claude Opus 5.5",
            native_id: Some("claude-opus-5-5"),
        },
        BundledModel {
            id: "claude:haiku-5-5",
            name: "Claude Haiku 5.5",
            native_id: Some("claude-haiku-5-5"),
        },
        BundledModel {
            id: "claude:fable-5",
            name: "Claude Fable 5",
            native_id: Some("claude-fable-5"),
        },
        BundledModel {
            id: "claude:opus-4.6",
            name: "Opus 4.6",
            native_id: Some("claude-opus-4-6"),
        },
        BundledModel {
            id: "claude:sonnet-4.6",
            name: "Sonnet 4.6",
            native_id: Some("claude-sonnet-4-6"),
        },
        BundledModel {
            id: "claude:haiku-4.5",
            name: "Haiku 4.5",
            native_id: Some("claude-haiku-4-5"),
        },
        BundledModel {
            id: "claude:opus-4.5",
            name: "Opus 4.5",
            native_id: Some("claude-opus-4-5"),
        },
    ],
    default_id: "claude:sonnet-5",
    preferred_natives: &["claude-sonnet-5", "sonnet"],
    default_first_discovered: false,
    aliases: &[
        ModelAlias {
            slug: "opus",
            name: "Claude Opus",
        },
        ModelAlias {
            slug: "sonnet",
            name: "Claude Sonnet",
        },
        ModelAlias {
            slug: "haiku",
            name: "Claude Haiku",
        },
    ],
    native_prefix: Some("claude-"),
    keep_unknown_versions: true,
    single_unversioned_fallback: false,
};

pub fn harness() -> Box<dyn Harness> {
    Box::new(ClaudeHarness {
        descriptor: HarnessDescriptor {
            id: ID,
            display_name: "Claude Code".into(),
            binary: BINARY,
            models: MODELS,
            account_provider: Some("claude"),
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
                native_commands: false,
                raw_slash_commands: false,
                rewind_by_turn_id: false,
                user_hooks: true,
                builtin_subagents: true,
            },
            access_fallbacks: Vec::new(),
            in_place: InPlaceFields {
                model_settings: true,
                runtime_mode: true,
                ..InPlaceFields::default()
            },
            text_runs: Some(TextRunSpec {
                timeout: TEXT_RUN_TIMEOUT,
                threads: false,
                default_model: Some(TEXT_RUN_MODEL.into()),
                borrowable: true,
                model_pick: Some(TextModelPick {
                    hints: &["haiku"],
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
                profiles: &[NativeControlProfile::StopOnly],
                reporter: minicode_protocol::sessions::NativeReporter::Harness,
            },
        },
    })
}

struct ClaudeHarness {
    descriptor: HarnessDescriptor,
}

#[async_trait]
impl Harness for ClaudeHarness {
    fn idle_compaction_owner(&self) -> minicode_harness::api::IdleCompactionOwner {
        minicode_harness::api::IdleCompactionOwner::Host
    }

    fn descriptor(&self) -> &HarnessDescriptor {
        &self.descriptor
    }

    fn safe_input(&self) -> bool {
        true
    }

    fn login_slot(&self, ctx: SlotContext) -> Option<Box<dyn LoginSlot>> {
        Some(Box::new(slot::ClaudeSlot::new(ctx)))
    }

    fn mcp(&self) -> Option<&dyn McpConfig> {
        Some(&mcp::ClaudeMcp)
    }

    fn skill_roots(
        &self,
        project: &Path,
        folders: &[PathBuf],
        home: Option<&Path>,
        env: &EnvMap,
    ) -> Result<Vec<SkillRoot>, BackendError> {
        skills::skill_roots(project, folders, home, env)
    }

    async fn open(&self, req: OpenRequest) -> Result<OpenedSession, HarnessError> {
        let folder = req.state_dir.join("objectives");
        minicode_platform::fs::ensure_private_dir(&folder).map_err(|error| {
            HarnessError::Failed {
                message: format!("creating objectives folder failed: {error}"),
            }
        })?;
        let objectives_file = folder.join(format!("{}.md", req.session_id.0));
        if !objectives_file.exists() {
            minicode_platform::fs::write_atomic(&objectives_file, b"").map_err(|error| {
                HarnessError::Failed {
                    message: format!("writing objectives failed: {error}"),
                }
            })?;
        } else {
            minicode_platform::fs::check_private(&objectives_file).map_err(|error| {
                HarnessError::Failed {
                    message: format!("checking objectives file failed: {error}"),
                }
            })?;
        }
        let (native_id, resume) = match (&req.resume, &req.new_session_id) {
            (Some(resume), _) => (resume.0.clone(), true),
            (None, Some(id)) => (id.clone(), false),
            (None, None) => (fresh_session_id(), false),
        };
        let mut env = req.env.clone();
        account::ClaudeAccountEnv.apply(req.account.as_ref(), &mut env);
        if let Some(grant) = &req.grant {
            apply_grant_env(&mut env, grant);
        }
        let spawner = session::Spawner {
            usage: req
                .account
                .as_ref()
                .and_then(|account| account.usage.clone()),
            objectives_file: Some(objectives_file),
            cwd: req.cwd.clone(),
            binary: req.binary.clone(),
            config_dir: config_dir(&env),
            transcripts: transcript_dir(&env, &req.cwd),
            env,
            guard: req.guard.clone(),
            user_hooks: req.user_hooks,
            disable_subagents: req.disable_builtin_subagents,
            isolated: false,
            edits: req.edits.clone(),
            in_place: self.descriptor.in_place,
            agent_socket: req
                .grant
                .as_ref()
                .filter(|_| host_os() == HostOs::MacOs)
                .map(|grant| grant.endpoint.clone()),
        };
        let opening = session::Opening {
            objectives_delivered: req.objectives_delivered.as_deref(),
            terminate: &req.terminate,
            config: &req.config,
            instructions: req.instructions.as_deref(),
            resume_required: req.resume_required,
            restore: req.restore.as_ref(),
        };
        session::open(spawner, opening, &native_id, resume).await
    }

    async fn catalog(&self, ctx: CatalogContext) -> Result<ModelCatalog, HarnessError> {
        catalog::discover(ctx).await
    }

    fn text_runner(&self) -> Option<&dyn TextRunner> {
        Some(&text::ClaudeText)
    }

    fn history(&self) -> Option<&dyn HistoryReader> {
        Some(&history::ClaudeHistory)
    }

    fn account_env(&self) -> Option<&dyn AccountEnv> {
        Some(&account::ClaudeAccountEnv)
    }
}

fn config_dir(env: &EnvMap) -> String {
    if let Some(dir) = env_var(env, CONFIG_DIR) {
        return Path::new(dir).display().to_string();
    }
    home(env).map_or_else(
        || "its config folder".into(),
        |home| home.join(".claude").display().to_string(),
    )
}

const PROJECT_FOLDER_CHARS: usize = 200;

fn transcript_dir(env: &EnvMap, cwd: &Path) -> Option<PathBuf> {
    let config = match env_var(env, CONFIG_DIR) {
        Some(dir) => PathBuf::from(dir),
        None => home(env)?.join(".claude"),
    };
    let cwd = cwd.to_str()?;
    let cwd = match cwd.trim_end_matches('/') {
        "" => cwd,
        trimmed => trimmed,
    };
    let folder: String = cwd
        .encode_utf16()
        .map(|unit| match char::from_u32(u32::from(unit)) {
            Some(c) if c.is_ascii_alphanumeric() => c,
            _ => '-',
        })
        .collect();
    (folder.len() <= PROJECT_FOLDER_CHARS).then(|| config.join("projects").join(folder))
}

fn home(env: &EnvMap) -> Option<PathBuf> {
    env_var(env, "HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

fn env_var<'a>(env: &'a EnvMap, key: &str) -> Option<&'a OsStr> {
    env.0.get(OsStr::new(key)).map(OsString::as_os_str)
}

fn fresh_session_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::env_of as env;

    #[test]
    fn transcripts_are_under_the_config_folders_project_folder() {
        let native = env(&[("HOME", "/home/me")]);
        assert_eq!(
            transcript_dir(&native, Path::new("/home/me/my.app/")),
            Some(PathBuf::from("/home/me/.claude/projects/-home-me-my-app"))
        );
        let named = env(&[("HOME", "/home/me"), (CONFIG_DIR, "/places/work")]);
        assert_eq!(
            transcript_dir(&named, Path::new("/a/.b")),
            Some(PathBuf::from("/places/work/projects/-a--b"))
        );
        let long = format!("/{}", "x".repeat(PROJECT_FOLDER_CHARS));
        assert_eq!(transcript_dir(&native, Path::new(&long)), None);
        assert_eq!(transcript_dir(&EnvMap::default(), Path::new("/a")), None);
    }
}

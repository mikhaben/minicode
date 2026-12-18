use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use minicode_harness::api::{SkillRoot, project_skill_roots, valid_skill_name};
use minicode_kernel::EnvMap;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_platform::fs::paths::expand_home;
use minicode_platform::{HostOs, host_os};
use minicode_protocol::context::SkillScope;

const TEST_MANAGED_ROOT_ENV: &str = "MINICODE_TEST_CLAUDE_MANAGED_ROOT";

pub(super) fn skill_roots(
    project: &Path,
    folders: &[PathBuf],
    home: Option<&Path>,
    env: &EnvMap,
) -> Result<Vec<SkillRoot>, BackendError> {
    let mut roots = project_skill_roots(folders, ".claude/skills");
    if let Some(home) = home {
        let (config, _) = super::user_files(env, home);
        roots.push(SkillRoot::new(config.join("skills"), SkillScope::User));
        for plugin in plugin_roots(project, home, &config, managed_root().as_deref())? {
            roots.push(SkillRoot {
                root: plugin.root,
                scope: plugin.scope,
                namespace: Some(plugin.namespace),
            });
        }
    }
    Ok(roots)
}

pub(super) fn managed_root() -> Option<PathBuf> {
    if testing::test_mode() {
        return std::env::var_os(TEST_MANAGED_ROOT_ENV)
            .filter(|root| !root.is_empty())
            .map(PathBuf::from);
    }
    Some(PathBuf::from(match host_os() {
        HostOs::MacOs => "/Library/Application Support/ClaudeCode",
        HostOs::Linux => "/etc/claude-code",
    }))
}

struct PluginRoot {
    root: PathBuf,
    scope: SkillScope,
    namespace: String,
}

fn plugin_roots(
    project: &Path,
    home: &Path,
    config: &Path,
    managed: Option<&Path>,
) -> Result<Vec<PluginRoot>, BackendError> {
    let installed = read_json(&config.join("plugins/installed_plugins.json"))?;
    let Some(Value::Object(plugins)) = installed.get("plugins") else {
        return Ok(Vec::new());
    };
    let mut ids: Vec<&String> = plugins.keys().collect();
    ids.sort();
    let mut roots = Vec::new();
    for id in ids {
        if !plugin_enabled(project, config, managed, id)? {
            continue;
        }
        let namespace = id.rfind('@').map_or(id.as_str(), |at| &id[..at]);
        if !valid_skill_name(namespace) {
            continue;
        }
        let entries: Vec<&Value> = match &plugins[id] {
            Value::Array(entries) => entries.iter().collect(),
            entry => vec![entry],
        };
        for entry in entries {
            let Some(install) = entry.get("installPath").and_then(Value::as_str) else {
                continue;
            };
            let scope = match entry.get("scope") {
                None => SkillScope::User,
                Some(Value::String(scope)) if scope == "user" => SkillScope::User,
                Some(Value::String(scope)) if scope == "project" || scope == "local" => {
                    let Some(owner) = entry.get("projectPath").and_then(Value::as_str) else {
                        continue;
                    };
                    if !path_is_within(project, &plugin_path(owner, home))? {
                        continue;
                    }
                    SkillScope::Project
                }
                Some(_) => continue,
            };
            roots.push(PluginRoot {
                root: plugin_path(install, home).join("skills"),
                scope,
                namespace: namespace.to_owned(),
            });
        }
    }
    roots.sort_by_key(|plugin| plugin.scope != SkillScope::Project);
    Ok(roots)
}

fn plugin_enabled(
    project: &Path,
    config: &Path,
    managed: Option<&Path>,
    id: &str,
) -> Result<bool, BackendError> {
    if let Some(managed) = managed
        && let Some(enabled) = managed_setting(managed, id)?
    {
        return Ok(enabled);
    }
    let mut root = project;
    let mut candidate = Some(project);
    while let Some(folder) = candidate {
        if guard(folder).is_err() {
            break;
        }
        let claude = folder.join(".claude");
        if is_file(&claude.join("settings.json"))? || is_file(&claude.join("settings.local.json"))?
        {
            root = folder;
            break;
        }
        candidate = folder.parent();
    }
    for path in [
        root.join(".claude/settings.local.json"),
        root.join(".claude/settings.json"),
        config.join("settings.json"),
    ] {
        if let Some(enabled) = plugin_setting(&read_json(&path)?, id) {
            return Ok(enabled);
        }
    }
    Ok(true)
}

fn managed_setting(root: &Path, id: &str) -> Result<Option<bool>, BackendError> {
    let mut result = plugin_setting(&read_json(&root.join("managed-settings.json"))?, id);
    let folder = root.join("managed-settings.d");
    guard(&folder)?;
    let mut names: Vec<String> = fs::read_dir(&folder)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .filter(|name| !name.starts_with('.') && name.ends_with(".json"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    for name in names {
        if let Some(enabled) = plugin_setting(&read_json(&folder.join(name))?, id) {
            result = Some(enabled);
        }
    }
    Ok(result)
}

fn plugin_setting(settings: &Map<String, Value>, id: &str) -> Option<bool> {
    settings.get("enabledPlugins")?.get(id)?.as_bool()
}

fn path_is_within(path: &Path, root: &Path) -> Result<bool, BackendError> {
    guard(path)?;
    guard(root)?;
    Ok(match (fs::canonicalize(path), fs::canonicalize(root)) {
        (Ok(path), Ok(root)) => path.starts_with(root),
        _ => false,
    })
}

fn plugin_path(path: &str, home: &Path) -> PathBuf {
    if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else if path.starts_with('~') {
        expand_home(path, home)
    } else {
        home.join(path)
    }
}

fn read_json(path: &Path) -> Result<Map<String, Value>, BackendError> {
    guard(path)?;
    let bytes = match minicode_harness::shared::files::read_external(path) {
        Ok(bytes) => bytes,
        Err(error @ minicode_harness::shared::files::ReadError::LimitExceeded(_)) => {
            return Err(error.backend(path));
        }
        Err(minicode_harness::shared::files::ReadError::Io(_)) => return Ok(Map::new()),
    };
    Ok(serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|value| match value {
            Value::Object(object) => Some(object),
            _ => None,
        })
        .unwrap_or_default())
}

fn is_file(path: &Path) -> Result<bool, BackendError> {
    guard(path)?;
    Ok(path.is_file())
}

fn guard(path: &Path) -> Result<(), BackendError> {
    testing::require_contained(path).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!(
                "skill discovery refused to read {}: {error}",
                path.display()
            ),
        )
        .with_reason("outside_test_root")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_metadata_reads_reject_special_files_and_preserve_overflow() {
        crate::test_helpers::rooted(
            "claude::skills::tests::plugin_metadata_reads_reject_special_files_and_preserve_overflow",
            |root| {
                let path = root.join("plugins.json");
                crate::test_helpers::make_fifo(&path);
                assert!(read_json(&path).expect("non-regular is skipped").is_empty());
                let cap = minicode_harness::shared::files::MAX_EXTERNAL_FILE_BYTES;
                crate::test_helpers::replace_fifo_with_sparse_file(&path, cap + 1);
                let error = read_json(&path).expect_err("visible limit");
                assert_eq!(error.code, ErrorCode::LimitExceeded);
                assert!(
                    error
                        .message
                        .ends_with(&format!("harness_file_bytes={cap}, asked for {}", cap + 1))
                );
            },
        );
    }
}

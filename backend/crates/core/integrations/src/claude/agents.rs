use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use minicode_harness::shared::files::{ReadError, read_external};
use minicode_harness::shared::mcp::{guard, project_folders};
use minicode_kernel::{EnvMap, LimitExceeded};

use super::{skills, wire};

const EFFORT_ENV: &str = "CLAUDE_CODE_EFFORT_LEVEL";

const LEVELS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

const BUILT_IN: &[&str] = &[
    "general-purpose",
    "Explore",
    "Plan",
    "statusline-setup",
    "claude-code-guide",
    "claude",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Definitions {
    efforts: HashMap<String, Option<String>>,
    complete: bool,
    settings_env: bool,
}

impl Definitions {
    pub(crate) fn unread() -> Self {
        Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Efforts {
    pub env: Option<String>,
    pub session: Option<String>,
    pub definitions: Definitions,
}

impl Efforts {
    pub(crate) fn new(env: &EnvMap, session: Option<String>) -> Self {
        Self {
            env: env
                .0
                .get(std::ffi::OsStr::new(EFFORT_ENV))
                .and_then(|value| value.to_str())
                .map(str::to_owned),
            session,
            definitions: Definitions::unread(),
        }
    }

    pub(crate) fn of_call(&self, input: &Value) -> Option<String> {
        if self.definitions.settings_env {
            return None;
        }
        if let Some(env) = level(self.env.as_deref()) {
            return Some(env);
        }
        if let Some(call) = level(wire::str_field(input, "effort")) {
            return Some(call);
        }
        let session = || level(self.session.as_deref());
        let Some(kind) = wire::str_field(input, "subagent_type").filter(|kind| !kind.is_empty())
        else {
            return session();
        };
        match self.definitions.efforts.get(kind) {
            Some(defined) => level(defined.as_deref()).or_else(session),
            None if self.definitions.complete && BUILT_IN.contains(&kind) => session(),
            None => None,
        }
    }
}

fn level(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| LEVELS.contains(value))
        .map(str::to_owned)
}

pub(crate) fn read(project: &Path, home: Option<&Path>, config: &Path) -> Definitions {
    let projects = project_folders(project, home);
    let mut settings: Vec<PathBuf> = projects
        .iter()
        .flat_map(|folder| {
            [
                folder.join(".claude/settings.json"),
                folder.join(".claude/settings.local.json"),
            ]
        })
        .collect();
    settings.push(config.join("settings.json"));
    let mut settings_read = true;
    if let Some(managed) = skills::managed_root() {
        settings.push(managed.join("managed-settings.json"));
        settings_read = collect_json(&managed.join("managed-settings.d"), &mut settings);
    }
    let mut folders: Vec<PathBuf> = projects
        .into_iter()
        .map(|folder| folder.join(".claude/agents"))
        .collect();
    folders.push(config.join("agents"));
    let mut definitions = Definitions {
        efforts: HashMap::new(),
        complete: true,
        settings_env: !settings_read || !settings.iter().all(|file| leaves_effort_env(file)),
    };
    for folder in folders {
        let mut files = Vec::new();
        if !collect(&folder, &mut files) {
            definitions.complete = false;
        }
        files.sort();
        for file in files {
            match definition(&file) {
                Some((name, effort)) => {
                    definitions.efforts.entry(name).or_insert(effort);
                }
                None => definitions.complete = false,
            }
        }
    }
    definitions
}

fn collect(folder: &Path, out: &mut Vec<PathBuf>) -> bool {
    if guard(folder, "subagent discovery").is_err() {
        return false;
    }
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => return false,
    };
    let mut whole = true;
    for entry in entries {
        let Ok(entry) = entry else {
            whole = false;
            continue;
        };
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => whole &= collect(&path, out),
            Ok(_) if path.extension().is_some_and(|ext| ext == "md") => out.push(path),
            Ok(_) => {}
            Err(_) => whole = false,
        }
    }
    whole
}

fn collect_json(folder: &Path, out: &mut Vec<PathBuf>) -> bool {
    if guard(folder, "subagent discovery").is_err() {
        return false;
    }
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => return false,
    };
    for entry in entries {
        let Ok(entry) = entry else { return false };
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            out.push(path);
        }
    }
    true
}

fn leaves_effort_env(file: &Path) -> bool {
    if guard(file, "subagent discovery").is_err() {
        return false;
    }
    let bytes = match read_external(file) {
        Ok(bytes) => bytes,
        Err(ReadError::Io(error)) => return error.kind() == std::io::ErrorKind::NotFound,
        Err(ReadError::LimitExceeded(limit)) => return unread_limit(&limit),
    };
    serde_json::from_slice::<Value>(&bytes).is_ok_and(|settings| {
        settings
            .get("env")
            .and_then(|env| env.get(EFFORT_ENV))
            .is_none()
    })
}

fn unread_limit(limit: &LimitExceeded) -> bool {
    tracing::warn!(
        event = "harness.claude.effort_source_limit",
        subsystem = "claude",
        outcome = "unread",
        error_kind = "limit.harness_file_bytes",
        max = limit.limit,
        asked_for = limit.actual,
    );
    false
}

fn definition(file: &Path) -> Option<(String, Option<String>)> {
    guard(file, "subagent discovery").ok()?;
    let bytes = match read_external(file) {
        Ok(bytes) => bytes,
        Err(ReadError::LimitExceeded(limit)) => {
            unread_limit(&limit);
            return None;
        }
        Err(ReadError::Io(_)) => return None,
    };
    let text = std::str::from_utf8(&bytes).ok()?;
    let (name, effort) = frontmatter(text);
    Some((name?, effort))
}

fn frontmatter(text: &str) -> (Option<String>, Option<String>) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = text
        .strip_prefix("---\r\n")
        .or_else(|| text.strip_prefix("---\n"))
    else {
        return (None, None);
    };
    let (mut name, mut effort) = (None, None);
    for line in rest.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim_end() == "---" {
            break;
        }
        if let Some(value) = line.strip_prefix("name:") {
            name = Some(unquote(value)).filter(|value| !value.is_empty());
        } else if let Some(value) = line.strip_prefix("effort:") {
            effort = Some(unquote(value)).filter(|value| !value.is_empty());
        }
    }
    (name, effort)
}

fn unquote(raw: &str) -> String {
    let value = raw.trim();
    let quoted = value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')));
    if quoted {
        value[1..value.len() - 1].to_owned()
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn efforts(
        env: Option<&str>,
        session: Option<&str>,
        defined: &[(&str, Option<&str>)],
    ) -> Efforts {
        Efforts {
            env: env.map(str::to_owned),
            session: session.map(str::to_owned),
            definitions: Definitions {
                efforts: defined
                    .iter()
                    .map(|(name, effort)| ((*name).to_owned(), effort.map(str::to_owned)))
                    .collect(),
                complete: true,
                settings_env: false,
            },
        }
    }

    #[test]
    fn sources_follow_the_cli_order() {
        let all = efforts(Some("max"), Some("low"), &[("reviewer", Some("medium"))]);
        let call = json!({"subagent_type": "reviewer", "effort": "high"});
        assert_eq!(all.of_call(&call).as_deref(), Some("max"));
        let no_env = efforts(None, Some("low"), &[("reviewer", Some("medium"))]);
        assert_eq!(no_env.of_call(&call).as_deref(), Some("high"));
        let file = json!({"subagent_type": "reviewer"});
        assert_eq!(no_env.of_call(&file).as_deref(), Some("medium"));
        let silent = efforts(None, Some("low"), &[("reviewer", None)]);
        assert_eq!(silent.of_call(&file).as_deref(), Some("low"));
        assert_eq!(silent.of_call(&json!({})).as_deref(), Some("low"));
        let bad = efforts(Some("auto"), Some("low"), &[("reviewer", Some("turbo"))]);
        assert_eq!(
            bad.of_call(&json!({"subagent_type": "reviewer", "effort": "fast"}))
                .as_deref(),
            Some("low")
        );
    }

    #[test]
    fn unknown_types_stay_unknown() {
        let known = efforts(None, Some("high"), &[]);
        assert_eq!(
            known
                .of_call(&json!({"subagent_type": "Explore"}))
                .as_deref(),
            Some("high")
        );
        assert_eq!(
            known.of_call(&json!({"subagent_type": "my-plugin:reviewer"})),
            None
        );
        assert_eq!(known.of_call(&json!({"subagent_type": "nowhere"})), None);
        let unread = Efforts {
            definitions: Definitions::unread(),
            ..efforts(None, Some("high"), &[])
        };
        assert_eq!(unread.of_call(&json!({"subagent_type": "Explore"})), None);
        assert_eq!(
            unread
                .of_call(&json!({"subagent_type": "Explore", "effort": "low"}))
                .as_deref(),
            Some("low")
        );
        let no_session = efforts(None, None, &[]);
        assert_eq!(
            no_session.of_call(&json!({"subagent_type": "Explore"})),
            None
        );
    }

    #[test]
    fn definitions_read_nearest_first_and_by_name() {
        crate::test_helpers::rooted(
            "claude::agents::tests::definitions_read_nearest_first_and_by_name",
            |root| {
                let repo = root.join("repo");
                let project = repo.join("app");
                let config = root.join("config");
                fs::create_dir_all(repo.join(".git")).unwrap();
                for (path, text) in [
                    (
                        project.join(".claude/agents/deep/near.md"),
                        "---\nname: reviewer\neffort: 'high'\n---\nBody\n",
                    ),
                    (
                        repo.join(".claude/agents/far.md"),
                        "---\nname: reviewer\neffort: low\n---\n",
                    ),
                    (
                        config.join("agents/writer.md"),
                        "---\nname: \"writer\"\n---\n",
                    ),
                    (
                        config.join("agents/notes.txt"),
                        "---\nname: ignored\neffort: max\n---\n",
                    ),
                ] {
                    fs::create_dir_all(path.parent().unwrap()).unwrap();
                    fs::write(path, text).unwrap();
                }
                let found = read(&project, Some(root), &config);
                assert!(found.complete);
                assert_eq!(
                    found.efforts.get("reviewer"),
                    Some(&Some("high".to_owned()))
                );
                assert_eq!(found.efforts.get("writer"), Some(&None));
                assert_eq!(found.efforts.get("ignored"), None);
                assert_eq!(found.efforts.get("near"), None);

                fs::write(config.join("agents/nameless.md"), "Just a prompt\n").unwrap();
                assert!(!read(&project, Some(root), &config).complete);
            },
        );
    }

    #[test]
    fn a_settings_file_that_sets_the_effort_variable_leaves_efforts_unknown() {
        crate::test_helpers::rooted(
            "claude::agents::tests::a_settings_file_that_sets_the_effort_variable_leaves_efforts_unknown",
            |root| {
                let repo = root.join("repo");
                let config = root.join("config");
                fs::create_dir_all(repo.join(".git")).unwrap();
                fs::create_dir_all(repo.join(".claude")).unwrap();
                fs::create_dir_all(&config).unwrap();
                fs::write(
                    config.join("settings.json"),
                    r#"{"env": {"OTHER": "1"}, "effortLevel": "low"}"#,
                )
                .unwrap();
                let call = json!({"subagent_type": "Explore", "effort": "high"});
                let session = |definitions| Efforts {
                    definitions,
                    ..efforts(None, Some("medium"), &[])
                };
                let quiet = session(read(&repo, Some(root), &config));
                assert_eq!(quiet.of_call(&call).as_deref(), Some("high"));
                assert_eq!(
                    quiet
                        .of_call(&json!({"subagent_type": "Explore"}))
                        .as_deref(),
                    Some("medium")
                );
                fs::write(
                    repo.join(".claude/settings.local.json"),
                    r#"{"env": {"CLAUDE_CODE_EFFORT_LEVEL": "max"}}"#,
                )
                .unwrap();
                assert_eq!(
                    session(read(&repo, Some(root), &config)).of_call(&call),
                    None
                );
                fs::write(repo.join(".claude/settings.local.json"), "{not json").unwrap();
                assert_eq!(
                    session(read(&repo, Some(root), &config)).of_call(&call),
                    None
                );
            },
        );
    }
}

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde_json::Value;

use minicode_harness::api::{HarnessError, HistoryContext, HistoryReader};
use minicode_harness::shared::jsonl::{HARNESS_LINE_BYTES, JsonlReader};
use minicode_kernel::testing;

pub(super) struct ClaudeHistory;

#[async_trait]
impl HistoryReader for ClaudeHistory {
    async fn shell_commands(
        &self,
        ctx: HistoryContext,
        provider_session: &str,
        tool_ids: &[String],
    ) -> Result<BTreeMap<String, String>, HarnessError> {
        let valid = !provider_session.is_empty()
            && provider_session
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !valid {
            return Err(HarnessError::Failed {
                message: format!("invalid Claude conversation id {provider_session:?}"),
            });
        }
        let wanted: BTreeSet<&str> = tool_ids.iter().map(String::as_str).collect();
        if wanted.is_empty() {
            return Ok(BTreeMap::new());
        }
        let file = format!("{provider_session}.jsonl");
        for project in project_folders(&ctx.root.join("projects")).await? {
            let path = project.join(&file);
            contained(&path)?;
            if tokio::fs::metadata(&path)
                .await
                .is_ok_and(|meta| meta.is_file())
            {
                return commands(&path, &wanted).await;
            }
        }
        Ok(BTreeMap::new())
    }
}

async fn project_folders(projects: &Path) -> Result<Vec<PathBuf>, HarnessError> {
    contained(projects)?;
    let mut entries = match tokio::fs::read_dir(projects).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(failed(projects, &error)),
    };
    let mut folders = Vec::new();
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|error| failed(projects, &error))?
    {
        folders.push(entry.path());
    }
    folders.sort();
    Ok(folders)
}

async fn commands(
    path: &Path,
    wanted: &BTreeSet<&str>,
) -> Result<BTreeMap<String, String>, HarnessError> {
    let owned = path.to_owned();
    let file = tokio::task::spawn_blocking(move || {
        minicode_platform::fs::open_regular_nonblocking(&owned)
    })
    .await
    .map_err(|error| HarnessError::Failed {
        message: format!("cannot open {}: {error}", path.display()),
    })?
    .map_err(|error| failed(path, &error))?;
    let file = tokio::fs::File::from_std(file);
    let mut reader = JsonlReader::new(file, HARNESS_LINE_BYTES);
    let mut found = BTreeMap::new();
    while let Some(line) = reader
        .next_value()
        .await
        .map_err(|error| failed(path, &error))?
    {
        let Ok(line) = line else { continue };
        if line.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let parts = line
            .pointer("/message/content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        for part in parts {
            let id = part.get("id").and_then(Value::as_str);
            let command = part.pointer("/input/command").and_then(Value::as_str);
            if let (Some(id), Some(command)) = (id, command)
                && wanted.contains(id)
                && part.get("name").and_then(Value::as_str) == Some("Bash")
                && !command.trim().is_empty()
            {
                found.insert(id.to_owned(), command.to_owned());
            }
        }
        if found.len() == wanted.len() {
            break;
        }
    }
    Ok(found)
}

fn contained(path: &Path) -> Result<(), HarnessError> {
    testing::require_contained(path).map_err(|error| HarnessError::Failed {
        message: format!("Claude history refused to read: {error}"),
    })
}

fn failed(path: &Path, error: &std::io::Error) -> HarnessError {
    HarnessError::Failed {
        message: format!("cannot read {}: {error}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn bash(id: &str, command: &str) -> Value {
        json!({"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}})
    }

    fn write(root: &Path, project: &str, conversation: &str, lines: &[Value]) {
        let folder = root.join("projects").join(project);
        std::fs::create_dir_all(&folder).unwrap();
        let mut text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        text.push_str("{\"type\": \"assistant\", \"unfinished");
        std::fs::write(folder.join(format!("{conversation}.jsonl")), text).unwrap();
    }

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    const PROBE: &str = "MINICODE_HISTORY_PROBE";

    fn run_rooted(test: &str) {
        let root = tempfile::tempdir().unwrap();
        let (_, module) = module_path!().split_once("::").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&format!("{module}::{test}"), "--exact"])
            .env_clear()
            .env("HOME", root.path())
            .env("MINICODE_TEST", "1")
            .env("MINICODE_TEST_ROOT", root.path())
            .env(PROBE, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{test} failed in its rooted process\n{stdout}\n{stderr}"
        );
    }

    #[test]
    fn the_asked_bash_commands_come_from_the_conversations_transcript() {
        let Some(test_root) = std::env::var_os(PROBE).and(std::env::var_os("MINICODE_TEST_ROOT"))
        else {
            return run_rooted("the_asked_bash_commands_come_from_the_conversations_transcript");
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(asked_bash_commands(Path::new(&test_root)));
    }

    async fn asked_bash_commands(test_root: &Path) {
        let root = tempfile::tempdir_in(test_root).unwrap();
        write(
            root.path(),
            "-repo-a",
            "other",
            &[json!({"type": "assistant", "message": {"content": [bash("t1", "rm -rf /")]}})],
        );
        write(
            root.path(),
            "-repo-b",
            "conv-1",
            &[
                json!({"type": "user", "message": {"content": [bash("t1", "not a call")]}}),
                json!("not an object"),
                json!({"type": "assistant", "message": {"content": [
                    {"type": "text", "text": "Listing."},
                    bash("t1", "git status --short"),
                    bash("t3", "   "),
                    {"type": "tool_use", "id": "t4", "name": "Read", "input": {"command": "cat x"}},
                ]}}),
                json!({"type": "assistant", "message": {"content": [
                    bash("t2", "ls -la"),
                    bash("t9", "echo unasked"),
                ]}}),
            ],
        );
        let ctx = HistoryContext {
            root: root.path().to_owned(),
        };
        let found = ClaudeHistory
            .shell_commands(ctx.clone(), "conv-1", &ids(&["t1", "t2", "t3", "t4"]))
            .await
            .unwrap();
        assert_eq!(
            found,
            BTreeMap::from([
                ("t1".to_owned(), "git status --short".to_owned()),
                ("t2".to_owned(), "ls -la".to_owned()),
            ])
        );
        let none = ClaudeHistory
            .shell_commands(ctx.clone(), "missing", &ids(&["t1"]))
            .await
            .unwrap();
        assert!(none.is_empty());
        let unrooted = HistoryContext {
            root: root.path().join("nowhere"),
        };
        let none = ClaudeHistory
            .shell_commands(unrooted, "conv-1", &ids(&["t1"]))
            .await
            .unwrap();
        assert!(none.is_empty());
    }

    #[tokio::test]
    async fn a_conversation_id_with_a_path_is_refused() {
        let root = tempfile::tempdir().unwrap();
        for id in ["../secret", "a/b", "", "a.b"] {
            let ctx = HistoryContext {
                root: root.path().to_owned(),
            };
            let refused = ClaudeHistory.shell_commands(ctx, id, &ids(&["t1"])).await;
            assert!(
                matches!(refused, Err(HarnessError::Failed { .. })),
                "{id}: {refused:?}"
            );
        }
    }
}

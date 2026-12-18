use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::files::{ReadError, read_external};
use super::jsonc::parse_jsonc;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_protocol::HarnessId;
use minicode_protocol::context::McpConnection;

pub fn guard(path: &Path, what: &str) -> Result<(), BackendError> {
    testing::require_contained(path).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("{what} refused to touch {}: {error}", path.display()),
        )
        .with_reason("outside_test_root")
    })
}

pub fn project_folders(project: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    let mut folder = Some(project);
    while let Some(dir) = folder {
        if home == Some(dir) || guard(dir, "the folder walk").is_err() {
            break;
        }
        folders.push(dir.to_owned());
        if dir.join(".git").exists() {
            break;
        }
        folder = dir.parent();
    }
    folders
}

pub fn read_text(path: &Path) -> Result<Option<String>, BackendError> {
    guard(path, "MCP discovery")?;
    match read_external(path) {
        Ok(bytes) => Ok(String::from_utf8(bytes).ok()),
        Err(error @ ReadError::LimitExceeded(_)) => Err(error.backend(path)),
        Err(ReadError::Io(_)) => Ok(None),
    }
}

pub fn read_json(path: &Path) -> Result<Option<Value>, BackendError> {
    Ok(read_text(path)?.and_then(|text| parse_jsonc(&text).ok()))
}

pub fn push_json_servers(
    out: &mut Vec<McpConnection>,
    harness: HarnessId,
    scope: &str,
    path: &Path,
    servers: &Map<String, Value>,
) {
    for (name, raw) in servers {
        let Value::Object(raw) = raw else {
            continue;
        };
        let transport = match raw.get("type") {
            Some(Value::String(kind)) => kind.clone(),
            _ if raw.contains_key("url") || raw.contains_key("serverUrl") => "http".to_owned(),
            _ => "stdio".to_owned(),
        };
        let enabled = raw.get("enabled") != Some(&Value::Bool(false))
            && raw.get("disabled") != Some(&Value::Bool(true));
        out.push(McpConnection {
            provider: harness,
            name: name.clone(),
            scope: scope.to_owned(),
            config_path: path.to_string_lossy().into_owned(),
            transport,
            enabled,
        });
    }
}

pub use minicode_kernel::{js_space, js_trim};

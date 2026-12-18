use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use minicode_harness::api::{
    CallEnd, EditGate, EditReceipt, GateCall, HarnessError, PatchRule, Written,
};
use minicode_harness::shared::gate_ops::{GateOp, patch_paths};
use minicode_harness::shared::gate_socket::{self, GateSocket};

const PACKAGE: &str = include_str!("assets/minicode-checkpoints/package.json");
const INDEX: &str = include_str!("assets/minicode-checkpoints/index.js");

pub(crate) struct CheckpointPlugin {
    pub dir: PathBuf,
    _socket: GateSocket,
}

impl Drop for CheckpointPlugin {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn refused(detail: impl std::fmt::Display) -> HarnessError {
    HarnessError::Spawn {
        message: format!("OpenCode's checkpoint plugin can't be set up: {detail}"),
    }
}

pub(crate) fn install(
    state_dir: &Path,
    edits: Arc<dyn EditGate>,
) -> Result<CheckpointPlugin, HarnessError> {
    let socket = gate_socket::start(
        state_dir,
        edits,
        Arc::new(|phase, event| vec![parse(phase, event)]),
    )
    .map_err(refused)?;
    let dir = state_dir.join(format!(
        "minicode-checkpoints-{}",
        uuid::Uuid::now_v7().as_simple()
    ));
    let quoted = |text: &str| Value::String(text.to_owned()).to_string();
    let index = INDEX
        .replace("__SOCKET__", &quoted(&socket.path.to_string_lossy()))
        .replace("__TOKEN__", &quoted(&socket.token));
    let plugin = CheckpointPlugin {
        dir: dir.clone(),
        _socket: socket,
    };
    minicode_platform::fs::ensure_private_dir(&dir).map_err(refused)?;
    for (name, content) in [("package.json", PACKAGE), ("index.js", index.as_str())] {
        let path = dir.join(name);
        let mut file = minicode_platform::fs::create_private_file(&path).map_err(refused)?;
        file.write_all(content.as_bytes()).map_err(refused)?;
        file.sync_all().map_err(refused)?;
        let read = std::fs::read(&path).map_err(refused)?;
        if read != content.as_bytes() {
            return Err(refused(format!(
                "{} changed after it was written",
                path.display()
            )));
        }
    }
    Ok(plugin)
}

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn input_path(input: &Value) -> Option<String> {
    text(input, "path").or_else(|| text(input, "filePath"))
}

fn parse(phase: &str, event: &Value) -> GateOp {
    let Some(call_id) = text(event, "id") else {
        return GateOp::None;
    };
    let tool = text(event, "tool").unwrap_or_default();
    let input = event.get("input").unwrap_or(&Value::Null);
    match phase {
        "before" => {
            let paths = match tool.as_str() {
                "patch" => patch_paths(&text(input, "patchText").unwrap_or_default()),
                _ => input_path(input).into_iter().collect(),
            };
            GateOp::Before(GateCall { call_id, paths })
        }
        "after" => {
            if event.get("status").and_then(Value::as_str) != Some("completed") {
                return GateOp::Closed {
                    call_id,
                    end: CallEnd::Failed,
                };
            }
            let files = event
                .pointer("/result/metadata/files")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let receipts = match tool.as_str() {
                "write" => input_path(input)
                    .map(|path| EditReceipt {
                        path,
                        original: None,
                        written: match text(input, "content") {
                            Some(content) => Written::Text {
                                content,
                                rule: PatchRule::OpenCodeNormalized,
                            },
                            None => Written::Unknown,
                        },
                    })
                    .into_iter()
                    .collect(),
                "edit" => input_path(input)
                    .map(|path| EditReceipt {
                        path,
                        original: None,
                        written: match files.first().and_then(|file| text(file, "patch")) {
                            Some(patch) => Written::Patch {
                                patch,
                                rule: PatchRule::OpenCodeNormalized,
                            },
                            None => Written::Unknown,
                        },
                    })
                    .into_iter()
                    .collect(),
                _ => files
                    .iter()
                    .filter_map(|file| {
                        let path = text(file, "file")?;
                        let written = if text(file, "status").as_deref() == Some("deleted") {
                            Written::Deleted
                        } else {
                            match text(file, "patch") {
                                Some(diff) => Written::DisplayDiff { diff },
                                None => Written::Unknown,
                            }
                        };
                        Some(EditReceipt {
                            path,
                            original: None,
                            written,
                        })
                    })
                    .collect(),
            };
            GateOp::After { call_id, receipts }
        }
        _ => GateOp::None,
    }
}

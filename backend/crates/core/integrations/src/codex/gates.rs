use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

use super::probe;
use super::protocol::initialize_params;
use minicode_harness::api::{
    EditGate, EditReceipt, GATE_TIMEOUT_S, GateCall, HOOKS_PROBE_ENV, Written,
};
use minicode_harness::shared::gate_ops::{self, GateOp};
use minicode_harness::shared::gate_socket::{self, GateSocket};
use minicode_harness::shared::jsonrpc::{RpcClient, with_timeout};
use minicode_harness::shared::rpc_child::{RpcPipes, copy_out, serve, spawn_rpc};
use minicode_kernel::{EnvMap, GuardConfig};
use minicode_platform::process::CommandSpec;

pub(crate) const SOCKET_ENV: &str = "MINICODE_GATE_SOCKET";

const PRE_KEY: &str = "/<session-flags>/config.toml:pre_tool_use:0:0";
const POST_KEY: &str = "/<session-flags>/config.toml:post_tool_use:0:0";

const TRUST_PROBE_TIMEOUT: Duration = Duration::from_secs(15);

fn shell_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn toml_string(text: &str) -> String {
    Value::String(text.to_owned()).to_string()
}

fn hook_args(helper: &Path) -> Vec<String> {
    let hook = |event: &str, phase: &str| {
        let command = format!(
            "{} checkpoint-gate --phase {phase}",
            shell_quoted(&helper.to_string_lossy())
        );
        format!(
            "hooks.{event}=[{{matcher=\"apply_patch\",hooks=[{{type=\"command\",command={},async=false,timeout={GATE_TIMEOUT_S}}}]}}]",
            toml_string(&command)
        )
    };
    vec![
        "-c".into(),
        hook("PreToolUse", "pre"),
        "-c".into(),
        hook("PostToolUse", "post"),
    ]
}

fn trust_arg(hashes: &BTreeMap<String, String>) -> String {
    let entries: Vec<String> = hashes
        .iter()
        .map(|(key, hash)| {
            format!(
                "{}={{enabled=true,trusted_hash={}}}",
                toml_string(key),
                toml_string(hash)
            )
        })
        .collect();
    format!("hooks.state={{{}}}", entries.join(","))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TrustKey {
    binary: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
    helper: PathBuf,
}

static TRUST: LazyLock<Mutex<HashMap<TrustKey, BTreeMap<String, String>>>> =
    LazyLock::new(Mutex::default);

async fn hashes(
    binary: &Path,
    helper: &Path,
    cwd: &Path,
    env: &EnvMap,
    guard: &GuardConfig,
) -> Result<BTreeMap<String, String>, String> {
    let meta = std::fs::metadata(binary).map_err(|error| error.to_string())?;
    let key = TrustKey {
        binary: binary.to_path_buf(),
        len: meta.len(),
        modified: meta.modified().ok(),
        helper: helper.to_path_buf(),
    };
    if let Some(found) = TRUST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
    {
        return Ok(found.clone());
    }
    let mut args = hook_args(helper);
    args.push("app-server".into());
    let mut env = env.clone();
    env.0.insert(HOOKS_PROBE_ENV.into(), "1".into());
    let spec = CommandSpec {
        program: binary.to_path_buf(),
        args: args.into_iter().map(Into::into).collect(),
        cwd: cwd.to_path_buf(),
        env,
    };
    let (mut child, pipes) =
        spawn_rpc(spec, guard, probe::options("codex-hooks")).map_err(|error| error.to_string())?;
    let result = match pipes {
        Some(RpcPipes {
            rpc,
            incoming,
            stdout,
        }) => {
            let copy = copy_out(&mut child.stdout, stdout);
            let run = serve(&rpc, incoming, copy, list(&rpc, cwd), json!({}));
            match tokio::time::timeout(TRUST_PROBE_TIMEOUT, run).await {
                Ok(result) => result,
                Err(_) => Err(format!(
                    "Codex didn't list its hooks within {} s (codex_hooks_probe_timeout={} s)",
                    TRUST_PROBE_TIMEOUT.as_secs(),
                    TRUST_PROBE_TIMEOUT.as_secs()
                )),
            }
        }
        None => Err("Codex started without a stdin pipe".into()),
    };
    child.terminate().await;
    let found = result?;
    TRUST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key, found.clone());
    Ok(found)
}

async fn call(rpc: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    let call = rpc
        .call(method, params)
        .map_err(|error| error.to_string())?;
    with_timeout(call, method, TRUST_PROBE_TIMEOUT)
        .await
        .map_err(|error| error.to_string())
}

async fn list(rpc: &RpcClient, cwd: &Path) -> Result<BTreeMap<String, String>, String> {
    call(rpc, "initialize", initialize_params()).await?;
    rpc.notify("initialized", None)
        .map_err(|error| error.to_string())?;
    let listed = call(rpc, "hooks/list", json!({"cwds": [cwd.to_string_lossy()]})).await?;
    let mut found = BTreeMap::new();
    let entries = listed
        .pointer("/data/0/hooks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for entry in entries {
        let key = entry.get("key").and_then(Value::as_str).unwrap_or_default();
        if key != PRE_KEY && key != POST_KEY {
            continue;
        }
        if let Some(hash) = entry.get("currentHash").and_then(Value::as_str) {
            found.insert(key.to_owned(), hash.to_owned());
        }
    }
    if found.len() != 2 {
        return Err(format!(
            "Codex's hooks/list didn't list the checkpoint hooks ({PRE_KEY}, {POST_KEY})"
        ));
    }
    Ok(found)
}

pub(crate) struct CodexGates {
    edits: Arc<dyn EditGate>,
    root: PathBuf,
    diffs: Arc<Mutex<TurnDiffs>>,
    _socket: GateSocket,
}

#[derive(Default)]
struct TurnDiffs {
    received: u64,
    latest: HashMap<String, (u64, String)>,
    received_at_pre: HashMap<String, (String, u64)>,
}

impl TurnDiffs {
    fn record(&mut self, turn: &str, diff: &str) {
        self.received += 1;
        self.latest
            .insert(turn.to_owned(), (self.received, diff.to_owned()));
    }

    fn ended(&mut self, turn: &str) {
        self.latest.remove(turn);
        self.received_at_pre
            .retain(|_, (of_turn, _)| of_turn != turn);
    }

    fn before(&mut self, call_id: &str, turn: Option<&str>) {
        if let Some(turn) = turn {
            self.received_at_pre
                .insert(call_id.to_owned(), (turn.to_owned(), self.received));
        }
    }

    fn after(&mut self, call_id: &str, turn: Option<&str>) -> Option<String> {
        let since_pre = self.received_at_pre.remove(call_id).map(|(_, seen)| seen);
        let (received, diff) = self.latest.get(turn?)?;
        since_pre
            .is_none_or(|seen| *received > seen)
            .then(|| diff.clone())
    }
}

pub(crate) struct Launch {
    pub gates: Arc<CodexGates>,
    pub args: Vec<String>,
    pub socket: PathBuf,
}

pub(crate) async fn launch(
    edits: Arc<dyn EditGate>,
    state_dir: &Path,
    binary: &Path,
    cwd: &Path,
    env: &EnvMap,
    guard: &GuardConfig,
) -> Option<Launch> {
    let helper = guard.guard_exe.clone();
    let hashes = match hashes(binary, &helper, cwd, env, guard).await {
        Ok(hashes) => hashes,
        Err(reason) => {
            tracing::warn!(
                event = "checkpoints.gate_missing",
                subsystem = "codex",
                %reason,
                "Codex runs without checkpoint gates"
            );
            return None;
        }
    };
    let diffs: Arc<Mutex<TurnDiffs>> = Arc::default();
    let root = repository_root(cwd);
    let parse = {
        let (diffs, root) = (Arc::clone(&diffs), root.clone());
        Arc::new(move |phase: &str, input: &Value| parse(phase, input, &diffs, &root))
    };
    let socket = match gate_socket::start(state_dir, Arc::clone(&edits), parse) {
        Ok(socket) => socket,
        Err(error) => {
            tracing::warn!(
                event = "checkpoints.gate_missing",
                subsystem = "codex",
                reason = %error,
                "Codex runs without checkpoint gates"
            );
            return None;
        }
    };
    let mut args = hook_args(&helper);
    args.push("-c".into());
    args.push(trust_arg(&hashes));
    Some(Launch {
        socket: socket.path.clone(),
        gates: Arc::new(CodexGates {
            edits,
            root,
            diffs,
            _socket: socket,
        }),
        args,
    })
}

impl CodexGates {
    pub(crate) fn turn_diff(&self, params: &Value) {
        let (Some(turn), Some(diff)) = (
            params.get("turnId").and_then(Value::as_str),
            params.get("diff").and_then(Value::as_str),
        ) else {
            return;
        };
        self.diffs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .record(turn, diff);
        let receipts = receipts(diff, &self.root);
        let edits = Arc::clone(&self.edits);
        tokio::spawn(async move { edits.receipts(receipts).await });
    }

    pub(crate) fn turn_ended(&self, params: &Value) {
        let turn = params
            .pointer("/turn/id")
            .or_else(|| params.get("turnId"))
            .and_then(Value::as_str);
        if let Some(turn) = turn {
            self.diffs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .ended(turn);
        }
    }
}

fn repository_root(cwd: &Path) -> PathBuf {
    cwd.ancestors()
        .find(|folder| folder.join(".git").exists())
        .unwrap_or(cwd)
        .to_path_buf()
}

fn receipts(diff: &str, root: &Path) -> Vec<EditReceipt> {
    let mut sections: Vec<String> = Vec::new();
    for line in diff.split_inclusive('\n') {
        if line.starts_with("diff --git ") || sections.is_empty() {
            sections.push(String::new());
        }
        if let Some(section) = sections.last_mut() {
            section.push_str(line);
        }
    }
    sections
        .into_iter()
        .filter_map(|section| {
            let header = |prefix: &str| {
                section
                    .lines()
                    .find_map(|line| line.strip_prefix(prefix))
                    .map(|path| path.trim_end_matches('\r').to_owned())
            };
            let path = match header("+++ ") {
                Some(path) if path != "/dev/null" => path,
                _ => header("--- ")?,
            };
            let path = path
                .strip_prefix("a/")
                .or_else(|| path.strip_prefix("b/"))
                .unwrap_or(&path)
                .to_owned();
            if path == "/dev/null" {
                return None;
            }
            Some(EditReceipt {
                path: root.join(path).to_string_lossy().into_owned(),
                original: None,
                written: Written::TurnDiff { diff: section },
            })
        })
        .collect()
}

fn parse(phase: &str, input: &Value, diffs: &Mutex<TurnDiffs>, root: &Path) -> Vec<GateOp> {
    let text = |key: &str| input.get(key).and_then(Value::as_str);
    if text("tool_name") != Some("apply_patch") {
        return Vec::new();
    }
    let Some(call_id) = text("tool_use_id").map(str::to_owned) else {
        return Vec::new();
    };
    let patch = input
        .pointer("/tool_input/command")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let paths = gate_ops::patch_paths(patch);
    match phase {
        "pre" => {
            diffs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .before(&call_id, text("turn_id"));
            vec![GateOp::Before(GateCall { call_id, paths })]
        }
        "post" => {
            let latest = diffs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .after(&call_id, text("turn_id"));
            let pending = paths
                .into_iter()
                .map(|path| EditReceipt {
                    path,
                    original: None,
                    written: Written::TurnDiff {
                        diff: String::new(),
                    },
                })
                .collect();
            let mut ops = vec![GateOp::After {
                call_id,
                receipts: pending,
            }];
            if let Some(diff) = latest {
                ops.push(GateOp::Receipts(receipts(&diff, root)));
            }
            ops
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str =
        "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-one\n+two\n*** End Patch\n";

    fn diff(line: &str) -> String {
        format!(
            "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-zero\n+{line}\n"
        )
    }

    fn hook(phase: &str, call_id: &str, diffs: &Mutex<TurnDiffs>) -> Option<String> {
        let input = json!({
            "tool_name": "apply_patch", "tool_use_id": call_id, "turn_id": "turn-1",
            "tool_input": { "command": PATCH },
        });
        let ops = parse(phase, &input, diffs, Path::new("/repo"));
        ops.into_iter().find_map(|op| match op {
            GateOp::Receipts(receipts) => {
                receipts
                    .into_iter()
                    .find_map(|receipt| match receipt.written {
                        Written::TurnDiff { diff } => Some(diff),
                        _ => None,
                    })
            }
            _ => None,
        })
    }

    #[test]
    fn a_post_hook_before_its_own_turn_diff_hands_over_no_older_diff_of_the_same_file() {
        let diffs = Mutex::new(TurnDiffs::default());
        hook("pre", "call-1", &diffs);
        diffs.lock().unwrap().record("turn-1", &diff("one"));
        assert_eq!(hook("post", "call-1", &diffs), Some(diff("one")));

        hook("pre", "call-2", &diffs);
        assert_eq!(
            hook("post", "call-2", &diffs),
            None,
            "the second edit's post hook took the diff from before its patch"
        );

        hook("pre", "call-3", &diffs);
        diffs.lock().unwrap().record("turn-1", &diff("three"));
        assert_eq!(hook("post", "call-3", &diffs), Some(diff("three")));
    }
}

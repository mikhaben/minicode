use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio_util::sync::CancellationToken;

use super::gate_ops::{self, GateOp};
use crate::api::EditGate;

const MAX_REQUEST_BYTES: u64 = 24 * 1024 * 1024;

pub struct GateSocket {
    pub path: PathBuf,
    pub token: String,
    token_file: PathBuf,
    stop: CancellationToken,
}

impl Drop for GateSocket {
    fn drop(&mut self) {
        self.stop.cancel();
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(&self.token_file);
    }
}

pub type Parse = dyn Fn(&str, &Value) -> Vec<GateOp> + Send + Sync;

pub fn start(
    state_dir: &Path,
    edits: Arc<dyn EditGate>,
    parse: Arc<Parse>,
) -> std::io::Result<GateSocket> {
    let id = uuid::Uuid::now_v7().as_simple().to_string();
    let path = state_dir.join(format!("gate-{}.sock", &id[..16]));
    let token_file = state_dir.join(format!("gate-{}.token", &id[..16]));
    let token = uuid::Uuid::new_v4().as_simple().to_string();
    let listener = UnixListener::bind(&path)?;
    minicode_platform::user_files::set_mode(&path, 0o600)?;
    {
        use std::io::Write;
        let mut file = minicode_platform::fs::create_private_file(&token_file)?;
        file.write_all(token.as_bytes())?;
        file.sync_all()?;
    }
    let stop = CancellationToken::new();
    let socket = GateSocket {
        path,
        token: token.clone(),
        token_file,
        stop: stop.clone(),
    };
    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                () = stop.cancelled() => return,
                accepted = listener.accept() => accepted,
            };
            let Ok((stream, _)) = accepted else {
                continue;
            };
            let (edits, parse, token) = (Arc::clone(&edits), Arc::clone(&parse), token.clone());
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut line = String::new();
                let mut reader = BufReader::new(read.take(MAX_REQUEST_BYTES));
                if reader.read_line(&mut line).await.is_err() {
                    return;
                }
                let request: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                let ok = request.get("token").and_then(Value::as_str) == Some(token.as_str());
                if ok {
                    let phase = request.get("phase").and_then(Value::as_str).unwrap_or("");
                    let input = request.get("input").unwrap_or(&Value::Null);
                    for op in parse(phase, input) {
                        gate_ops::run(&*edits, op).await;
                    }
                }
                let mut answer = json!({"ok": ok}).to_string();
                answer.push('\n');
                let _ = write.write_all(answer.as_bytes()).await;
            });
        }
    });
    Ok(socket)
}

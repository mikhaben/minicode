pub mod attachments;
pub mod background;
pub mod driver;
pub mod envelope;
pub mod files;
pub mod gate_ops;
pub mod gate_socket;
pub mod http_sse;
pub mod json;
pub mod jsonc;
pub mod jsonl;
pub mod jsonrpc;
pub mod keychain;
pub mod line_client;
pub mod mcp;
pub mod objectives;
pub mod output_tail;
pub mod questions;
pub mod rpc_child;
pub mod slot_files;
pub mod sse;
pub mod task_list;
pub mod text_run;

use crate::api::HarnessError;
use minicode_platform::process::ProcessError;

pub fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn spawn_error(error: ProcessError) -> HarnessError {
    match error {
        ProcessError::Refused(refused) => HarnessError::Refused(refused),
        other => HarnessError::Spawn {
            message: other.to_string(),
        },
    }
}

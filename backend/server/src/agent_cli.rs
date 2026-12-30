mod devices;
mod jobs;

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use minicode_client::{
    CallError, Client, ClientOptions, ConnectError, Endpoint, FrameObserver, Observed,
};
use minicode_harness::api::{CLI_ENDPOINT_ENV, CLI_TOKEN_ENV};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::agent::{AgentCall, AgentCallParams, AgentErrorCode, AgentReply};
use minicode_protocol::{ByeReason, ClientKind};
use serde_json::{Map, Value, json};
use tokio::sync::Notify;

const USAGE: &str = "minicode-cli: Minicode's command line for the agent of a Minicode session.

  minicode-cli help                    what this session can do, with an example each
  minicode-cli help <group>            a group's commands (help sessions)
  minicode-cli help <command>          one command's fields
  minicode-cli jobs --help             queue and run builds locally or on another machine
  minicode-cli devices --help          open and control an iOS simulator locally or on another machine
  minicode-cli <command> [--<field> <value>]...
      --<field>-file <path|->          read a text field from a file, or stdin with -
      --json '<object>'                every field at once (--input <file|-> reads it)
      --request-id <id>                a retry with the same id never runs twice

Each call prints one JSON line: {\"ok\":true,\"result\":...} with exit 0, or
{\"ok\":false,\"code\":...,\"error\":...} with exit 1, the error naming what would work.
Input is at most 256 KiB. This shell is outside a Minicode session's turn:
MINICODE_CLI_ENDPOINT and MINICODE_CLI_TOKEN are set only inside one.";

const MAX_INPUT: usize = 262_144;
const MAX_RESPONSE: usize = 4_000_000;
const CONNECT: Duration = Duration::from_secs(3);
const READ: Duration = Duration::from_secs(40);
const WORKTREE_READ: Duration = Duration::from_secs(600);
const REQUEST_ID_CHARS: usize = 128;

pub const NAME: &str = "minicode-cli";

pub fn main(args: Vec<OsString>) -> ExitCode {
    if args.first().and_then(|arg| arg.to_str()) == Some(minicode_platform::process::held::HELD_ARG)
    {
        return ExitCode::from(minicode_platform::process::held::run_held(&args[1..]));
    }
    if args.first().and_then(|arg| arg.to_str())
        == Some(minicode_platform::process::relay::RELAY_ARG)
    {
        return ExitCode::from(minicode_platform::process::relay::run_relay());
    }
    if args.first().and_then(|arg| arg.to_str()) == Some("jobs") {
        return jobs::main(args[1..].to_vec());
    }
    if args.first().and_then(|arg| arg.to_str()) == Some("devices") {
        return devices::main(args[1..].to_vec());
    }
    let (output, code) = reply(args);
    let mut out = io::stdout().lock();
    if writeln!(out, "{output}")
        .and_then(|()| out.flush())
        .is_err()
    {
        return ExitCode::from(1);
    }
    ExitCode::from(code)
}

fn reply(args: Vec<OsString>) -> (String, u8) {
    let parsed = match parse(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            let output = json!({
                "ok": false,
                "requestId": null,
                "error": error,
                "code": "invalid_input",
            });
            return (output.to_string(), 1);
        }
    };
    let (action, input, request_id) = match parsed {
        Parsed::Help => ("help".to_owned(), Map::new(), new_request_id()),
        Parsed::Call {
            action,
            input,
            request_id,
        } => (action, input, request_id),
    };
    let endpoint = std::env::var_os(CLI_ENDPOINT_ENV);
    let token = std::env::var(CLI_TOKEN_ENV).ok();
    if action == "help" && (endpoint.is_none() || token.is_none()) {
        return (USAGE.to_owned(), 0);
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let failure =
                Failure::blocked("client_failed", format!("Cannot start the client: {error}"));
            return (failure.output(&request_id), 1);
        }
    };
    let sent = runtime.block_on(send(action, input, &request_id, endpoint, token));
    match sent {
        Ok(reply) => {
            let ok = reply.get("ok") == Some(&Value::Bool(true));
            (
                retry_hint(reply, &request_id).to_string(),
                if ok { 0 } else { 1 },
            )
        }
        Err(failure) => (failure.output(&request_id), 1),
    }
}

enum Parsed {
    Help,
    Call {
        action: String,
        input: Map<String, Value>,
        request_id: String,
    },
}

fn parse(args: Vec<OsString>) -> Result<Parsed, String> {
    let args: Vec<String> = args
        .into_iter()
        .map(|arg| {
            arg.into_string()
                .map_err(|_| "Arguments must be UTF-8 text".to_owned())
        })
        .collect::<Result<_, _>>()?;
    let is_help = |value: &str| matches!(value, "help" | "--help" | "-h");
    let words = args.iter().take_while(|arg| !arg.starts_with('-')).count();
    let Some(first) = args.first() else {
        return Ok(Parsed::Help);
    };
    if first.starts_with('-') && !is_help(first) {
        return Err(
            "Expected a command first, e.g. minicode-cli sessions list. Run minicode-cli \
                    help."
                .to_owned(),
        );
    }
    let (action, mut at) = if is_help(first) {
        ("help".to_owned(), words.max(1))
    } else if !first.contains('.') && words >= 2 {
        (format!("{first}.{}", args[1]), 2)
    } else {
        (first.clone(), 1)
    };
    let mut fields = Map::new();
    if action == "help" && at > 1 {
        fields.insert("command".to_owned(), Value::String(args[1..at].join(" ")));
    }
    if at < words {
        return Err(format!(
            "Unexpected argument: {}. Pass fields as --<field> <value>; run minicode-cli help \
             {}.",
            args[at],
            action.replace('.', " ")
        ));
    }
    let mut base = None;
    let mut request_id = None;
    let mut stdin_used = false;
    let mut read_stdin = || {
        if std::mem::replace(&mut stdin_used, true) {
            return Err("Only one field or input can read stdin".to_owned());
        }
        read_capped(io::stdin().lock())
    };
    while at < args.len() {
        let flag = &args[at];
        at += 1;
        if is_help(flag) {
            let mut input = Map::new();
            if action != "help" {
                input.insert("command".to_owned(), Value::String(action.clone()));
            }
            return Ok(Parsed::Call {
                action: "help".to_owned(),
                input,
                request_id: new_request_id(),
            });
        }
        let Some(name) = flag.strip_prefix("--") else {
            return Err(format!(
                "Unexpected argument: {flag}. Pass fields as --<field> <value>; run minicode-cli \
                 help {}.",
                action.replace('.', " ")
            ));
        };
        let (name, inline) = match name.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (name, None),
        };
        let value = match inline {
            Some(value) => Some(value),
            None if args.get(at).is_some_and(|next| !next.starts_with("--")) => {
                at += 1;
                Some(args[at - 1].clone())
            }
            None => None,
        };
        match name {
            "request-id" => {
                request_id = Some(value.ok_or("Missing value for --request-id")?);
            }
            "json" | "input" => {
                if base.is_some() {
                    return Err("Supply only one of --json and --input".to_owned());
                }
                let value = value.ok_or_else(|| format!("Missing value for --{name}"))?;
                let raw = if name == "json" {
                    capped(value.as_bytes().to_vec(), value.len())?
                } else if value == "-" {
                    read_stdin()?
                } else {
                    read_file(&value)?
                };
                base = Some(object(&raw)?);
            }
            _ => {
                let (field, from_file) = match name.strip_suffix("-file") {
                    Some(field) => (camel(field), true),
                    None => (camel(name), false),
                };
                if !valid_field(&field) {
                    return Err(format!(
                        "Unknown option --{name}. Fields are --<field> <value>, as help lists \
                         them."
                    ));
                }
                let value = match (from_file, value) {
                    (true, Some(path)) if path == "-" => Value::String(read_stdin()?),
                    (true, Some(path)) => Value::String(read_file(&path)?),
                    (true, None) => return Err(format!("Missing path for --{name}")),
                    (false, Some(value)) => Value::String(value),
                    (false, None) => Value::Bool(true),
                };
                fields.insert(field, value);
            }
        }
    }
    let request_id = request_id.unwrap_or_else(new_request_id);
    if !valid_request_id(&request_id) {
        return Err("Request IDs need 1-128 characters: letters, digits, - and _".to_owned());
    }
    let mut input = base.unwrap_or_default();
    input.extend(fields);
    Ok(Parsed::Call {
        action,
        input,
        request_id,
    })
}

fn camel(name: &str) -> String {
    let mut parts = name.split('-');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

fn valid_field(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric())
}

fn read_file(path: &str) -> Result<String, String> {
    let file = File::open(path).map_err(|error| format!("Cannot read {path}: {error}"))?;
    read_capped(file)
}

fn read_capped(mut source: impl Read) -> Result<String, String> {
    let mut kept = Vec::new();
    let mut total = 0;
    let mut chunk = [0_u8; 64 * 1024];
    loop {
        let read = match source.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(format!("Cannot read the input: {error}")),
        };
        total += read;
        if total <= MAX_INPUT {
            kept.extend_from_slice(&chunk[..read]);
        }
    }
    capped(kept, total)
}

fn capped(bytes: Vec<u8>, total: usize) -> Result<String, String> {
    if total > MAX_INPUT {
        return Err(format!(
            "Input exceeds 256 KiB: agent_input_bytes={MAX_INPUT}, asked for {total}"
        ));
    }
    String::from_utf8(bytes).map_err(|_| "Input is not valid UTF-8".to_owned())
}

fn object(raw: &str) -> Result<Map<String, Value>, String> {
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(input)) => Ok(input),
        Ok(_) => Err("Input must be a JSON object".to_owned()),
        Err(error) => Err(format!(
            "Invalid JSON: {error}. Pass one JSON object, e.g. --json '{{\"sessionId\":\"...\"}}', \
             or each field as --<field> <value>."
        )),
    }
}

fn new_request_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn valid_request_id(id: &str) -> bool {
    (1..=REQUEST_ID_CHARS).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

struct Failure {
    code: AgentErrorCode,
    error: String,
    reason: Option<String>,
}

impl Failure {
    fn blocked(reason: &str, error: String) -> Failure {
        Failure {
            code: AgentErrorCode::Blocked,
            error,
            reason: Some(reason.to_owned()),
        }
    }

    fn after(sent: bool, error: String) -> Failure {
        if sent {
            Failure {
                code: AgentErrorCode::Uncertain,
                error,
                reason: None,
            }
        } else {
            Failure::blocked("no_reply", error)
        }
    }

    fn output(&self, request_id: &str) -> String {
        let mut output = json!({
            "ok": false,
            "error": self.error,
            "requestId": request_id,
            "code": self.code,
        });
        if let Some(reason) = &self.reason {
            output["data"] = json!({ "reason": reason });
        }
        retry_hint(output, request_id).to_string()
    }
}

fn retry_hint(mut reply: Value, request_id: &str) -> Value {
    if reply["code"] == "uncertain" {
        reply["next"] = Value::String(format!(
            "Retry with the same --request-id {request_id}; it never runs twice."
        ));
    }
    reply
}

async fn send(
    action: String,
    input: Map<String, Value>,
    request_id: &str,
    endpoint: Option<OsString>,
    token: Option<String>,
) -> Result<Value, Failure> {
    let endpoint = endpoint.ok_or_else(|| {
        Failure::blocked("no_endpoint", format!(
            "{CLI_ENDPOINT_ENV} is not set: no Minicode app connection. Start this agent turn in \
             Minicode."
        ))
    })?;
    let token = token.ok_or_else(|| {
        Failure::blocked(
            "no_credential",
            format!(
                "{CLI_TOKEN_ENV} is not set: no Minicode session credential. Start the agent from \
             Minicode."
            ),
        )
    })?;
    let socket = PathBuf::from(endpoint);
    if !socket.is_absolute() || !is_socket(&socket) {
        return Err(Failure::blocked(
            "invalid_endpoint",
            format!(
                "Invalid Minicode endpoint: {CLI_ENDPOINT_ENV} must be the absolute path of the \
             daemon's socket, not {}",
                socket.display()
            ),
        ));
    }
    let sent = Arc::new(AtomicBool::new(false));
    let received = Arc::new(Notify::new());
    let observer: FrameObserver = {
        let (sent, received) = (Arc::clone(&sent), Arc::clone(&received));
        Arc::new(move |frame: Observed<'_>| match frame {
            Observed::Sent(text) if is_agent_call(text) => sent.store(true, Ordering::SeqCst),
            Observed::Received(_) | Observed::Reassembled(_) => received.notify_one(),
            _ => {}
        })
    };
    let options = ClientOptions {
        id: format!("minicode-cli-{}", uuid::Uuid::new_v4()),
        kind: ClientKind::Agent,
        name: "minicode-cli".to_owned(),
        app: None,
        device: None,
        version: None,
        stamp: None,
        grant: Some(token),
        features: Vec::new(),
        observer: Some(observer),
    };
    let unreachable = |error: String| {
        Failure::blocked(
            "unreachable",
            format!(
                "Cannot connect to Minicode at {}: {error}. The app may have restarted, or this \
             agent's sandbox may be blocking its socket.",
                socket.display()
            ),
        )
    };
    let client = match tokio::time::timeout(
        CONNECT,
        Client::connect(Endpoint::Socket(socket.clone()), options),
    )
    .await
    {
        Err(_) => return Err(unreachable("timed out".to_owned())),
        Ok(Err(ConnectError::Refused {
            reason: ByeReason::GrantRefused,
            message,
            ..
        })) => {
            return Err(Failure {
                code: AgentErrorCode::Unauthorized,
                error: message,
                reason: None,
            });
        }
        Ok(Err(error)) => return Err(unreachable(error.to_string())),
        Ok(Ok(client)) => client,
    };
    let patience = patience_for(&action, &input);
    let params = AgentCallParams {
        action,
        input,
        request_id: request_id.to_owned(),
    };
    let call = client.call::<AgentCall>(params);
    tokio::pin!(call);
    let answered = loop {
        tokio::select! {
            answered = &mut call => break answered,
            () = received.notified() => {}
            () = tokio::time::sleep(patience) => {
                let sent = sent.load(Ordering::SeqCst);
                return Err(Failure::after(
                    sent,
                    format!(
                        "No reply from Minicode: timed out, agent_reply_secs={}",
                        patience.as_secs()
                    ),
                ));
            }
        }
    };
    let sent = sent.load(Ordering::SeqCst);
    match answered {
        Ok(reply) => checked(reply, request_id),
        Err(CallError::Server(error)) => Err(refused(error)),
        Err(error) => Err(Failure::after(
            sent,
            format!("No reply from Minicode: {error}"),
        )),
    }
}

fn checked(mut reply: AgentReply, request_id: &str) -> Result<Value, Failure> {
    let uncertain = |error: &str| Failure {
        code: AgentErrorCode::Uncertain,
        error: error.to_owned(),
        reason: None,
    };
    if reply.request_id != request_id {
        return Err(uncertain("Minicode returned a mismatched request ID"));
    }
    if !reply.ok && reply.code.is_none() {
        reply.code = Some(AgentErrorCode::Blocked);
    }
    let value = serde_json::to_value(&reply)
        .map_err(|_| uncertain("Minicode returned an invalid response"))?;
    let bytes = value.to_string().len();
    if bytes > MAX_RESPONSE {
        return Err(uncertain(&format!(
            "Minicode response is too large: agent_response_bytes={MAX_RESPONSE}, asked for \
             {bytes}"
        )));
    }
    Ok(value)
}

fn refused(error: BackendError) -> Failure {
    let code = if error.uncertain {
        AgentErrorCode::Uncertain
    } else {
        match error.code {
            ErrorCode::Forbidden => AgentErrorCode::Unauthorized,
            ErrorCode::BadRequest => AgentErrorCode::InvalidInput,
            ErrorCode::LimitExceeded => AgentErrorCode::Limit,
            _ => AgentErrorCode::Blocked,
        }
    };
    let reason = (code == AgentErrorCode::Blocked).then(|| {
        error
            .reason
            .unwrap_or_else(|| error.code.as_str().to_owned())
    });
    Failure {
        code,
        error: error.message,
        reason,
    }
}

pub fn patience(action: &str) -> Duration {
    match action {
        "worktrees.create" | "worktrees.remove" => WORKTREE_READ,
        _ => READ,
    }
}

pub fn patience_for(action: &str, input: &Map<String, Value>) -> Duration {
    if action == "sessions.start" && input.contains_key("on") {
        return WORKTREE_READ;
    }
    patience(action)
}

fn is_agent_call(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|frame| {
        frame.get("t").and_then(Value::as_str) == Some("req")
            && frame.get("method").and_then(Value::as_str) == Some("agent.call")
    })
}

fn is_socket(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.file_type().is_socket())
}

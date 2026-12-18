use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;

pub const SCENARIO_ENV: &str = "MINICODE_FAKE_SCENARIO";
pub const CATALOG_SCENARIO_ENV: &str = "MINICODE_FAKE_CATALOG_SCENARIO";

pub const CATALOG_LOG_ENV: &str = "MINICODE_FAKE_CATALOG_LOG";
pub const LOG_ENV: &str = "MINICODE_FAKE_LOG";
pub const LOGGED_ENV_ENV: &str = "MINICODE_FAKE_LOG_ENV";
pub const LOG_CWD_ENV: &str = "MINICODE_FAKE_LOG_CWD";
pub const VERSION_ENV: &str = "MINICODE_FAKE_VERSION";
pub(crate) const ID_PLACEHOLDER: &str = "$id";
const MESSAGE_PLACEHOLDER: &str = "$message";

pub fn for_name(base: &str, name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("{base}_{name}")
}
pub const MISMATCH_EXIT: i32 = 97;
pub(crate) const GRANDCHILD_LIFETIME: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    ExpectArgsContain(Vec<String>),
    ExpectStdin(Value),
    ExpectStdinText(String),
    BindStdinUuid(String),
    Emit(Box<RawValue>),
    EmitText(String),
    EchoMessage(Value),
    Respond(Box<RawValue>),
    Exit(i32),
    IgnoreSigterm {},
    SpawnGrandchild {
        #[serde(default)]
        setsid: bool,
    },
    KillGrandchildren {},
    ReadStdinLines(u64),
    Pause(String),
    HttpListen {
        ready_line: String,
    },
    ExpectHttp(ExpectHttp),
    HttpRespond {
        status: u16,
        #[serde(default)]
        body: Option<Box<RawValue>>,
    },
    HttpRejectUnauthenticated {},
    SseWait {
        path: String,
    },
    SseEmit(Box<RawValue>),
    SseClose {},
    SseHold {},
    WriteHomeFile {
        path: PathBuf,
        text: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectHttp {
    pub method: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub query: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
    pub auth: HttpAuth,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HttpAuth {
    None(NoAuth),
    Basic {
        basic_user: String,
        password_env: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoAuth {
    None,
}

#[derive(Debug, thiserror::Error)]
pub enum ScenarioError {
    #[error("cannot read {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("line {line_no}: {message}")]
    Step { line_no: usize, message: String },
}

pub fn parse(text: &str) -> Result<Vec<Step>, ScenarioError> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| {
            serde_json::from_str(line).map_err(|e| ScenarioError::Step {
                line_no: index + 1,
                message: e.to_string(),
            })
        })
        .collect()
}

pub(crate) fn stdin_line_limit(steps: &[Step]) -> Option<u64> {
    match steps.first() {
        Some(Step::ReadStdinLines(lines)) => Some(*lines),
        _ => None,
    }
}

pub fn load(path: &Path) -> Result<Vec<Step>, ScenarioError> {
    let text = std::fs::read_to_string(path).map_err(|source| ScenarioError::Read {
        path: path.to_owned(),
        source,
    })?;
    parse(&text)
}

pub(crate) fn is_context_request(line: &Value) -> bool {
    line["type"] == "control_request" && line["request"]["subtype"] == "get_context_usage"
}

pub(crate) fn json_subset(pattern: &Value, actual: &Value) -> bool {
    match (pattern, actual) {
        (Value::Object(want), Value::Object(got)) => want
            .iter()
            .all(|(key, value)| got.get(key).is_some_and(|g| json_subset(value, g))),
        (Value::Array(want), Value::Array(got)) => {
            want.len() == got.len() && want.iter().zip(got).all(|(w, g)| json_subset(w, g))
        }
        _ => pattern == actual,
    }
}

pub fn args_contain(args: &[String], wanted: &[String]) -> bool {
    wanted.is_empty() || args.windows(wanted.len()).any(|run| run == wanted)
}

pub fn with_id(
    template: &RawValue,
    id: &Value,
    uuid: Option<&Value>,
) -> Result<String, serde_json::Error> {
    let mut fields: BTreeMap<String, Box<RawValue>> = serde_json::from_str(template.get())?;
    if fields.get("id").is_some_and(|raw| {
        serde_json::from_str::<String>(raw.get()).is_ok_and(|value| value == ID_PLACEHOLDER)
    }) {
        fields.insert("id".into(), RawValue::from_string(id.to_string())?);
    }
    for field in ["command_uuid", "uuid"] {
        if fields.get(field).is_some_and(|raw| {
            serde_json::from_str::<String>(raw.get()).is_ok_and(|value| value == "$uuid")
        }) {
            fields.insert(
                field.into(),
                RawValue::from_string(uuid.unwrap_or(id).to_string())?,
            );
        }
    }
    serde_json::to_string(&fields)
}

pub fn with_message(template: &Value, message: &str) -> Value {
    match template {
        Value::String(text) if text == MESSAGE_PLACEHOLDER => Value::String(message.to_owned()),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| with_message(item, message))
                .collect(),
        ),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), with_message(value, message)))
                .collect(),
        ),
        other => other.clone(),
    }
}

pub fn with_input_uuids(
    template: &RawValue,
    bindings: &BTreeMap<String, String>,
) -> Result<String, serde_json::Error> {
    if bindings.is_empty() {
        return Ok(template.get().to_owned());
    }
    let mut fields: BTreeMap<String, Box<RawValue>> = serde_json::from_str(template.get())?;
    for field in ["uuid", "command_uuid", "user_message_uuid"] {
        if let Some(bound) = fields
            .get(field)
            .and_then(|raw| serde_json::from_str::<String>(raw.get()).ok())
            .and_then(|id| bindings.get(&id))
        {
            fields.insert(
                field.into(),
                RawValue::from_string(serde_json::to_string(bound)?)?,
            );
        }
    }
    if let Some(raw) = fields.get("user_message_uuids") {
        let mut ids: Vec<String> = serde_json::from_str(raw.get())?;
        for id in &mut ids {
            if let Some(bound) = bindings.get(id) {
                *id = bound.clone();
            }
        }
        fields.insert(
            "user_message_uuids".into(),
            RawValue::from_string(serde_json::to_string(&ids)?)?,
        );
    }
    serde_json::to_string(&fields)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FakeLogRecord {
    Started {
        pid: u32,
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "is_false")]
        text_run: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        catalog: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    Stdin {
        pid: u32,
        stdin: String,
    },
    Grandchild {
        pid: u32,
        fake_grandchild: u32,
    },
    Http {
        pid: u32,
        http: HttpRecord,
    },
    Ignored {
        pid: u32,
        ignored: String,
    },
}

pub(crate) fn is_text_run(text_run_env: Option<&str>, args: &[String]) -> bool {
    text_run_env == Some("1")
        || (args.iter().any(|arg| arg == "--no-session-persistence")
            && args.iter().any(|arg| arg == "--model"))
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpRecord {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

pub fn read_log(path: &Path) -> io::Result<Vec<FakeLogRecord>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let complete = text.rfind('\n').map_or("", |end| &text[..end]);
    complete
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}: bad fake log line {line:?}: {e}", path.display()),
                )
            })
        })
        .collect()
}

pub fn logged_pids(records: &[FakeLogRecord]) -> Vec<u32> {
    let mut pids: Vec<u32> = records
        .iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started { pid, .. } => Some(*pid),
            FakeLogRecord::Grandchild {
                fake_grandchild, ..
            } => Some(*fake_grandchild),
            FakeLogRecord::Stdin { .. }
            | FakeLogRecord::Http { .. }
            | FakeLogRecord::Ignored { .. } => None,
        })
        .collect();
    pids.sort_unstable();
    pids.dedup();
    pids
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn capture_input_bindings_keep_multiple_identities_without_touching_payloads() {
        let bindings = BTreeMap::from([
            ("captured-A".into(), "live-A".into()),
            ("captured-B".into(), "live-B".into()),
        ]);
        let frame = RawValue::from_string(r#"{"type":"result","uuid":"event-id","command_uuid":"captured-B","user_message_uuid":"captured-A","user_message_uuids":["captured-A","foreign","captured-B"],"message":{"uuid":"captured-B","content":"captured-A"},"tool_use_result":{"uuid":"captured-A"}}"#.into()).unwrap();
        let actual: Value =
            serde_json::from_str(&with_input_uuids(&frame, &bindings).unwrap()).unwrap();
        assert_eq!(
            actual,
            json!({"type":"result","uuid":"event-id","command_uuid":"live-B","user_message_uuid":"live-A","user_message_uuids":["live-A","foreign","live-B"],"message":{"uuid":"captured-B","content":"captured-A"},"tool_use_result":{"uuid":"captured-A"}})
        );
        let replay = RawValue::from_string(r#"{"type":"user","uuid":"captured-B","message":{"role":"user","content":"captured-B"}}"#.into()).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&with_input_uuids(&replay, &bindings).unwrap()).unwrap(),
            json!({"type":"user","uuid":"live-B","message":{"role":"user","content":"captured-B"}})
        );
        assert_eq!(
            with_input_uuids(&frame, &BTreeMap::new()).unwrap(),
            frame.get()
        );
    }

    #[test]
    fn only_context_requests_are_passed_over() {
        let request = |subtype: &str| json!({"type": "control_request", "request_id": "mc_2", "request": {"subtype": subtype}});
        assert!(is_context_request(&request("get_context_usage")));
        assert!(!is_context_request(&request("interrupt")));
        assert!(!is_context_request(&json!({"type": "user"})));
    }

    #[test]
    fn every_documented_step_parses() {
        let steps = parse(
            r#"{"expect_args_contain": ["--resume", "abc"]}
{"expect_stdin": {"type": "user"}}

{"emit": {"type": "system", "subtype": "init"}}
{"ignore_sigterm": {}}
{"spawn_grandchild": {}}
{"spawn_grandchild": {"setsid": true}}
{"exit": 1}
{"read_stdin_lines": 2}"#,
        )
        .expect("parses");
        assert_eq!(steps.len(), 8);
        assert!(matches!(steps[4], Step::SpawnGrandchild { setsid: false }));
        assert!(matches!(steps[5], Step::SpawnGrandchild { setsid: true }));
        assert!(matches!(steps[6], Step::Exit(1)));
        assert!(matches!(steps[7], Step::ReadStdinLines(2)));
    }

    #[test]
    fn every_documented_http_step_parses() {
        let steps = parse(
            r#"{"respond": {"id": "$id", "result": {}}}
{"http_listen": {"ready_line": "opencode server listening on http://127.0.0.1:{port}"}}
{"expect_http": {"method": "POST", "path": "/session", "query": {"directory": "/w"}, "headers": {"x-a": "1"}, "body": {"title": "t"}, "auth": "none"}}
{"expect_http": {"method": "GET", "path": "/api/info", "auth": {"basic_user": "opencode", "password_env": "OPENCODE_SERVER_PASSWORD"}}}
{"http_respond": {"status": 200, "body": {"id": "s"}}}
{"http_respond": {"status": 204, "body": null}}
{"http_reject_unauthenticated": {}}
{"sse_wait": {"path": "/event"}}
{"sse_emit": {"type": "x"}}
{"sse_close": {}}
{"sse_hold": {}}"#,
        )
        .expect("parses");
        assert_eq!(steps.len(), 11);
        let Step::ExpectHttp(none) = &steps[2] else {
            panic!("{:?}", steps[2]);
        };
        assert_eq!(none.auth, HttpAuth::None(NoAuth::None));
        let Step::ExpectHttp(basic) = &steps[3] else {
            panic!("{:?}", steps[3]);
        };
        assert_eq!(
            basic.auth,
            HttpAuth::Basic {
                basic_user: "opencode".into(),
                password_env: "OPENCODE_SERVER_PASSWORD".into(),
            }
        );
        assert!(matches!(
            &steps[4],
            Step::HttpRespond {
                status: 200,
                body: Some(_)
            }
        ));
        assert!(matches!(
            &steps[5],
            Step::HttpRespond {
                status: 204,
                body: None
            }
        ));
    }

    #[test]
    fn expect_http_refuses_unknown_keys() {
        let error = parse(
            r#"{"expect_http": {"method": "GET", "path": "/", "querry": {}, "auth": "none"}}"#,
        )
        .expect_err("rejects");
        assert!(error.to_string().contains("querry"), "{error}");
    }

    #[test]
    fn log_records_read_back_as_their_variant() {
        let started: FakeLogRecord =
            serde_json::from_str(r#"{"pid": 1, "args": ["-p"]}"#).expect("started");
        assert_eq!(
            started,
            FakeLogRecord::Started {
                pid: 1,
                args: vec!["-p".into()],
                env: BTreeMap::new(),
                text_run: false,
                catalog: false,
                cwd: None,
            }
        );
        let text: FakeLogRecord =
            serde_json::from_str(r#"{"pid": 2, "args": [], "text_run": true}"#).expect("text");
        assert!(
            matches!(text, FakeLogRecord::Started { text_run: true, .. }),
            "{text:?}"
        );
        let http: FakeLogRecord = serde_json::from_str(
            r#"{"pid": 1, "http": {"method": "GET", "path": "/", "query": "", "headers": {}, "body": null}}"#,
        )
        .expect("http");
        assert!(
            matches!(http, FakeLogRecord::Http { pid: 1, .. }),
            "{http:?}"
        );
    }

    #[test]
    fn each_invoked_name_has_its_own_variable() {
        assert_eq!(
            for_name(SCENARIO_ENV, "codex"),
            "MINICODE_FAKE_SCENARIO_CODEX"
        );
        assert_eq!(
            for_name(VERSION_ENV, "pi-coding-agent"),
            "MINICODE_FAKE_VERSION_PI_CODING_AGENT"
        );
        assert_eq!(
            for_name(LOG_ENV, "fake-harness"),
            "MINICODE_FAKE_LOG_FAKE_HARNESS"
        );
    }

    #[test]
    fn a_text_run_is_marked_by_its_environment_or_claudes_flags() {
        let args = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        assert!(is_text_run(Some("1"), &args(&["app-server"])));
        assert!(!is_text_run(None, &args(&["app-server"])));
        assert!(!is_text_run(Some("0"), &args(&["app-server"])));
        assert!(is_text_run(
            None,
            &args(&["--no-session-persistence", "--model", "claude-haiku-4-5"])
        ));
        assert!(!is_text_run(None, &args(&["--no-session-persistence"])));
    }

    #[test]
    fn unknown_step_names_its_line() {
        let error = parse("{\"emit\": {}}\n{\"emitt\": {}}").expect_err("rejects");
        assert!(
            matches!(error, ScenarioError::Step { line_no: 2, .. }),
            "{error}"
        );
    }

    #[test]
    fn subset_matching_checks_nested_values() {
        let pattern = json!({"type": "control_response", "response": {"behavior": "deny"}});
        let deny = json!({"type": "control_response", "response": {"behavior": "deny", "message": "no"}, "id": 1});
        let allow = json!({"type": "control_response", "response": {"behavior": "allow"}});
        assert!(json_subset(&pattern, &deny));
        assert!(!json_subset(&pattern, &allow));
        assert!(!json_subset(&json!([1]), &json!([1, 2])));
    }

    #[test]
    fn args_must_be_consecutive() {
        let args: Vec<String> = ["--resume", "-p", "abc"].map(String::from).to_vec();
        assert!(args_contain(&args, &["--resume".to_owned()]));
        assert!(!args_contain(
            &args,
            &["--resume".to_owned(), "abc".to_owned()]
        ));
    }
}

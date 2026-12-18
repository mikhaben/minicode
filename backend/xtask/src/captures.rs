use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde_json::value::RawValue;
use serde_json::{Value, json};

const INVENTORY: &[(&str, &str)] = &[
    (
        "claude",
        "simple multi_turn message_steering turn_interrupt turn_interrupt_mid_tool queued_turn subagent claude_background_task_wake claude_background_subagent_lifecycle claude_compact_after_peer_turn claude_result_is_error claude_local_bash_task claude_mcp_tool_presentation tool_call_denied_write",
    ),
    (
        "codex",
        "simple multi_turn message_steering turn_interrupt turn_interrupt_mid_tool todo_list subagent subagent_v2 subagent_v2_approval thread_rollback web_search",
    ),
    (
        "opencode",
        "opencode2_simple opencode2_interrupt opencode2_permission opencode2_question opencode2_compaction opencode2_revert opencode2_subagent",
    ),
    (
        "pi",
        "simple multi_turn message_steering pi_compaction turn_interrupt_mid_tool thread_rollback",
    ),
];
const ORCA: &[&str] = &[
    "claude-adapter-capture-early-steer",
    "claude-adapter-capture-fold",
    "claude-adapter-capture-miss",
    "claude-lifecycle-capture-auth-failed",
    "claude-lifecycle-capture-batch-lead",
    "claude-lifecycle-capture-cancel-async",
    "claude-lifecycle-capture-interrupt-lost",
];

pub(crate) fn import(args: &[String], root: &Path) -> Result<bool> {
    ensure!(
        args.is_empty() || args == ["--check"],
        "usage: cargo xtask captures import [--check]"
    );
    let check = !args.is_empty();
    let mut outputs = Vec::new();
    for &(harness, names) in INVENTORY {
        for name in names.split_whitespace() {
            let source = format!("server/tests/captures/t3code/{name}/{harness}_transcript.ndjson");
            let folder = if harness == "opencode" {
                "opencode/v2"
            } else {
                harness
            };
            let scenario = format!("server/tests/scenarios/{folder}/import-t3code-{name}.jsonl");
            outputs.push(convert_file(root, &source, &scenario, harness, false)?);
        }
    }
    for name in ORCA {
        let source = format!("server/tests/captures/orca/{name}.jsonl");
        let scenario = format!("server/tests/scenarios/claude/import-orca-{name}.jsonl");
        outputs.push(convert_file(root, &source, &scenario, "claude", true)?);
    }
    for (scenario, text, receipt) in &outputs {
        store(root, scenario, text, check)?;
        let name = Path::new(scenario)
            .file_stem()
            .context("scenario file name")?
            .to_string_lossy();
        let harness = receipt["harness"].as_str().context("receipt harness")?;
        store(
            root,
            &format!("server/tests/captures/receipts/{harness}-{name}.json"),
            &(serde_json::to_string_pretty(receipt)? + "\n"),
            check,
        )?;
    }
    println!(
        "captures import: {} {} scenarios (replay not verified)",
        outputs.len(),
        if check { "checked" } else { "wrote" }
    );
    Ok(true)
}

fn store(root: &Path, name: &str, text: &str, check: bool) -> Result<()> {
    let path = root.join(name);
    if check {
        ensure!(
            std::fs::read_to_string(&path).with_context(|| format!("reading {name}"))? == text,
            "stale capture conversion: {name}"
        );
    } else {
        std::fs::create_dir_all(path.parent().context("output parent")?)?;
        std::fs::write(&path, text).with_context(|| format!("writing {name}"))?;
    }
    Ok(())
}

#[derive(Clone)]
struct Record {
    line: usize,
    value: Value,
    raw: String,
}

fn records(text: &str) -> Result<Vec<Record>> {
    text.lines()
        .enumerate()
        .filter(|(_, s)| !s.trim().is_empty())
        .map(|(i, s)| {
            let value: Value =
                serde_json::from_str(s).with_context(|| format!("capture line {}", i + 1))?;
            ensure!(value.is_object(), "capture line {} is not an object", i + 1);
            Ok(Record {
                line: i + 1,
                value,
                raw: s.to_owned(),
            })
        })
        .collect()
}

#[derive(Debug)]
struct Converted {
    steps: Vec<Value>,
    mappings: Vec<Value>,
    retained: Vec<Value>,
    blockers: Vec<Value>,
}
impl Converted {
    fn new() -> Self {
        Self {
            steps: Vec::new(),
            mappings: Vec::new(),
            retained: Vec::new(),
            blockers: Vec::new(),
        }
    }
    fn step(&mut self, step: Value, source: Option<usize>, adaptation: &str) {
        self.steps.push(step);
        self.mappings.push(
            json!({"step": self.steps.len(), "sourceLine": source, "adaptation": adaptation}),
        );
    }
    fn captured(&mut self, key: &str, frame: Value, record: &Record, adaptation: &str) {
        self.step(json!({key: frame}), Some(record.line), adaptation);
    }
    fn synthetic(&mut self, key: &str, frame: Value, receipt: &str) {
        self.step(
            json!({key: frame}),
            None,
            &format!("synthetic adapter: {receipt}"),
        );
    }
    fn retain(&mut self, record: &Record, reason: &str) {
        self.retained
            .push(json!({"sourceLine": record.line, "reason": reason, "record": record.value, "rawRecord": record.raw}));
    }
    fn block(&mut self, record: &Record, reason: &str) {
        self.blockers
            .push(json!({"sourceLine": record.line, "reason": reason}));
    }
}

fn convert_file(
    root: &Path,
    source: &str,
    scenario: &str,
    harness: &str,
    orca: bool,
) -> Result<(String, String, Value)> {
    let text =
        std::fs::read_to_string(root.join(source)).with_context(|| format!("reading {source}"))?;
    let input = records(&text)?;
    let (out, version) =
        convert(&input, harness, orca).with_context(|| format!("converting {source}"))?;
    let steps = render_steps(&out, &input)?;
    let receipt = json!({
        "source": source, "sourceRevision": if orca { "orca@c4e8735f45" } else { "t3code@0fe4fa40fe" },
        "scenario": scenario, "harness": harness, "captureHeader": input.first().map(|r| &r.value),
        "fakeVersion": version, "fakeVersionEnv": format!("MINICODE_FAKE_VERSION_{}", harness.to_ascii_uppercase()),
        "sourceCliVersion": if harness == "claude" && !orca {
            input.iter().find_map(|r| r.value["frame"]["claude_code_version"].as_str()).map(str::to_owned)
        } else { Some(version.clone()) },
        "replayVersionSource": if harness == "claude" && !orca && !input.iter().any(|r| r.value["frame"]["claude_code_version"].is_string()) { "compatibility_profile" } else { "capture" },
        "driverRecords": input.iter().filter(|r| matches!(r.value["type"].as_str(), Some("expect_outbound")) || matches!(r.value["kind"].as_str(), Some("dispatch" | "control"))).map(|r| json!({"sourceLine": r.line, "record": r.value})).collect::<Vec<_>>(),
        "replayVerified": false, "steps": out.mappings, "retainedRecords": out.retained, "replayBlockers": out.blockers,
        "constraints": ["No capture timestamps become sleeps.", "Raw originals are unchanged.", "Synthetic adapter replies are not captured CLI output."]
    });
    Ok((scenario.into(), steps, receipt))
}

fn render_steps(out: &Converted, input: &[Record]) -> Result<String> {
    let mut text = String::new();
    for (step, mapping) in out.steps.iter().zip(&out.mappings) {
        let key = step
            .as_object()
            .and_then(|s| s.keys().next())
            .context("step key")?;
        let source = mapping["sourceLine"]
            .as_u64()
            .and_then(|line| input.iter().find(|r| r.line as u64 == line));
        let serialized = if let Some(source) = source.filter(|_| {
            matches!(
                key.as_str(),
                "emit" | "respond" | "sse_emit" | "http_respond"
            )
        }) {
            let raw: BTreeMap<String, Box<RawValue>> = serde_json::from_str(&source.raw)?;
            let frame = raw.get("frame").context("raw capture frame")?;
            match key.as_str() {
                "emit" => format!("{{\"emit\":{}}}", frame.get()),
                "respond" => {
                    let mut fields: BTreeMap<String, Box<RawValue>> =
                        serde_json::from_str(frame.get())?;
                    fields.insert("id".into(), RawValue::from_string("\"$id\"".into())?);
                    format!("{{\"respond\":{}}}", serde_json::to_string(&fields)?)
                }
                "sse_emit" | "http_respond" => {
                    let fields: BTreeMap<String, Box<RawValue>> =
                        serde_json::from_str(frame.get())?;
                    if key == "sse_emit" {
                        let event = fields.get("event").context("raw SDK event")?;
                        format!("{{\"sse_emit\":{}}}", event.get())
                    } else {
                        let body = fields.get("data").context("raw SDK HTTP body")?;
                        format!(
                            "{{\"http_respond\":{{\"status\":{},\"body\":{}}}}}",
                            step[key]["status"],
                            body.get()
                        )
                    }
                }
                _ => unreachable!("filtered captured payload step"),
            }
        } else {
            serde_json::to_string(step)?
        };
        text.push_str(&serialized);
        text.push('\n');
    }
    Ok(text)
}

fn convert(input: &[Record], harness: &str, orca: bool) -> Result<(Converted, String)> {
    ensure!(!input.is_empty(), "empty capture");
    let head = &input[0].value;
    let version = if orca {
        ensure!(head["kind"] == "meta", "Orca capture must start with meta");
        ensure!(
            string(head, "note")?.contains("Claude CLI 2.1.280"),
            "unrecognized Orca CLI version"
        );
        "2.1.280".to_owned()
    } else {
        ensure!(
            head["type"] == "transcript_start",
            "capture must start with transcript_start"
        );
        let (protocol, versions): (&str, &[&str]) = match harness {
            "claude" => ("claude-agent-sdk.query", &["0.2.111", "0.3.276"]),
            "codex" => ("codex.app-server", &["0.156.1"]),
            "pi" => ("pi.rpc-jsonl", &["1.0.0"]),
            "opencode" => ("opencode2-http.sse", &["2.0.18"]),
            _ => bail!("unsupported harness {harness}"),
        };
        ensure!(
            head["protocol"] == protocol && versions.contains(&string(head, "version")?),
            "unsupported protocol/version for {harness}"
        );
        ensure!(
            head["provider"]
                == if harness == "claude" {
                    "claudeAgent"
                } else {
                    harness
                },
            "capture provider mismatch for {harness}"
        );
        if harness == "claude" {
            let versions: BTreeSet<&str> = input
                .iter()
                .filter_map(|r| r.value["frame"]["claude_code_version"].as_str())
                .collect();
            ensure!(
                versions.len() <= 1,
                "contradictory Claude CLI init versions: {versions:?}"
            );
            if let Some(cli) = versions.first() {
                ensure!(
                    matches!(
                        *cli,
                        "2.1.111" | "2.1.183" | "2.1.268" | "2.1.281" | "2.1.282" | "2.1.285"
                    ),
                    "unsupported captured Claude CLI version {cli}"
                );
                (*cli).into()
            } else {
                ensure!(
                    head["scenario"] == "turn_interrupt",
                    "missing Claude CLI version outside approved turn_interrupt compatibility profile"
                );
                "2.1.111".into()
            }
        } else {
            string(head, "version")?.into()
        }
    };
    let out = match harness {
        "claude" => claude(input, orca)?,
        "codex" => codex(input)?,
        "pi" => pi(input)?,
        "opencode" => opencode(input, &version)?,
        _ => bail!("unsupported harness {harness}"),
    };
    Ok((out, version))
}

fn string<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value
        .get(field)
        .and_then(Value::as_str)
        .with_context(|| format!("missing string {field} in {value}"))
}
fn frame(record: &Record) -> Result<&Value> {
    record
        .value
        .get("frame")
        .filter(|v| v.is_object())
        .context("missing capture frame")
}

fn claude(input: &[Record], orca: bool) -> Result<Converted> {
    let mut out = Converted::new();
    out.synthetic(
        "expect_args_contain",
        json!(["--output-format", "stream-json"]),
        "claude/profile.rs launch protocol",
    );
    out.synthetic(
        "expect_stdin",
        json!({"type":"control_request","request":{"subtype":"initialize"}}),
        "claude/session.rs:343-348",
    );
    out.synthetic("emit", json!({"type":"control_response","response":{"subtype":"success","request_id":"mc_1","response":{}}}), "claude/session.rs initialize; 01-plain-turn.jsonl; deterministic first control id mc_1");
    for record in input {
        let kind = string(&record.value, if orca { "kind" } else { "type" })?;
        match kind {
            "meta" | "transcript_start" | "end" | "runtime_exit" => out.retain(
                record,
                "capture metadata; no process exit inferred from recorder shutdown",
            ),
            "frame" | "emit_inbound" => out.captured(
                "emit",
                frame(record)?.clone(),
                record,
                "captured CLI frame unchanged",
            ),
            "dispatch" => out.captured(
                "expect_stdin",
                json!({"type":"user"}),
                record,
                "dispatch becomes Minicode user request; subset type only",
            ),
            "expect_outbound" => {
                let f = frame(record)?;
                match string(f, "type")? {
                    "query.open" => out.captured(
                        "expect_args_contain",
                        json!(["--input-format", "stream-json"]),
                        record,
                        "SDK query options use Minicode CLI launch template",
                    ),
                    "prompt.offer" => out.captured(
                        "expect_stdin",
                        json!({"type":"user"}),
                        record,
                        "SDK prompt becomes Minicode user request; subset type only",
                    ),
                    "query.interrupt" => out.captured(
                        "expect_stdin",
                        json!({"type":"control_request","request":{"subtype":"interrupt"}}),
                        record,
                        "SDK interrupt becomes CLI control request",
                    ),
                    "permission.response" => {
                        out.retain(
                            record,
                            "SDK permission callback has no captured CLI control_request id",
                        );
                        out.block(record, "Write denial requires a CLI approval request absent from SDK capture; do not synthesize approval output");
                    }
                    kind => bail!("unsupported Claude outbound {kind} at line {}", record.line),
                }
            }
            "control" => {
                let request = &record.value["request"];
                ensure!(
                    matches!(
                        request["subtype"].as_str(),
                        Some("interrupt" | "cancel_async_message")
                    ),
                    "unsupported Orca control at line {}",
                    record.line
                );
                if request["subtype"] == "interrupt" {
                    out.captured(
                        "expect_stdin",
                        json!({"type":"control_request","request":request}),
                        record,
                        "Orca interrupt maps to supported CLI interrupt; cancel_queued is advertised by captured init capabilities",
                    );
                } else {
                    out.retain(record, "Minicode does not send cancel_async_message");
                    out.block(record, "Targeted queued-message cancellation by message_uuid is not exposed by HarnessSession; interrupt can cancel all queued messages, not one selected message");
                }
            }
            "control-answer" => out.retain(
                record,
                "Orca SDK control answer retained as adapter metadata; no CLI response envelope/request_id; Minicode interrupt does not await a control answer (claude/session.rs:484-506)",
            ),
            kind => bail!("unsupported Orca record {kind} at line {}", record.line),
        }
    }
    Ok(out)
}

fn codex(input: &[Record]) -> Result<Converted> {
    let mut out = Converted::new();
    out.synthetic(
        "expect_args_contain",
        json!(["app-server"]),
        "codex/session.rs launch protocol",
    );
    let mut pending: BTreeMap<String, String> = BTreeMap::new();
    let mut latest: Option<String> = None;
    let mut inbound_requests = BTreeSet::new();
    let mut unused = BTreeMap::new();
    for record in input {
        match string(&record.value, "type")? {
            "transcript_start" | "runtime_exit" => out.retain(record, "capture metadata"),
            "expect_outbound" => {
                let f = frame(record)?;
                if let Some(method) = f["method"].as_str() {
                    if method == "thread/read" {
                        unused.insert(f["id"].to_string(), record.line);
                        out.retain(record, "unused donor request; codex/session.rs rewind lists turns directly, never reads thread metadata");
                        continue;
                    }
                    ensure!(
                        matches!(
                            method,
                            "initialize"
                                | "initialized"
                                | "thread/start"
                                | "thread/resume"
                                | "turn/start"
                                | "turn/steer"
                                | "turn/interrupt"
                                | "thread/backgroundTerminals/terminate"
                                | "thread/read"
                                | "thread/turns/list"
                                | "thread/revert"
                        ),
                        "unsupported Codex method {method}"
                    );
                    out.captured(
                        "expect_stdin",
                        json!({"method":method}),
                        record,
                        "Minicode method subset",
                    );
                    latest = f.get("id").map(Value::to_string);
                    if let Some(id) = &latest {
                        ensure!(
                            pending.insert(id.clone(), method.into()).is_none(),
                            "duplicate outstanding Codex id {id}"
                        );
                    }
                } else {
                    let id = f.get("id").context("Codex outbound response id")?;
                    ensure!(
                        inbound_requests.remove(&id.to_string()),
                        "Codex response has no inbound request: {id}"
                    );
                    out.captured(
                        "expect_stdin",
                        json!({"id":id}),
                        record,
                        "reply to captured server request id",
                    );
                    latest = None;
                }
            }
            "emit_inbound" => {
                let f = frame(record)?;
                if f.get("method").is_some() {
                    if let Some(id) = f.get("id") {
                        inbound_requests.insert(id.to_string());
                    }
                    out.captured(
                        "emit",
                        f.clone(),
                        record,
                        "captured notification/server request unchanged",
                    );
                } else {
                    let id = f
                        .get("id")
                        .context("Codex inbound response id")?
                        .to_string();
                    if let Some(line) = unused.remove(&id) {
                        out.retain(record, &format!("reply to unused donor request at line {line}; not consumed by Minicode rewind"));
                        continue;
                    }
                    let method = pending
                        .remove(&id)
                        .with_context(|| format!("unassociated Codex response id {id}"))?;
                    ensure!(
                        latest.as_ref() == Some(&id),
                        "response to {method} id {id} is not latest matched request; fake requires saved-id support"
                    );
                    let mut response = f.clone();
                    response["id"] = json!("$id");
                    out.captured(
                        "respond",
                        response,
                        record,
                        &format!(
                            "response to {method}, captured id {id} replaced by actual request id"
                        ),
                    );
                }
            }
            kind => bail!("unsupported Codex record {kind}"),
        }
    }
    ensure!(
        pending.is_empty() && unused.is_empty(),
        "unanswered Codex requests: {pending:?}, {unused:?}"
    );
    Ok(out)
}

fn pi(input: &[Record]) -> Result<Converted> {
    let mut out = Converted::new();
    out.synthetic(
        "expect_args_contain",
        json!(["--mode", "rpc"]),
        "pi/session.rs launch protocol",
    );
    let mut requests = BTreeMap::new();
    let mut initial_state = true;
    let mut confirm = false;
    let mut settling = false;
    let mut compacting = false;
    let mut interrupted = false;
    let mut after_fork = false;
    for record in input {
        match string(&record.value, "type")? {
            "transcript_start" => out.retain(record, "capture metadata"),
            "expect_outbound" => {
                let f = frame(record)?;
                let kind = string(f, "type")?;
                if let Some(id) = f.get("id") {
                    ensure!(
                        requests.insert(id.to_string(), kind.to_owned()).is_none(),
                        "duplicate Pi request id {id}"
                    );
                }
                match kind {
                    "process_start"
                    | "get_commands"
                    | "get_available_models"
                    | "get_entries"
                    | "set_model"
                    | "set_session_name"
                    | "get_state"
                    | "get_session_stats" => out.retain(
                        record,
                        "donor request omitted or reassociated at its response in Minicode order",
                    ),
                    "prompt" | "compact" | "abort" | "fork" => {
                        if kind == "fork" {
                            out.block(record, "Minicode rewind requires get_fork_messages before fork; capture records fork of a user entry without that reply");
                            after_fork = true;
                        }
                        if kind == "prompt" {
                            interrupted = false;
                            compacting = false;
                        }
                        if kind == "compact" {
                            compacting = true;
                        }
                        if kind == "abort" {
                            interrupted = true;
                        }
                        out.captured(
                            "expect_stdin",
                            json!({"type":kind}),
                            record,
                            "Minicode request type subset",
                        );
                    }
                    "switch_session" => {
                        out.retain(
                            record,
                            "donor restore after rewind; Minicode rewind does not switch back",
                        );
                        out.block(record, "thread_rollback restores original session with switch_session; Minicode exposes last-turn rewind only");
                    }
                    kind => bail!("unsupported Pi outbound {kind}"),
                }
            }
            "emit_inbound" => {
                let f = frame(record)?;
                let kind = string(f, "type")?;
                if kind == "response" {
                    let command = string(f, "command")?;
                    if let Some(id) = f.get("id") {
                        ensure!(
                            requests.remove(&id.to_string()).as_deref() == Some(command),
                            "Pi response command/id mismatch at line {}",
                            record.line
                        );
                    } else {
                        ensure!(
                            matches!(command, "prompt" | "compact"),
                            "Pi response missing id for {command}"
                        );
                    }
                    let deliver = match command {
                        "prompt" | "compact" | "abort" | "fork" => true,
                        "get_state" if initial_state || confirm || after_fork => {
                            initial_state = false;
                            confirm = false;
                            after_fork = false;
                            out.captured(
                                "expect_stdin",
                                json!({"type":"get_state"}),
                                record,
                                "Minicode state confirmation order",
                            );
                            true
                        }
                        "get_session_stats" if settling && !interrupted && !compacting => {
                            out.captured(
                                "expect_stdin",
                                json!({"type":"get_session_stats"}),
                                record,
                                "Minicode settlement metadata order",
                            );
                            true
                        }
                        _ => false,
                    };
                    if deliver {
                        let mut response = f.clone();
                        response["id"] = json!("$id");
                        out.captured("respond", response, record, "captured response associated by command and captured id; actual id substituted");
                    } else {
                        out.captured(
                            "emit",
                            f.clone(),
                            record,
                            "unused donor response retained unchanged as unsolicited stdio frame",
                        );
                    }
                    if command == "get_session_stats" {
                        settling = false;
                    }
                } else {
                    if kind == "agent_end" && f["willRetry"] == false && !interrupted && !compacting
                    {
                        settling = true;
                    }
                    if kind == "agent_settled" && !interrupted && !compacting && !settling {
                        confirm = true;
                        settling = true;
                    }
                    out.captured("emit", f.clone(), record, "captured event unchanged");
                }
            }
            kind => bail!("unsupported Pi record {kind}"),
        }
    }
    ensure!(requests.is_empty(), "unanswered Pi requests: {requests:?}");
    Ok(out)
}

fn http_pattern(method: &str, path: &str) -> Value {
    json!({"method": method, "path": path, "auth":{"basic_user":"opencode", "password_env":"OPENCODE_SERVER_PASSWORD"}})
}
fn bootstrap_http(out: &mut Converted, method: &str, path: &str, body: Value, receipt: &str) {
    out.synthetic("expect_http", http_pattern(method, path), receipt);
    out.synthetic("http_respond", json!({"status":200,"body":body}), receipt);
}

fn opencode(input: &[Record], version: &str) -> Result<Converted> {
    let mut out = Converted::new();
    out.synthetic(
        "http_reject_unauthenticated",
        json!({}),
        "opencode/server.rs authenticated child",
    );
    out.synthetic(
        "http_listen",
        json!({"ready_line":"opencode server listening on http://127.0.0.1:{port}"}),
        "opencode/server.rs ready line",
    );
    bootstrap_http(
        &mut out,
        "GET",
        "/api/info",
        json!({"version":version}),
        "opencode/v2.rs require_auth; v2/01-plain-turn.jsonl",
    );
    let create = input
        .iter()
        .find(|r| {
            r.value["type"] == "expect_outbound" && r.value["frame"]["type"] == "session.create"
        })
        .context("OpenCode session.create")?;
    let answer = input
        .iter()
        .find(|r| r.value["frame"]["operation"] == "session.create")
        .context("OpenCode create response")?;
    let data = frame(answer)?["data"].clone();
    let session = string(&data["data"], "id")?;
    out.captured(
        "expect_http",
        http_pattern("POST", "/api/session"),
        create,
        "Minicode create before event subscription",
    );
    out.captured(
        "http_respond",
        json!({"status":200,"body":data}),
        answer,
        "captured SDK response body unchanged",
    );
    out.synthetic(
        "sse_wait",
        json!({"path":"/api/event"}),
        "opencode/session.rs subscribes after create",
    );
    let agent_request = input
        .iter()
        .find(|r| r.value["type"] == "expect_outbound" && r.value["frame"]["type"] == "agent.list");
    let agent_answer = input
        .iter()
        .find(|r| r.value["frame"]["operation"] == "agent.list");
    ensure!(
        agent_request.is_some() == agent_answer.is_some(),
        "unassociated OpenCode agent.list response"
    );
    let mut configured = false;
    let mut prepared = false;
    let mut reverted = false;
    let mut pending: Option<String> = None;
    let mut excluded: BTreeMap<String, usize> = BTreeMap::new();
    for record in input {
        if record.line == create.line
            || record.line == answer.line
            || agent_request.is_some_and(|r| r.line == record.line)
            || agent_answer.is_some_and(|r| r.line == record.line)
        {
            continue;
        }
        match string(&record.value, "type")? {
            "transcript_start" | "runtime_exit" => out.retain(record, "capture metadata"),
            "expect_outbound" => {
                let f = frame(record)?;
                let operation = string(f, "type")?;
                let arg = &f["input"];
                if matches!(
                    operation,
                    "event.subscribe" | "model.list" | "session.instructions.entry.put"
                ) || (operation == "message.list" && reverted)
                {
                    out.retain(
                        record,
                        match operation {
                            "session.instructions.entry.put" => "unused donor request; None-instructions replay profile: captured value <any> is only a matcher, no app instruction text was recorded; opencode/v2.rs prepare omits unchanged empty instructions",
                            _ => "unused donor request; Minicode session runtime never makes this call",
                        },
                    );
                    if operation != "event.subscribe" {
                        excluded.insert(operation.into(), record.line);
                    }
                    continue;
                }
                if matches!(
                    operation,
                    "session.prompt" | "session.instructions.entry.put"
                ) {
                    if configured {
                        ensure!(
                            agent_answer.is_none(),
                            "repeated captured agent catalog needs explicit reassociation"
                        );
                        bootstrap_http(
                            &mut out,
                            "GET",
                            "/api/agent",
                            json!({"data":[]}),
                            "v2.rs set_policy reads agent policy on every submit before checking cached rules; synthetic empty bootstrap catalog, not recorded agents",
                        );
                    }
                    if !configured {
                        if let (Some(request), Some(answer)) = (agent_request, agent_answer) {
                            out.captured(
                                "expect_http",
                                http_pattern("GET", "/api/agent"),
                                request,
                                "captured agent list reassociated to Minicode set_policy order",
                            );
                            out.captured(
                                "http_respond",
                                json!({"status":200,"body":frame(answer)?["data"]}),
                                answer,
                                "captured agent list body unchanged",
                            );
                        } else {
                            bootstrap_http(
                                &mut out,
                                "GET",
                                "/api/agent",
                                json!({"data":[]}),
                                "v2.rs set_policy requires agent policy; synthetic empty catalog, not captured agents",
                            );
                        }
                        bootstrap_http(
                            &mut out,
                            "PATCH",
                            &format!("/api/session/{session}"),
                            json!({"data":{"id":session}}),
                            "opencode/v1.rs and v2.rs set_policy; existing plain-turn scenarios",
                        );
                        configured = true;
                    }
                    if !prepared {
                        bootstrap_http(
                            &mut out,
                            "POST",
                            &format!("/api/session/{session}/model"),
                            json!({"data":{}}),
                            "v2.rs prepare; model acknowledgement only",
                        );
                        bootstrap_http(
                            &mut out,
                            "POST",
                            &format!("/api/session/{session}/agent"),
                            json!({"data":{}}),
                            "v2.rs prepare; agent acknowledgement only",
                        );
                        prepared = true;
                    }
                }
                if operation == "session.revert.commit" {
                    reverted = true;
                }
                let id = arg["sessionID"].as_str().unwrap_or(session);
                let (method, path) = match operation {
                    "session.prompt" => ("POST", format!("/api/session/{id}/prompt")),
                    "session.interrupt" => ("POST", format!("/api/session/{id}/interrupt")),
                    "session.instructions.entry.put" => (
                        "PUT",
                        format!("/api/experimental/session/{id}/instructions/entries/monocode"),
                    ),
                    "permission.reply" => (
                        "POST",
                        format!(
                            "/api/session/{id}/permission/{}/reply",
                            string(arg, "requestID")?
                        ),
                    ),
                    "session.form.reply" => (
                        "POST",
                        format!("/api/session/{id}/form/{}/reply", string(arg, "formID")?),
                    ),
                    "session.synthetic" => ("POST", format!("/api/session/{id}/synthetic")),
                    "session.compact" => {
                        prepared = false;
                        bootstrap_http(
                            &mut out,
                            "POST",
                            &format!("/api/session/{id}/model"),
                            json!({"data":{}}),
                            "v2.rs summarize installs model before compact",
                        );
                        ("POST", format!("/api/session/{id}/compact"))
                    }
                    "message.list" => ("GET", format!("/api/session/{id}/message")),
                    "session.revert.stage" => ("POST", format!("/api/session/{id}/revert/stage")),
                    "session.revert.commit" => ("POST", format!("/api/session/{id}/revert/commit")),
                    kind => bail!("unsupported OpenCode operation {kind}"),
                };
                ensure!(
                    pending.is_none(),
                    "overlapping HTTP requests require response reassociation"
                );
                out.captured(
                    "expect_http",
                    http_pattern(method, &path),
                    record,
                    "SDK operation mapped to Minicode HTTP route; method/path subset",
                );
                pending = Some(operation.into());
            }
            "emit_inbound" => {
                let f = frame(record)?;
                match string(f, "type")? {
                    "sdk.event" => out.captured(
                        "sse_emit",
                        f.get("event").context("SDK event envelope")?.clone(),
                        record,
                        "SDK envelope removed; captured SSE event unchanged",
                    ),
                    "sdk.response" => {
                        let operation = string(f, "operation")?;
                        if let Some(line) = excluded.remove(operation) {
                            out.retain(record, &format!("reply to unused donor request at line {line}; no matching Minicode HTTP request, not delivered on stdout"));
                        } else {
                            ensure!(
                                pending.as_deref() == Some(operation),
                                "HTTP response association mismatch for {operation} at line {}",
                                record.line
                            );
                            pending = None;
                            let body = f.get("data").context("SDK response data")?;
                            out.captured("http_respond", json!({"status":if body.is_null(){204}else{200},"body":body}), record, "captured HTTP body unchanged; SDK recorder omits status, null maps to 204");
                        }
                    }
                    kind => bail!("unsupported OpenCode inbound {kind}"),
                }
            }
            kind => bail!("unsupported OpenCode record {kind}"),
        }
    }
    ensure!(
        pending.is_none() && excluded.is_empty(),
        "unanswered OpenCode request"
    );
    Ok(out)
}

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use minicode_client::{FrameObserver, Observed};
use serde_json::{Map, Value, json};

use super::daemon::DAEMON_WAIT;

const UPDATE_ENV: &str = "MINICODE_UPDATE_GOLDENS";

const POLL: Duration = Duration::from_millis(10);

#[derive(Default)]
struct State {
    step: String,
    epoch: u64,
    lines: Vec<(String, &'static str, Value)>,
    aliases: Vec<(String, String)>,
}

#[derive(Clone, Default)]
pub struct Recorder {
    state: Arc<Mutex<State>>,
}

impl Recorder {
    pub fn new() -> Recorder {
        Recorder::default()
    }

    pub fn observer(&self) -> FrameObserver {
        let recorder = self.clone();
        let epoch = self.state.lock().unwrap().epoch;
        Arc::new(move |frame| {
            let (dir, text) = match frame {
                Observed::Sent(text) => ("sent", text),
                Observed::Received(text) | Observed::Reassembled(text) => ("received", text),
                Observed::SentBinary(_) | Observed::ReceivedBinary(_) => return,
            };
            let frame: Value = serde_json::from_str(text).unwrap();
            let mut state = recorder.state.lock().unwrap();
            if frame["t"] != "part" && state.epoch == epoch {
                let step = state.step.clone();
                state.lines.push((step, dir, frame));
            }
        })
    }

    pub fn detach(&self) {
        self.state.lock().unwrap().epoch += 1;
    }

    pub fn step(&self, name: &str) {
        name.clone_into(&mut self.state.lock().unwrap().step);
    }

    pub fn push(&self, dir: &'static str, frame: Value) {
        let mut state = self.state.lock().unwrap();
        let step = state.step.clone();
        state.lines.push((step, dir, frame));
    }

    pub fn alias(&self, text: &str, name: &str) {
        let mut state = self.state.lock().unwrap();
        state.aliases.push((text.to_owned(), name.to_owned()));
        state
            .aliases
            .sort_by_key(|(text, _)| std::cmp::Reverse(text.len()));
    }

    pub async fn wait_for(&self, what: &str, count: usize, found: impl Fn(&Value) -> bool) {
        let deadline = Instant::now() + DAEMON_WAIT;
        loop {
            let seen = self
                .state
                .lock()
                .unwrap()
                .lines
                .iter()
                .filter(|(_, dir, frame)| *dir == "received" && found(frame))
                .count();
            if seen >= count {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{what}: no such frame within the wait"
            );
            tokio::time::sleep(POLL).await;
        }
    }

    pub fn lines(&self) -> Vec<Value> {
        let state = self.state.lock().unwrap();
        let mut lines: Vec<(String, &'static str, Value)> = state
            .lines
            .iter()
            .filter(|(_, _, frame)| frame["t"] != "welcome")
            .cloned()
            .collect();
        order_responses(&mut lines);
        let mut normalizer = Normalizer {
            aliases: &state.aliases,
            ids: HashMap::new(),
            stream: None,
            revisions: HashMap::new(),
        };
        let mut command_ids = HashSet::new();
        let mut replays = HashSet::new();
        for (_, dir, frame) in &lines {
            if *dir == "sent"
                && let Some(command) = frame["commandId"].as_str()
                && !command_ids.insert(command)
            {
                replays.insert(frame["id"].to_string());
            }
        }
        lines
            .into_iter()
            .map(|(step, dir, frame)| {
                let id = frame["id"].to_string();
                normalizer.stream = match frame["t"].as_str() {
                    Some("res") if replays.contains(&id) => None,
                    Some("snap" | "evt") => Some(format!("sub:{id}")),
                    other => Some(other.unwrap_or("").to_owned()),
                };
                json!({ "step": step, "dir": dir, "frame": normalizer.value(None, &frame) })
            })
            .collect()
    }
}

#[derive(Clone, Default)]
pub struct Mirror {
    held: Arc<Mutex<Vec<(&'static str, Value)>>>,
}

impl Mirror {
    pub fn observer(&self) -> FrameObserver {
        let held = Arc::clone(&self.held);
        Arc::new(move |frame| {
            let (dir, text) = match frame {
                Observed::Sent(text) => ("sent", text),
                Observed::Received(text) | Observed::Reassembled(text) => ("received", text),
                Observed::SentBinary(_) | Observed::ReceivedBinary(_) => return,
            };
            let frame: Value = serde_json::from_str(text).unwrap();
            if !matches!(frame["t"].as_str(), Some("part" | "hello" | "welcome")) {
                held.lock().unwrap().push((dir, frame));
            }
        })
    }

    pub async fn flush(&self, log: &Recorder, received: usize) {
        let deadline = Instant::now() + DAEMON_WAIT;
        loop {
            let count = self
                .held
                .lock()
                .unwrap()
                .iter()
                .filter(|(dir, _)| *dir == "received")
                .count();
            if count >= received {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "{received} mirrored frames not received within the wait"
            );
            tokio::time::sleep(POLL).await;
        }
        let mut held = std::mem::take(&mut *self.held.lock().unwrap());
        held.sort_by_key(|(_, frame)| frame["id"].as_u64());
        for (dir, frame) in held {
            log.push(dir, frame);
        }
    }
}

fn order_responses(lines: &mut [(String, &'static str, Value)]) {
    let is_res =
        |line: &(String, &'static str, Value)| line.1 == "received" && line.2["t"] == "res";
    let mut start = 0;
    while start < lines.len() {
        let mut end = start;
        while end < lines.len() && is_res(&lines[end]) {
            end += 1;
        }
        if end > start {
            lines[start..end].sort_by_key(|line| line.2["id"].as_u64());
            start = end;
        } else {
            start += 1;
        }
    }
}

struct Normalizer<'a> {
    aliases: &'a [(String, String)],
    ids: HashMap<String, String>,
    stream: Option<String>,
    revisions: HashMap<String, u64>,
}

impl Normalizer<'_> {
    fn went_back(&mut self, fields: &Map<String, Value>) -> Option<String> {
        let stream = self.stream.as_deref()?;
        let revision = fields.get("revision")?.as_u64()?;
        let thing = fields
            .get("sessionId")
            .or_else(|| fields.get("session").and_then(|session| session.get("id")))
            .or_else(|| fields.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let key = format!("{stream} {thing}");
        let last = self.revisions.insert(key, revision);
        last.filter(|last| revision < *last)
            .map(|last| format!("<revision went back from {last} to {revision}>"))
    }

    fn value(&mut self, key: Option<&str>, value: &Value) -> Value {
        if let Some(key) = key {
            let placeholder = match key {
                "cursor" | "resumeCursor" => Some("<cursor>"),
                "bootId" => Some("<boot>"),
                "environmentId" => Some("<environment>"),
                "revision" | "base" => Some("<revision>"),
                _ if key.ends_with("At") && value.is_number() => Some("<time>"),
                _ if key.ends_with("Ms") && value.is_number() => Some("<duration>"),
                _ => None,
            };
            if let Some(placeholder) = placeholder.filter(|_| !value.is_null()) {
                return Value::String(placeholder.to_owned());
            }
        }
        match value {
            Value::Object(fields) => {
                let went_back = self.went_back(fields);
                Value::Object(
                    fields
                        .iter()
                        .map(|(key, value)| match &went_back {
                            Some(back) if key == "revision" => {
                                (key.clone(), Value::String(back.clone()))
                            }
                            _ => (key.clone(), self.value(Some(key), value)),
                        })
                        .collect::<Map<String, Value>>(),
                )
            }
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| self.value(None, item)).collect())
            }
            Value::String(text) => Value::String(self.text(text)),
            other => other.clone(),
        }
    }

    fn text(&mut self, text: &str) -> String {
        let mut text = text.to_owned();
        for (from, to) in self.aliases {
            text = text.replace(from.as_str(), to);
        }
        if is_hash(&text) {
            return self.placeholder("hash", &text);
        }
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some(at) = find_uuid(rest) {
            out.push_str(&rest[..at]);
            let uuid = rest[at..at + 36].to_owned();
            out.push_str(&self.placeholder("uuid", &uuid));
            rest = &rest[at + 36..];
        }
        out.push_str(rest);
        out
    }

    fn placeholder(&mut self, kind: &str, value: &str) -> String {
        let next = self.ids.len() + 1;
        self.ids
            .entry(value.to_owned())
            .or_insert_with(|| format!("<{kind}:{next}>"))
            .clone()
    }
}

fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn find_uuid(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    (0..bytes.len().saturating_sub(35)).find(|&at| {
        bytes[at..at + 36].iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
    })
}

pub fn check(golden: &str, actual: &[Value]) -> Result<Vec<String>, String> {
    let golden: Vec<Value> = golden
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("a golden line is JSON"))
        .collect();
    if golden.len() != actual.len() {
        return Err(format!(
            "the golden has {} frames, the run {}; the run's frames:\n{}",
            golden.len(),
            actual.len(),
            render(actual)
        ));
    }
    let golden = renumbered(&golden, &golden);
    let actual = renumbered(&golden, actual);
    let mut extra = Vec::new();
    let mut failures = Vec::new();
    for (index, (want, got)) in golden.iter().zip(&actual).enumerate() {
        compare(want, got, &format!("/{index}"), &mut extra, &mut failures);
    }
    if failures.is_empty() {
        Ok(extra)
    } else {
        Err(failures.join("\n"))
    }
}

fn renumbered(want: &[Value], got: &[Value]) -> Vec<Value> {
    let mut order: Vec<String> = Vec::new();
    for (want, got) in want.iter().zip(got) {
        recorded_placeholders(want, got, &mut order);
    }
    let numbers: HashMap<&str, String> = order
        .iter()
        .enumerate()
        .map(|(index, old)| {
            let kind = &old[1..old.find(':').unwrap()];
            (old.as_str(), format!("<{kind}:{}>", index + 1))
        })
        .collect();
    got.iter()
        .map(|value| replace_placeholders(value, &numbers))
        .collect()
}

fn recorded_placeholders(want: &Value, got: &Value, order: &mut Vec<String>) {
    match (want, got) {
        (Value::Object(want), Value::Object(got)) => {
            for (key, value) in want {
                if let Some(actual) = got.get(key) {
                    recorded_placeholders(value, actual, order);
                }
            }
        }
        (Value::Array(want), Value::Array(got)) if want.len() == got.len() => {
            for (want, got) in want.iter().zip(got) {
                recorded_placeholders(want, got, order);
            }
        }
        (_, Value::String(text)) => {
            for found in placeholders(text) {
                if !order.iter().any(|seen| seen == found) {
                    order.push(found.to_owned());
                }
            }
        }
        _ => {}
    }
}

fn replace_placeholders(value: &Value, numbers: &HashMap<&str, String>) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), replace_placeholders(value, numbers)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| replace_placeholders(item, numbers))
                .collect(),
        ),
        Value::String(text) => {
            let mut out = String::new();
            let mut rest = text.as_str();
            for found in placeholders(text) {
                let at = rest.find(found).unwrap();
                out.push_str(&rest[..at]);
                out.push_str(numbers.get(found).map_or(found, String::as_str));
                rest = &rest[at + found.len()..];
            }
            out.push_str(rest);
            Value::String(out)
        }
        other => other.clone(),
    }
}

fn placeholders(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find('<').map(|at| at + from) {
        let rest = &text[at..];
        let kind = ["<uuid:", "<hash:"]
            .into_iter()
            .find(|prefix| rest.starts_with(prefix));
        let end = kind.and_then(|prefix| {
            let digits = rest[prefix.len()..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            (digits > 0 && rest[prefix.len() + digits..].starts_with('>'))
                .then_some(prefix.len() + digits + 1)
        });
        match end {
            Some(end) => {
                found.push(&text[at..at + end]);
                from = at + end;
            }
            None => from = at + 1,
        }
    }
    found
}

fn compare(
    want: &Value,
    got: &Value,
    pointer: &str,
    extra: &mut Vec<String>,
    failures: &mut Vec<String>,
) {
    match (want, got) {
        (Value::Object(want), Value::Object(got)) => {
            for (key, value) in want {
                let at = format!("{pointer}/{}", escape(key));
                match got.get(key) {
                    Some(actual) => compare(value, actual, &at, extra, failures),
                    None => failures.push(format!("missing field {at}")),
                }
            }
            for key in got.keys().filter(|key| !want.contains_key(*key)) {
                extra.push(format!("{pointer}/{}", escape(key)));
            }
        }
        (Value::Array(want), Value::Array(got)) => {
            if want.len() != got.len() {
                failures.push(format!(
                    "{pointer}: {} items, the golden has {}",
                    got.len(),
                    want.len()
                ));
                return;
            }
            for (index, (want, got)) in want.iter().zip(got).enumerate() {
                compare(want, got, &format!("{pointer}/{index}"), extra, failures);
            }
        }
        _ if want == got => {}
        _ => failures.push(format!("changed field {pointer}: golden {want}, got {got}")),
    }
}

fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn render(lines: &[Value]) -> String {
    lines
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn golden_path(area: &str, name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/goldens")
        .join(area)
        .join(format!("{name}.jsonl"))
}

pub fn assert_golden(area: &str, name: &str, log: &Recorder) {
    let path = golden_path(area, name);
    let actual = log.lines();
    let golden = match std::fs::read_to_string(&path) {
        Ok(golden) => golden,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            assert!(
                std::env::var_os(UPDATE_ENV).is_some_and(|value| value == "1"),
                "golden {area}/{name} is missing; {UPDATE_ENV}=1 records it at {}",
                path.display()
            );
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, render(&actual) + "\n").unwrap();
            eprintln!(
                "golden {area}/{name}: recorded {} for approval",
                path.display()
            );
            return;
        }
        Err(error) => panic!("cannot read {}: {error}", path.display()),
    };
    match check(&golden, &actual) {
        Ok(extra) => {
            for pointer in extra {
                eprintln!("golden {area}/{name}: extra field {pointer}");
            }
        }
        Err(failure) => panic!("golden {area}/{name} differs:\n{failure}"),
    }
}

fn record(log: &Recorder, name: &str, extra: Option<(&str, Value)>) {
    log.push(
        "sent",
        json!({"t": "req", "id": 1, "method": "projects.open", "params": {"cwd": "/p"}}),
    );
    let mut result =
        json!({"id": "6b0b1c43-3f5c-4f2d-9d55-5c0f0e0f8a10", "cwd": "/p", "name": name});
    if let Some((key, value)) = extra {
        result[key] = value;
    }
    log.push("received", json!({"t": "res", "id": 1, "ok": result}));
}

fn sample(name: &str, extra: Option<(&str, Value)>) -> Recorder {
    let log = Recorder::new();
    log.step("open");
    record(&log, name, extra);
    log
}

const SAMPLE_GOLDEN: &str = r#"{"step":"open","dir":"sent","frame":{"t":"req","id":1,"method":"projects.open","params":{"cwd":"/p"}}}
{"step":"open","dir":"received","frame":{"t":"res","id":1,"ok":{"id":"<uuid:1>","cwd":"/p","name":"p"}}}
"#;

#[test]
fn extra_field_warns() {
    let log = sample("p", Some(("pinned", json!(true))));
    assert_eq!(
        check(SAMPLE_GOLDEN, &log.lines()),
        Ok(vec!["/1/frame/ok/pinned".to_owned()])
    );
}

#[test]
fn an_extra_id_ahead_of_the_recorded_ones_warns() {
    const GOLDEN: &str =
        r#"{"step":"s","dir":"received","frame":{"a":"<uuid:1>","b":"<uuid:2>","c":"<uuid:1>"}}"#;
    let line = |extra: &str, a: &str, b: &str, c: &str| {
        json!({"step": "s", "dir": "received",
               "frame": {"new": extra, "a": a, "b": b, "c": c}})
    };
    assert_eq!(
        check(
            GOLDEN,
            &[line("<uuid:1>", "<uuid:2>", "<uuid:3>", "<uuid:2>")]
        ),
        Ok(vec!["/0/frame/new".to_owned()])
    );
    let failure = check(
        GOLDEN,
        &[line("<uuid:1>", "<uuid:2>", "<uuid:2>", "<uuid:2>")],
    );
    assert_eq!(
        failure.unwrap_err(),
        "changed field /0/frame/b: golden \"<uuid:2>\", got \"<uuid:1>\""
    );
}

#[test]
fn changed_field_fails() {
    let failure = check(SAMPLE_GOLDEN, &sample("q", None).lines()).unwrap_err();
    assert_eq!(
        failure,
        "changed field /1/frame/ok/name: golden \"p\", got \"q\""
    );
}

#[test]
fn missing_field_fails() {
    let log = sample("p", None);
    let mut lines = log.lines();
    lines[1]["frame"]["ok"]
        .as_object_mut()
        .unwrap()
        .remove("cwd");
    let failure = check(SAMPLE_GOLDEN, &lines).unwrap_err();
    assert_eq!(failure, "missing field /1/frame/ok/cwd");
}

#[test]
fn welcome_is_ignored() {
    let log = Recorder::new();
    log.step("open");
    log.push(
        "received",
        json!({"t": "welcome", "protocol": 1, "bootId": "b", "environmentId": "e",
               "namespace": "dev", "build": "x", "methods": ["projects.open", "a.later.method"],
               "topics": [], "capabilities": []}),
    );
    record(&log, "p", None);
    assert_eq!(check(SAMPLE_GOLDEN, &log.lines()), Ok(Vec::new()));
}

#[test]
fn a_revision_that_goes_back_fails() {
    const GOLDEN: &str = r#"{"step":"s","dir":"received","frame":{"t":"res","id":1,"ok":{"sessionId":"a","revision":"<revision>"}}}
{"step":"s","dir":"received","frame":{"t":"res","id":2,"ok":{"sessionId":"b","revision":"<revision>"}}}
{"step":"s","dir":"received","frame":{"t":"res","id":3,"ok":{"sessionId":"a","revision":"<revision>"}}}
"#;
    let run = |revisions: [u64; 3]| {
        let log = Recorder::new();
        log.step("s");
        for (id, (session, revision)) in ["a", "b", "a"].into_iter().zip(revisions).enumerate() {
            log.push(
                "received",
                json!({"t": "res", "id": id + 1, "ok": {"sessionId": session, "revision": revision}}),
            );
        }
        check(GOLDEN, &log.lines())
    };
    assert_eq!(run([4, 1, 9]), Ok(Vec::new()));
    assert_eq!(run([4, 9, 4]), Ok(Vec::new()));
    assert_eq!(
        run([4, 1, 3]).unwrap_err(),
        "changed field /2/frame/ok/revision: golden \"<revision>\", got \"<revision went back from 4 to 3>\""
    );
}

#[test]
fn a_replayed_command_may_repeat_an_older_revision() {
    const GOLDEN: &str = r#"{"step":"s","dir":"sent","frame":{"t":"req","id":1,"method":"m","commandId":"c1"}}
{"step":"s","dir":"received","frame":{"t":"res","id":1,"ok":{"sessionId":"a","revision":"<revision>"}}}
{"step":"s","dir":"sent","frame":{"t":"req","id":2,"method":"m","commandId":"c2"}}
{"step":"s","dir":"received","frame":{"t":"res","id":2,"ok":{"sessionId":"a","revision":"<revision>"}}}
{"step":"s","dir":"sent","frame":{"t":"req","id":3,"method":"m","commandId":"c1"}}
{"step":"s","dir":"received","frame":{"t":"res","id":3,"ok":{"sessionId":"a","revision":"<revision>"}}}
"#;
    let log = Recorder::new();
    log.step("s");
    for (id, command, revision) in [(1, "c1", 2), (2, "c2", 3), (3, "c1", 2)] {
        log.push(
            "sent",
            json!({"t": "req", "id": id, "method": "m", "commandId": command}),
        );
        log.push(
            "received",
            json!({"t": "res", "id": id, "ok": {"sessionId": "a", "revision": revision}}),
        );
    }
    assert_eq!(check(GOLDEN, &log.lines()), Ok(Vec::new()));
}

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use minicode_protocol::WireError;
use minicode_protocol::binary::InputKind;
use minicode_protocol::frames::EndReason;
use minicode_protocol::terminals::{TerminalEvent, TerminalSnapshot, TerminalTopicParams};
use serde_json::{Value, json};

use crate::terminal_input::{
    AttachmentSink, Scheduler, TerminalInputHandlers, TerminalInputLoss, TerminalInputSubscription,
    TerminalInputs, TerminalLink, TerminalOpener,
};

type Effects = Rc<RefCell<Vec<Value>>>;

const SHOWN_TEXT_BYTES: usize = 64;

fn shown(bytes: &[u8]) -> Value {
    if bytes.len() > SHOWN_TEXT_BYTES {
        json!({ "bytes": bytes.len() })
    } else {
        json!({ "text": String::from_utf8_lossy(bytes) })
    }
}

fn merge(mut base: Value, extra: Value) -> Value {
    if let (Some(base), Some(extra)) = (base.as_object_mut(), extra.as_object()) {
        base.extend(extra.clone());
    }
    base
}

type Timer = (Duration, u64, Box<dyn FnOnce()>);

#[derive(Default)]
struct Clock {
    now: Duration,
    timers: Vec<Timer>,
}

#[derive(Clone, Default)]
struct FakeScheduler(Rc<RefCell<Clock>>);

impl Scheduler for FakeScheduler {
    fn set_timeout(&self, id: u64, delay: Duration, fire: Box<dyn FnOnce()>) {
        let mut clock = self.0.borrow_mut();
        let at = clock.now + delay;
        clock.timers.push((at, id, fire));
    }

    fn clear_timeout(&self, id: u64) {
        self.0
            .borrow_mut()
            .timers
            .retain(|(_, timer, _)| *timer != id);
    }
}

impl FakeScheduler {
    fn advance(&self, by: Duration) {
        self.0.borrow_mut().now += by;
        loop {
            let due = {
                let mut clock = self.0.borrow_mut();
                let now = clock.now;
                let next = clock
                    .timers
                    .iter()
                    .enumerate()
                    .filter(|(_, (at, _, _))| *at <= now)
                    .min_by_key(|(_, (at, _, _))| *at)
                    .map(|(index, _)| index);
                next.map(|index| clock.timers.remove(index))
            };
            match due {
                Some((_, _, fire)) => fire(),
                None => break,
            }
        }
    }
}

struct FakeLink {
    id: String,
    generation: usize,
    effects: Effects,
}

impl TerminalLink for FakeLink {
    fn input(&self, bytes: &[u8], kind: InputKind) {
        let frame = match kind {
            InputKind::Unit(seq) => json!({ "seq": seq }),
            InputKind::Reply => json!({ "reply": true }),
        };
        let base = json!({ "id": self.id, "generation": self.generation });
        self.effects
            .borrow_mut()
            .push(json!({ "input": merge(merge(base, frame), shown(bytes)) }));
    }

    fn close(&self) {
        self.effects
            .borrow_mut()
            .push(json!({ "close": { "id": self.id, "generation": self.generation } }));
    }
}

struct FakeOpener {
    id: String,
    sinks: Rc<RefCell<Vec<AttachmentSink>>>,
    effects: Effects,
}

impl TerminalOpener for FakeOpener {
    fn open(&self, params: TerminalTopicParams, sink: AttachmentSink) -> Rc<dyn TerminalLink> {
        self.sinks.borrow_mut().push(sink);
        let generation = self.sinks.borrow().len();
        self.effects.borrow_mut().push(json!({
            "open": { "id": self.id, "generation": generation, "inputStream": params.input_stream }
        }));
        Rc::new(FakeLink {
            id: self.id.clone(),
            generation,
            effects: self.effects.clone(),
        })
    }
}

struct FakeHandlers {
    id: String,
    effects: Effects,
}

impl FakeHandlers {
    fn push(&self, kind: &str, value: Value) {
        let value = merge(json!({ "id": self.id }), value);
        self.effects.borrow_mut().push(json!({ kind: value }));
    }
}

impl TerminalInputHandlers for FakeHandlers {
    fn snapshot(&self, data: &TerminalSnapshot, _: &str) {
        self.push("snapshot", json!({ "replayBytes": data.replay_bytes }));
    }

    fn event(&self, data: &TerminalEvent, _: &str) {
        self.push("event", json!({ "data": data }));
    }

    fn replay(&self, bytes: &[u8]) {
        self.push("replay", json!({ "text": String::from_utf8_lossy(bytes) }));
    }

    fn output(&self, offset: u64, bytes: &[u8]) {
        self.push(
            "output",
            json!({ "offset": offset, "text": String::from_utf8_lossy(bytes) }),
        );
    }

    fn error(&self, error: &WireError) {
        self.push("error", json!({ "error": error }));
    }

    fn end(&self, reason: EndReason, _: Option<&str>) {
        self.push("end", json!({ "reason": reason }));
    }

    fn lost(&self, loss: TerminalInputLoss) {
        self.push(
            "lost",
            json!({ "fate": loss.fate.as_str(), "bytes": loss.bytes }),
        );
    }
}

fn field<'a>(step: &'a Value, name: &str) -> Result<&'a str, String> {
    step[name]
        .as_str()
        .ok_or_else(|| format!("step {step} has no {name}"))
}

fn typed<T: serde::de::DeserializeOwned>(value: &Value, what: &str) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|error| format!("{what}: {error}"))
}

pub fn run_terminal_input_trace(steps: &Value) -> Result<Value, String> {
    let steps = steps.as_array().ok_or("steps is not a list")?;
    let scheduler = FakeScheduler::default();
    let mut minted = 0;
    let inputs = TerminalInputs::new(Rc::new(scheduler.clone()), move || {
        minted += 1;
        format!("stream-{minted}")
    });
    let effects: Effects = Rc::default();
    let mut sinks: HashMap<String, Rc<RefCell<Vec<AttachmentSink>>>> = HashMap::new();
    let mut subscriptions: HashMap<String, TerminalInputSubscription> = HashMap::new();
    let mut out = Vec::new();
    for step in steps {
        effects.borrow_mut().clear();
        let id = step["id"].as_str().unwrap_or_default().to_owned();
        let env = step["env"].as_str().map(str::to_owned);
        let sink = |sinks: &HashMap<String, Rc<RefCell<Vec<AttachmentSink>>>>| -> Result<AttachmentSink, String> {
            let opened = sinks.get(&id).ok_or_else(|| format!("no attachment {id}"))?.borrow();
            let generation = step["generation"]
                .as_u64()
                .and_then(|g| usize::try_from(g).ok())
                .unwrap_or(opened.len());
            opened
                .get(generation.wrapping_sub(1))
                .cloned()
                .ok_or_else(|| format!("no generation {generation} of {id}"))
        };
        match step["do"].as_str() {
            Some("subscribe") => {
                let opened = Rc::new(RefCell::new(Vec::new()));
                sinks.insert(id.clone(), opened.clone());
                let subscription = inputs.subscribe(
                    env,
                    TerminalTopicParams {
                        app: None,
                        terminal_id: field(step, "terminal")?.to_owned(),
                        input_stream: None,
                    },
                    Rc::new(FakeOpener {
                        id: id.clone(),
                        sinks: opened,
                        effects: effects.clone(),
                    }),
                    Rc::new(FakeHandlers {
                        id: id.clone(),
                        effects: effects.clone(),
                    }),
                );
                subscriptions.insert(id, subscription);
            }
            Some("write") => {
                let bytes = match step["size"].as_u64() {
                    Some(size) => vec![0; usize::try_from(size).map_err(|e| e.to_string())?],
                    None => step["text"]
                        .as_str()
                        .unwrap_or_default()
                        .as_bytes()
                        .to_vec(),
                };
                let subscription = subscriptions.get(&id).ok_or("no subscription")?;
                if let Err(refused) = subscription.write(&bytes) {
                    effects.borrow_mut().push(json!({ "refused": refused }));
                }
            }
            Some("reply") => subscriptions
                .get(&id)
                .ok_or("no subscription")?
                .reply(field(step, "text")?.as_bytes()),
            Some("close") => subscriptions.get(&id).ok_or("no subscription")?.close(),
            Some("forget") => inputs.forget(env, field(step, "terminal")?),
            Some("snapshot") => {
                let input = step["applied"].as_u64().map(|applied| {
                    json!({ "applied": applied, "started": step["started"].as_bool().unwrap_or(false) })
                });
                let data: TerminalSnapshot = typed(
                    &json!({ "cols": 80, "rows": 24, "truncated": false, "end": 0,
                        "replayBytes": step["replayBytes"].as_u64().unwrap_or(0), "input": input }),
                    "snapshot",
                )?;
                sink(&sinks)?.snapshot(data, "c".into());
            }
            Some("event") => {
                let data: TerminalEvent = typed(
                    &json!({ "inputAck": step["ack"], "inputRefused": step["refused"], "exit": step["exit"] }),
                    "event",
                )?;
                sink(&sinks)?.event(data, "c".into());
            }
            Some("replay") => sink(&sinks)?.replay(field(step, "text")?.as_bytes().to_vec()),
            Some("end") => {
                let reason: EndReason = typed(&step["reason"], "end reason")?;
                sink(&sinks)?.end(reason, Some("c".into()));
            }
            Some("tick") => scheduler.advance(Duration::from_millis(
                step["ms"].as_u64().ok_or("tick.ms is not a number")?,
            )),
            other => return Err(format!("unknown terminal input step {other:?}")),
        }
        out.push(Value::Array(effects.borrow().clone()));
    }
    Ok(Value::Array(out))
}

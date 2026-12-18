use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use futures::executor::LocalPool;
use futures::future::LocalBoxFuture;
use futures::task::LocalSpawnExt;
use minicode_protocol::Namespace;
use minicode_protocol::notifications::Notification;
use serde_json::{Value, json};

use crate::activity::ActivityReporter;
use crate::delivery::{Claimed, Deliveries, Delivery, NotificationShell, NotificationSource};

type Effects = Rc<RefCell<Vec<Value>>>;

#[derive(Default)]
struct Server {
    rows: Vec<Notification>,
    elsewhere: HashSet<String>,
    claimed: HashSet<String>,
    consumed: HashSet<String>,
}

struct FakeSource {
    key: String,
    env: Option<String>,
    namespace: Option<Namespace>,
    server: Rc<RefCell<Server>>,
    effects: Effects,
}

impl FakeSource {
    fn record(&self, method: &str, params: Value) {
        self.effects
            .borrow_mut()
            .push(json!({ "call": { "key": self.key, "method": method, "params": params } }));
    }

    fn won(
        &self,
        ids: &[String],
        taken: impl Fn(&Server) -> &HashSet<String>,
    ) -> Vec<Notification> {
        let server = self.server.borrow();
        server
            .rows
            .iter()
            .filter(|row| ids.contains(&row.id) && !taken(&server).contains(&row.id))
            .cloned()
            .collect()
    }
}

impl NotificationSource for FakeSource {
    fn env(&self) -> Option<&str> {
        self.env.as_deref()
    }

    fn namespace(&self) -> Option<Namespace> {
        self.namespace
    }

    fn claim(
        &self,
        ids: Vec<String>,
    ) -> LocalBoxFuture<'static, Result<Vec<Notification>, String>> {
        self.record("notifications.claim", json!({ "ids": ids }));
        let won: Vec<Notification> = self
            .won(&ids, |server| &server.claimed)
            .into_iter()
            .filter(|row| !self.server.borrow().elsewhere.contains(&row.id))
            .collect();
        self.server
            .borrow_mut()
            .claimed
            .extend(won.iter().map(|row| row.id.clone()));
        Box::pin(async move { Ok(won) })
    }

    fn consume_open(
        &self,
        ids: Vec<String>,
    ) -> LocalBoxFuture<'static, Result<Vec<Notification>, String>> {
        self.record("notifications.consumeOpen", json!({ "ids": ids }));
        let won = self.won(&ids, |server| &server.consumed);
        self.server
            .borrow_mut()
            .consumed
            .extend(won.iter().map(|row| row.id.clone()));
        Box::pin(async move { Ok(won) })
    }

    fn open(&self, id: String) -> LocalBoxFuture<'static, Result<(), String>> {
        self.record("notifications.open", json!({ "id": id }));
        Box::pin(async { Ok(()) })
    }
}

struct FakeShell {
    key: String,
    effects: Effects,
    taking: Rc<RefCell<VecDeque<oneshot::Sender<Vec<String>>>>>,
}

impl NotificationShell for FakeShell {
    fn take_open(
        &self,
        namespace: Namespace,
    ) -> LocalBoxFuture<'static, Result<Vec<String>, String>> {
        self.effects
            .borrow_mut()
            .push(json!({ "takeOpen": { "key": self.key, "namespace": namespace.as_str() } }));
        let (sender, receiver) = oneshot::channel();
        self.taking.borrow_mut().push_back(sender);
        Box::pin(async move { receiver.await.map_err(|error| error.to_string()) })
    }

    fn show(
        &self,
        batch: Vec<Claimed>,
        env: Option<String>,
    ) -> LocalBoxFuture<'static, Result<(), String>> {
        let identifiers: Vec<String> = batch
            .into_iter()
            .map(|claimed| claimed.identifier)
            .collect();
        self.effects
            .borrow_mut()
            .push(json!({ "show": { "key": self.key, "env": env, "identifiers": identifiers } }));
        Box::pin(async { Ok(()) })
    }

    fn open(
        &self,
        intent: Notification,
        env: Option<String>,
    ) -> LocalBoxFuture<'static, Result<(), String>> {
        self.effects
            .borrow_mut()
            .push(json!({ "open": { "key": self.key, "env": env, "id": intent.id } }));
        Box::pin(async { Ok(()) })
    }

    fn on_error(&self, error: String) {
        self.effects
            .borrow_mut()
            .push(json!({ "error": { "key": self.key, "message": error } }));
    }
}

fn text(step: &Value, field: &str) -> Result<String, String> {
    step[field]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("step {step} has no {field}"))
}

fn ids(step: &Value) -> Result<Vec<String>, String> {
    serde_json::from_value(step["ids"].clone()).map_err(|error| format!("ids: {error}"))
}

pub fn run_delivery_trace(steps: &Value) -> Result<Value, String> {
    let steps = steps.as_array().ok_or("steps is not a list")?;
    let mut pool = LocalPool::new();
    let spawner = pool.spawner();
    let deliveries = Deliveries::new(move |future| {
        let _ = spawner.spawn_local(future);
    });
    let effects: Effects = Rc::default();
    let taking = Rc::new(RefCell::new(VecDeque::new()));
    let mut servers: HashMap<String, Rc<RefCell<Server>>> = HashMap::new();
    let mut attached: HashMap<String, Delivery> = HashMap::new();
    let mut out = Vec::new();
    for step in steps {
        effects.borrow_mut().clear();
        match step["do"].as_str() {
            Some("attach") => {
                let key = text(step, "key")?;
                let server = servers.entry(key.clone()).or_default().clone();
                let namespace = match step.get("namespace") {
                    Some(Value::Null) => None,
                    Some(value) => Some(
                        serde_json::from_value(value.clone())
                            .map_err(|error| format!("namespace: {error}"))?,
                    ),
                    None => Some(Namespace::Prod),
                };
                let source = FakeSource {
                    key: key.clone(),
                    env: step["env"].as_str().map(str::to_owned),
                    namespace,
                    server,
                    effects: effects.clone(),
                };
                let shell = FakeShell {
                    key: key.clone(),
                    effects: effects.clone(),
                    taking: taking.clone(),
                };
                attached.insert(key, deliveries.attach(Rc::new(source), Rc::new(shell)));
            }
            Some("rows") => {
                let key = text(step, "key")?;
                let rows: Vec<Notification> = serde_json::from_value(step["rows"].clone())
                    .map_err(|error| format!("rows: {error}"))?;
                if let Some(server) = servers.get(&key) {
                    server.borrow_mut().rows = rows.clone();
                }
                if let Some(delivery) = attached.get(&key) {
                    delivery.rows(rows);
                }
            }
            Some("claimedElsewhere") => {
                let key = text(step, "key")?;
                if let Some(server) = servers.get(&key) {
                    server.borrow_mut().elsewhere.extend(ids(step)?);
                }
            }
            Some("taken") => {
                if let Some(sender) = taking.borrow_mut().pop_front() {
                    let _ = sender.send(ids(step)?);
                }
            }
            Some("opened") => {
                if let Some(delivery) = attached.get(&text(step, "key")?) {
                    delivery.opened();
                }
            }
            Some("dispose") => {
                attached.remove(&text(step, "key")?);
            }
            other => return Err(format!("unknown delivery step {other:?}")),
        }
        pool.run_until_stalled();
        out.push(Value::Array(effects.borrow().clone()));
    }
    Ok(Value::Array(out))
}

pub fn run_activity_trace(steps: &Value) -> Result<Value, String> {
    let steps = steps.as_array().ok_or("steps is not a list")?;
    let sent = Rc::new(RefCell::new(false));
    let recorded = sent.clone();
    let mut reporter = ActivityReporter::new(move || *recorded.borrow_mut() = true);
    let origin = Instant::now();
    let mut out = Vec::new();
    for step in steps {
        let at = step["at"].as_u64().ok_or("step.at is not a number")?;
        let focused = step["focused"]
            .as_bool()
            .ok_or("step.focused is not a bool")?;
        *sent.borrow_mut() = false;
        if step["dispose"].as_bool() == Some(true) {
            reporter.dispose();
        }
        if step["input"].as_bool() == Some(true) {
            reporter.input(origin + Duration::from_millis(at), focused);
        }
        out.push(Value::Bool(*sent.borrow()));
    }
    Ok(Value::Array(out))
}

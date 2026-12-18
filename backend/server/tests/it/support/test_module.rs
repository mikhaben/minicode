use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures::FutureExt;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::binary::InputKind;
use minicode_protocol::{Attrs, Method, Topic, TopicKind};
use minicode_runtime::{
    Admitted, BINARY_FEATURE, CallContext, Module, ModuleId, Registrar, Registry, Running,
    TopicHandler, TopicInput, TopicItem, TopicStep, TopicStream, topic_params, watch_stream,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, watch};

pub const WAIT: Duration = Duration::from_secs(10);

const MIB: usize = 1024 * 1024;

const SOCKET_AND_WEBVIEW: Attrs = Attrs {
    webview: true,
    remote: true,
    command: false,
};
const LOCAL: Attrs = Attrs {
    webview: true,
    remote: false,
    command: false,
};
const COMMAND: Attrs = Attrs {
    webview: true,
    remote: true,
    command: true,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Word {
    pub word: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Label {
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Size {
    pub bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub label: String,
    #[serde(default)]
    pub fail: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Effect {
    pub label: String,
    #[serde(default)]
    pub sleep_secs: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Empty {}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeltaParams {
    #[serde(default)]
    pub fail: bool,
    #[serde(default)]
    pub snapshot_bytes: usize,
    #[serde(default)]
    pub events: Vec<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StreamParams {
    #[serde(default)]
    pub ignore_features: bool,
    #[serde(default)]
    pub report_refusals: bool,
    #[serde(default)]
    pub refusal_bytes: usize,
}

pub struct TestEcho;
impl Method for TestEcho {
    const NAME: &'static str = "test.echo";
    const ATTRS: Attrs = SOCKET_AND_WEBVIEW;
    type Params = Word;
    type Result = Word;
}

pub struct TestSlow;
impl Method for TestSlow {
    const NAME: &'static str = "test.slow";
    const ATTRS: Attrs = LOCAL;
    type Params = Label;
    type Result = Label;
}

pub struct TestLarge;
impl Method for TestLarge {
    const NAME: &'static str = "test.large";
    const ATTRS: Attrs = SOCKET_AND_WEBVIEW;
    type Params = Size;
    type Result = String;
}

pub struct TestRecord;
impl Method for TestRecord {
    const NAME: &'static str = "test.record";
    const ATTRS: Attrs = COMMAND;
    type Params = Record;
    type Result = Label;
}

pub struct TestGate;
impl Method for TestGate {
    const NAME: &'static str = "test.gate";
    const ATTRS: Attrs = COMMAND;
    type Params = Label;
    type Result = Label;
}

pub struct TestEffect;
impl Method for TestEffect {
    const NAME: &'static str = "test.effect";
    const ATTRS: Attrs = COMMAND;
    type Params = Effect;
    type Result = Label;
}

pub struct TestValue;
impl Topic for TestValue {
    const NAME: &'static str = "test.value";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = SOCKET_AND_WEBVIEW;
    type Params = Empty;
    type Snapshot = Value;
    type Event = Value;
}

pub struct TestDelta;
impl Topic for TestDelta {
    const NAME: &'static str = "test.delta";
    const KIND: TopicKind = TopicKind::Delta;
    const ATTRS: Attrs = Attrs {
        webview: false,
        remote: true,
        command: false,
    };
    type Params = DeltaParams;
    type Snapshot = Value;
    type Event = Value;
}

pub struct TestStream;
impl Topic for TestStream {
    const NAME: &'static str = "test.stream";
    const KIND: TopicKind = TopicKind::Stream;
    const ATTRS: Attrs = LOCAL;
    type Params = StreamParams;
    type Snapshot = Value;
    type Event = Value;
}

pub struct TestFlood;
impl Topic for TestFlood {
    const NAME: &'static str = "test.flood";
    const KIND: TopicKind = TopicKind::Delta;
    const ATTRS: Attrs = SOCKET_AND_WEBVIEW;
    type Params = Empty;
    type Snapshot = Value;
    type Event = Value;
}

pub struct TestModule {
    log: Mutex<Vec<String>>,
    logged: watch::Sender<usize>,
    gates: Mutex<HashMap<String, Arc<Notify>>>,
    value: watch::Sender<TopicItem>,
    output: Mutex<Option<mpsc::UnboundedSender<TopicStep>>>,
}

impl TestModule {
    pub fn new() -> Arc<TestModule> {
        Arc::new(TestModule {
            log: Mutex::new(Vec::new()),
            logged: watch::channel(0).0,
            gates: Mutex::new(HashMap::new()),
            value: watch::channel(TopicItem {
                data: json!({ "n": 0 }).into(),
                cursor: "c0".to_owned(),
            })
            .0,
            output: Mutex::new(None),
        })
    }

    pub fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    pub fn note(&self, entry: impl Into<String>) {
        self.log.lock().unwrap().push(entry.into());
        self.logged.send_modify(|count| *count += 1);
    }

    pub async fn logged(&self, entry: &str) {
        let mut logged = self.logged.subscribe();
        tokio::time::timeout(WAIT, async {
            loop {
                if self.log.lock().unwrap().iter().any(|seen| seen == entry) {
                    return;
                }
                logged.changed().await.unwrap();
            }
        })
        .await
        .unwrap_or_else(|_| panic!("never logged {entry:?}; log: {:?}", self.log()));
    }

    pub fn gate(&self, name: &str) -> Arc<Notify> {
        self.gates
            .lock()
            .unwrap()
            .entry(name.to_owned())
            .or_default()
            .clone()
    }

    pub fn release(&self, name: &str) {
        self.gate(name).notify_one();
    }

    pub fn publish(&self, data: Value, cursor: &str) {
        self.value.send_replace(TopicItem {
            data: data.into(),
            cursor: cursor.to_owned(),
        });
    }

    pub fn emit(&self, step: TopicStep) {
        let output = self.output.lock().unwrap();
        output
            .as_ref()
            .expect("no test.stream subscription")
            .send(step)
            .unwrap();
    }
}

impl Module for TestModule {
    const ID: ModuleId = "test";

    fn api(api: &mut Registrar<Self>) {
        api.capability("test.capability");
        api.method::<TestEcho, _, _>(|_m, _ctx, word| async move { Ok(word) });

        api.method::<TestSlow, _, _>(|module, ctx, label| async move {
            module.note(format!("slow:{}:started", label.label));
            ctx.cancel.cancelled().await;
            module.note(format!("slow:{}:cancelled", label.label));
            Err(BackendError::new(
                ErrorCode::Cancelled,
                "observed the cancel",
            ))
        });

        api.method::<TestLarge, _, _>(|_m, _ctx, size| async move {
            Ok("é🙂".repeat(size.bytes / 6 + 1))
        });

        api.command::<TestRecord, _, _>(|module, _ctx, _command_id, record| async move {
            if record.fail {
                module.note(format!("record:{}:refused", record.label));
                return Err(BackendError::new(
                    ErrorCode::Conflict,
                    "refused at admission",
                ));
            }
            module.note(format!("record:{}", record.label));
            Ok(Admitted::Done(Label {
                label: record.label,
            }))
        });

        api.command::<TestGate, _, _>(|module, _ctx, _command_id, label| async move {
            module.note(format!("gate:{}:held", label.label));
            module.gate(&label.label).notified().await;
            module.note(format!("gate:{}:admitted", label.label));
            Ok(Admitted::Done(label))
        });

        api.command::<TestEffect, _, _>(|module, _ctx, _command_id, effect| async move {
            module.note(format!("effect:{}:admitted", effect.label));
            let effect = async move {
                match effect.sleep_secs {
                    Some(secs) => tokio::time::sleep(Duration::from_secs(secs)).await,
                    None => {
                        let gate = module.gate(&format!("effect:{}", effect.label));
                        gate.notified().await;
                    }
                }
                module.note(format!("effect:{}:done", effect.label));
                Ok(Label {
                    label: effect.label,
                })
            };
            Ok(Admitted::Effect(effect.boxed()))
        });

        api.topic::<TestValue>(|module| Arc::new(ValueTopic(Arc::clone(module))));
        api.topic::<TestDelta>(|module| Arc::new(DeltaTopic(Arc::clone(module))));
        api.topic::<TestStream>(|module| Arc::new(StreamTopic(Arc::clone(module))));
        api.topic::<TestFlood>(|module| Arc::new(FloodTopic(Arc::clone(module))));
    }
}

pub fn registry(module: &Arc<TestModule>) -> Registry {
    let mut registry = Registry::new();
    Arc::clone(module).bind(&mut registry);
    registry
}

struct ValueTopic(Arc<TestModule>);

#[async_trait]
impl TopicHandler for ValueTopic {
    async fn open(
        &self,
        _ctx: CallContext,
        params: Value,
        cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        topic_params::<TestValue>(params)?;
        let mut rx = self.0.value.subscribe();
        let current = rx.borrow_and_update().clone();
        let mut data = current.data.to_value();
        if let Value::Object(fields) = &mut data {
            fields.insert("received".to_owned(), json!(cursor));
        }
        let first = TopicItem {
            data: data.into(),
            cursor: current.cursor,
        };
        Ok((first, watch_stream(rx)))
    }
}

struct DeltaTopic(Arc<TestModule>);

#[async_trait]
impl TopicHandler for DeltaTopic {
    async fn open(
        &self,
        _ctx: CallContext,
        params: Value,
        cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let params = topic_params::<TestDelta>(params)?;
        if params.fail {
            return Err(BackendError::new(
                ErrorCode::Internal,
                "the test topic failed to open",
            ));
        }
        let fill = "é🙂".repeat(params.snapshot_bytes.div_ceil(6));
        let first = TopicItem {
            data: json!({ "received": cursor, "fill": fill }).into(),
            cursor: "d1".to_owned(),
        };
        let events = params
            .events
            .into_iter()
            .zip(2..)
            .map(|(data, n)| TopicItem {
                data: data.into(),
                cursor: format!("d{n}"),
            })
            .collect();
        Ok((
            first,
            Box::new(Listed {
                module: Arc::clone(&self.0),
                events,
            }),
        ))
    }
}

struct Listed {
    module: Arc<TestModule>,
    events: std::collections::VecDeque<TopicItem>,
}

impl Drop for Listed {
    fn drop(&mut self) {
        self.module.note("delta:dropped");
    }
}

#[async_trait]
impl TopicStream for Listed {
    async fn next(&mut self) -> Option<TopicStep> {
        match self.events.pop_front() {
            Some(item) => Some(TopicStep::Event(item)),
            None => futures::future::pending().await,
        }
    }
}

struct StreamTopic(Arc<TestModule>);

#[async_trait]
impl TopicHandler for StreamTopic {
    async fn open(
        &self,
        ctx: CallContext,
        params: Value,
        cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let params = topic_params::<TestStream>(params)?;
        if !params.ignore_features && !ctx.client.has_feature(BINARY_FEATURE) {
            return Err(BackendError::new(
                ErrorCode::Unsupported,
                "test.stream sends binary frames",
            )
            .with_reason("binary_required"));
        }
        let (tx, rx) = mpsc::unbounded_channel();
        *self.0.output.lock().unwrap() = Some(tx.clone());
        let first = TopicItem {
            data: json!({ "received": cursor }).into(),
            cursor: "0".to_owned(),
        };
        let input = Arc::new(Echo {
            module: Arc::clone(&self.0),
            output: tx,
            offset: Mutex::new(0),
            report_refusals: params.report_refusals,
            refusal_bytes: params.refusal_bytes,
        });
        Ok((
            first,
            Box::new(ByteStream {
                module: Arc::clone(&self.0),
                rx,
                input,
            }),
        ))
    }
}

struct ByteStream {
    module: Arc<TestModule>,
    rx: mpsc::UnboundedReceiver<TopicStep>,
    input: Arc<Echo>,
}

impl Drop for ByteStream {
    fn drop(&mut self) {
        self.module.note("stream:dropped");
    }
}

#[async_trait]
impl TopicStream for ByteStream {
    async fn next(&mut self) -> Option<TopicStep> {
        let step = self.rx.recv().await;
        if let Some(TopicStep::Bytes { offset, .. }) = &step {
            self.module.note(format!("stream:next:{offset}"));
        }
        step
    }

    fn input(&self) -> Option<Arc<dyn TopicInput>> {
        Some(self.input.clone())
    }
}

struct Echo {
    module: Arc<TestModule>,
    output: mpsc::UnboundedSender<TopicStep>,
    offset: Mutex<u64>,
    report_refusals: bool,
    refusal_bytes: usize,
}

impl TopicInput for Echo {
    fn input(&self, bytes: Bytes, kind: InputKind) -> Result<(), BackendError> {
        let kind = match kind {
            InputKind::Unit(_) => "input",
            InputKind::Reply => "reply",
        };
        self.module
            .note(format!("{kind}:{}", String::from_utf8_lossy(&bytes)));
        if bytes.starts_with(b"!") {
            let mut error = BackendError::new(
                ErrorCode::BadRequest,
                "test.stream refuses input starting with !",
            );
            if bytes.as_ref() == b"!overflow" {
                error = error.with_reason("overflow_fixture");
            }
            return Err(error);
        }
        let mut offset = self.offset.lock().unwrap();
        let at = *offset;
        *offset += bytes.len() as u64;
        let _ = self.output.send(TopicStep::Bytes { offset: at, bytes });
        Ok(())
    }

    fn refusal(&self, error: &BackendError) -> Option<Value> {
        self.report_refusals.then(|| {
            if error.reason.as_deref() == Some("overflow_fixture") {
                json!({ "refused": "x".repeat(self.refusal_bytes) })
            } else {
                json!({ "refused": error.message })
            }
        })
    }
}

struct FloodTopic(Arc<TestModule>);

#[async_trait]
impl TopicHandler for FloodTopic {
    async fn open(
        &self,
        _ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        topic_params::<TestFlood>(params.clone())?;
        let input = params
            .get("refusalBytes")
            .and_then(Value::as_u64)
            .map(|bytes| Arc::new(FloodRefusal(bytes as usize)));
        let first = TopicItem {
            data: json!("start").into(),
            cursor: "f0".to_owned(),
        };
        Ok((
            first,
            Box::new(Flood {
                module: Arc::clone(&self.0),
                next: 1,
                input,
            }),
        ))
    }
}

struct Flood {
    module: Arc<TestModule>,
    next: u64,
    input: Option<Arc<FloodRefusal>>,
}

#[async_trait]
impl TopicStream for Flood {
    async fn next(&mut self) -> Option<TopicStep> {
        tokio::task::yield_now().await;
        let cursor = format!("f{}", self.next);
        self.module.note(format!("flood:next:{}", self.next));
        self.next += 1;
        Some(TopicStep::Event(TopicItem {
            data: Value::String("x".repeat(MIB)).into(),
            cursor,
        }))
    }

    fn input(&self) -> Option<Arc<dyn TopicInput>> {
        self.input
            .as_ref()
            .map(|input| input.clone() as Arc<dyn TopicInput>)
    }
}

struct FloodRefusal(usize);

impl TopicInput for FloodRefusal {
    fn input(&self, _bytes: Bytes, _kind: InputKind) -> Result<(), BackendError> {
        Err(BackendError::new(
            ErrorCode::BadRequest,
            "fixture input refusal",
        ))
    }
    fn refusal(&self, _error: &BackendError) -> Option<Value> {
        Some(json!({ "refused": "x".repeat(self.0) }))
    }
}

impl Drop for Flood {
    fn drop(&mut self) {
        self.module.note("flood:dropped");
    }
}

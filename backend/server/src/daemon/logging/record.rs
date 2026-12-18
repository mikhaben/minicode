use std::io::Write;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use serde_json::{Map, Value};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Context, Filter, Layer};
use tracing_subscriber::registry::LookupSpan;

use super::catalog;

pub const FORMAT_VERSION: u64 = 1;

pub const RECORD_BYTES: usize = 4096;

pub const VALUE_CHARS: usize = 128;

const GENERIC_STRINGS: &[&str] = &[
    "event",
    "subsystem",
    "outcome",
    "reason",
    "code",
    "kind",
    "state",
    "phase",
    "scope",
    "level",
    "via",
    "method",
    "topic",
    "harness",
    "module",
    "job",
    "actor",
    "session",
    "session_id",
    "run",
    "run_id",
    "turn_id",
    "command_id",
    "tool_call_id",
    "client",
    "client_id",
    "client_kind",
    "connection_id",
    "device",
    "device_id",
    "environment_id",
    "env",
    "launch_id",
    "request_id",
    "upstream_id",
    "key",
    "blob",
    "project",
    "error_kind",
    "exit_class",
    "signal",
    "forge",
    "op",
    "feature",
    "asserted",
    "registered",
    "program",
    "ended_by",
];

#[derive(Default)]
pub struct Resource {
    pub build: String,
    pub boot_id: String,
    pub environment_id: OnceLock<String>,
}

pub struct PrivateJson<W> {
    writer: W,
    resource: Arc<Resource>,
    started: Instant,
}

impl<W> PrivateJson<W> {
    pub fn new(writer: W, resource: Arc<Resource>) -> Self {
        PrivateJson {
            writer,
            resource,
            started: Instant::now(),
        }
    }
}

pub fn first_party(target: &str) -> bool {
    super::FIRST_PARTY.iter().any(|name| {
        target
            .strip_prefix(name)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
    })
}

pub struct FirstParty;

impl<S> Filter<S> for FirstParty {
    fn enabled(&self, meta: &Metadata<'_>, _cx: &Context<'_, S>) -> bool {
        first_party(meta.target())
    }

    fn callsite_enabled(&self, meta: &'static Metadata<'static>) -> tracing::subscriber::Interest {
        if first_party(meta.target()) {
            tracing::subscriber::Interest::sometimes()
        } else {
            tracing::subscriber::Interest::never()
        }
    }
}

const CORRELATION: &[&str] = &[
    "connection_id",
    "request_id",
    "command_id",
    "client_id",
    "device_id",
    "session_id",
    "turn_id",
    "launch_id",
    "harness",
    "env",
    "upstream_id",
    "link_id",
    "sub_id",
];

#[derive(Default)]
struct SpanIds(Vec<(&'static str, Value)>);

impl SpanIds {
    fn absorb(&mut self, fields: Fields) {
        for (name, value) in fields.values {
            let keep = CORRELATION.contains(&name)
                && match &value {
                    Value::String(text) => safe_value(text),
                    Value::Number(_) => true,
                    _ => false,
                };
            if keep {
                self.0.retain(|(kept, _)| *kept != name);
                self.0.push((name, value));
            }
        }
    }
}

impl<S, W> Layer<S> for PrivateJson<W>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    W: for<'a> MakeWriter<'a> + 'static,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else {
            return;
        };
        let mut fields = Fields::default();
        attrs.record(&mut fields);
        let mut ids = SpanIds::default();
        ids.absorb(fields);
        span.extensions_mut().insert(ids);
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else {
            return;
        };
        let mut fields = Fields::default();
        values.record(&mut fields);
        let mut extensions = span.extensions_mut();
        match extensions.get_mut::<SpanIds>() {
            Some(ids) => ids.absorb(fields),
            None => {
                let mut ids = SpanIds::default();
                ids.absorb(fields);
                extensions.insert(ids);
            }
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let meta = event.metadata();
        if !first_party(meta.target()) {
            return;
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        if let Some(scope) = ctx.event_scope(event) {
            for span in scope {
                if let Some(ids) = span.extensions().get::<SpanIds>() {
                    for (name, value) in &ids.0 {
                        if !fields.values.iter().any(|(own, _)| own == name) {
                            fields.values.push((name, value.clone()));
                            fields.inherited.push(name);
                        }
                    }
                }
            }
        }
        let mono_ms = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let record = encode(meta, fields, &self.resource, mono_ms);
        let mut bytes = match serde_json::to_vec(&record) {
            Ok(bytes) => bytes,
            Err(_) => return,
        };
        if bytes.len() + 1 > RECORD_BYTES {
            let summary = oversize(&record, bytes.len() + 1);
            bytes = match serde_json::to_vec(&summary) {
                Ok(bytes) => bytes,
                Err(_) => return,
            };
        }
        bytes.push(b'\n');
        let _ = self.writer.make_writer().write_all(&bytes);
    }
}

#[derive(Default)]
struct Fields {
    values: Vec<(&'static str, Value)>,
    inherited: Vec<&'static str>,
}

impl Fields {
    fn push(&mut self, field: &Field, value: Value) {
        if field.name() != "message" {
            self.values.push((field.name(), value));
        }
    }
}

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.push(field, Value::String(format!("{value:?}")));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.push(field, Value::String(value.to_owned()));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.push(field, Value::from(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.push(field, Value::from(value));
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        self.push(field, i64::try_from(value).map_or(Value::Null, Value::from));
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        self.push(field, u64::try_from(value).map_or(Value::Null, Value::from));
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.push(field, Value::from(value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.push(field, Value::Bool(value));
    }

    fn record_error(&mut self, field: &Field, _value: &(dyn std::error::Error + 'static)) {
        self.push(field, Value::Null);
    }
}

pub fn safe_value(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= VALUE_CHARS
        && value.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '@' | '+' | '-')
        })
}

fn level_name(level: &Level) -> &'static str {
    match *level {
        Level::ERROR => "error",
        Level::WARN => "warn",
        Level::INFO => "info",
        Level::DEBUG => "debug",
        Level::TRACE => "trace",
    }
}

fn encode(
    meta: &Metadata<'_>,
    fields: Fields,
    resource: &Resource,
    mono_ms: u64,
) -> Map<String, Value> {
    let mut record = Map::new();
    record.insert("v".into(), FORMAT_VERSION.into());
    record.insert("ts".into(), now_text().into());
    record.insert("mono_ms".into(), mono_ms.into());
    record.insert("level".into(), level_name(meta.level()).into());
    record.insert("component".into(), meta.target().into());
    let event = fields
        .values
        .iter()
        .find(|(name, _)| *name == "event")
        .and_then(|(_, value)| value.as_str())
        .filter(|name| safe_value(name))
        .map(str::to_owned);
    let spec = event.as_deref().and_then(catalog::spec_of);
    record.insert(
        "event".into(),
        event.clone().unwrap_or_else(|| "unnamed".to_owned()).into(),
    );
    let mut elided = 0u64;
    let inherited = fields.inherited;
    for (name, value) in fields.values {
        if name == "event" {
            continue;
        }
        let allowed = inherited.contains(&name)
            || match spec {
                Some(spec) => {
                    spec.fields.contains(&name) || matches!(name, "outcome" | "subsystem")
                }
                None => match &value {
                    Value::String(_) => GENERIC_STRINGS.contains(&name),
                    Value::Null => false,
                    _ => true,
                },
            };
        let keep = allowed
            && match &value {
                Value::String(text) => safe_value(text),
                Value::Null => false,
                _ => true,
            };
        if keep && !record.contains_key(name) {
            record.insert(name.to_owned(), value);
        } else {
            elided += 1;
        }
    }
    if let (Some(file), Some(line)) = (meta.file(), meta.line()) {
        record.insert("at".into(), format!("{file}:{line}").into());
    }
    if elided > 0 {
        record.insert("elided".into(), elided.into());
    }
    record.insert("daemon_pid".into(), std::process::id().into());
    if !resource.build.is_empty() {
        record.insert("build".into(), resource.build.clone().into());
    }
    if !resource.boot_id.is_empty() {
        record.insert("boot_id".into(), resource.boot_id.clone().into());
    }
    if let Some(environment) = resource.environment_id.get() {
        record.insert("environment_id".into(), environment.clone().into());
    }
    record
}

fn oversize(record: &Map<String, Value>, actual: usize) -> Map<String, Value> {
    let mut summary = Map::new();
    for key in [
        "v",
        "ts",
        "mono_ms",
        "level",
        "component",
        "event",
        "at",
        "daemon_pid",
        "build",
        "boot_id",
        "environment_id",
    ] {
        if let Some(value) = record.get(key) {
            summary.insert(key.into(), value.clone());
        }
    }
    summary.insert("outcome".into(), "oversize".into());
    summary.insert("record_bytes".into(), (RECORD_BYTES as u64).into());
    summary.insert("asked_for".into(), (actual as u64).into());
    summary
}

pub fn now_text() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

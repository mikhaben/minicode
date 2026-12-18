//! The protocol's JSON Schema, generated from the Rust types (D59) and checked in as
//! `server/schema/protocol.schema.json` for the connector.
//!
//! One JSON Schema 2020-12 document: `$defs` holds every named type; `frames` the client and
//! server frames; `error` the wire error; `methods` each method's params, result and attributes;
//! `topics` each topic's params, snapshot, event, kind and attributes; `clientRequests` each
//! client request's params and result. Every reference points into `#/$defs`. The host decides
//! which methods, topics and client requests go in (`daemon::compose::api_document`).

use schemars::generate::SchemaSettings;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde_json::{Map, Value, json};

use super::PROTOCOL_GENERATION;
use super::frames::{ClientFrame, ServerFrame};
use super::traits::{Attrs, ClientRequestKind, Method, Topic, TopicKind};
use minicode_kernel::error::BackendError;

/// Writes `T`'s schema into the generator's definitions and returns a reference to it.
pub type SchemaFn = fn(&mut SchemaGenerator) -> Schema;

/// One method's name, attributes and schemas.
#[derive(Debug, Clone, Copy)]
pub struct MethodSpec {
    pub name: &'static str,
    pub attrs: Attrs,
    pub params: SchemaFn,
    pub result: SchemaFn,
}

/// One topic's name, kind, attributes and schemas.
#[derive(Debug, Clone, Copy)]
pub struct TopicSpec {
    pub name: &'static str,
    pub kind: TopicKind,
    pub attrs: Attrs,
    pub params: SchemaFn,
    pub snapshot: SchemaFn,
    pub event: SchemaFn,
}

/// One client request kind's name and schemas.
#[derive(Debug, Clone, Copy)]
pub struct RequestSpec {
    pub name: &'static str,
    pub params: SchemaFn,
    pub result: SchemaFn,
}

fn schema_of<T: JsonSchema>(generator: &mut SchemaGenerator) -> Schema {
    generator.subschema_for::<T>()
}

impl MethodSpec {
    pub const fn of<M: Method>() -> MethodSpec {
        MethodSpec {
            name: M::NAME,
            attrs: M::ATTRS,
            params: schema_of::<M::Params>,
            result: schema_of::<M::Result>,
        }
    }
}

impl TopicSpec {
    pub const fn of<T: Topic>() -> TopicSpec {
        TopicSpec {
            name: T::NAME,
            kind: T::KIND,
            attrs: T::ATTRS,
            params: schema_of::<T::Params>,
            snapshot: schema_of::<T::Snapshot>,
            event: schema_of::<T::Event>,
        }
    }
}

impl RequestSpec {
    pub const fn of<K: ClientRequestKind>() -> RequestSpec {
        RequestSpec {
            name: K::NAME,
            params: schema_of::<K::Params>,
            result: schema_of::<K::Result>,
        }
    }
}

/// `document` as the checked-in file holds it: keys sorted, two-space indent, a trailing newline.
pub fn render(document: &Value) -> String {
    let mut text =
        serde_json::to_string_pretty(document).expect("a JSON value always serializes to a string");
    text.push('\n');
    text
}

/// The schema of the frames plus the given methods, topics and client requests, keys sorted.
pub fn document_from(
    methods: &[MethodSpec],
    topics: &[TopicSpec],
    requests: &[RequestSpec],
) -> Value {
    let mut generator = SchemaSettings::draft2020_12().into_generator();
    let frames = json!({
        "client": reference::<ClientFrame>(&mut generator),
        "server": reference::<ServerFrame>(&mut generator),
    });
    let error = reference::<BackendError>(&mut generator);

    let mut method_table = Map::new();
    for spec in methods {
        method_table.insert(
            spec.name.to_owned(),
            json!({
                "params": Value::from((spec.params)(&mut generator)),
                "result": Value::from((spec.result)(&mut generator)),
                "attrs": spec.attrs,
            }),
        );
    }
    let mut topic_table = Map::new();
    for spec in topics {
        topic_table.insert(
            spec.name.to_owned(),
            json!({
                "params": Value::from((spec.params)(&mut generator)),
                "snapshot": Value::from((spec.snapshot)(&mut generator)),
                "event": Value::from((spec.event)(&mut generator)),
                "kind": spec.kind,
                "attrs": spec.attrs,
            }),
        );
    }
    let mut request_table = Map::new();
    for spec in requests {
        request_table.insert(
            spec.name.to_owned(),
            json!({
                "params": Value::from((spec.params)(&mut generator)),
                "result": Value::from((spec.result)(&mut generator)),
            }),
        );
    }

    let document = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "minicode-host protocol",
        "protocol": PROTOCOL_GENERATION,
        "frames": frames,
        "error": error,
        "methods": method_table,
        "topics": topic_table,
        "clientRequests": request_table,
        "$defs": generator.take_definitions(true),
    });
    sorted(document)
}

fn reference<T: JsonSchema>(generator: &mut SchemaGenerator) -> Value {
    Value::from(generator.subschema_for::<T>())
}

/// `value` with every object's keys in sorted order, so the rendered file doesn't depend on
/// insertion order.
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut entries: Vec<(String, Value)> = object.into_iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, sorted(value)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

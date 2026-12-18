use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::Value;

#[derive(Debug, Clone, Copy)]
pub enum SchemaRef<'a> {
    MethodParams(&'a str),
    MethodResult(&'a str),
    TopicSnapshot(&'a str),
    TopicEvent(&'a str),
    RequestParams(&'a str),
    RequestResult(&'a str),
}

impl SchemaRef<'_> {
    fn pointer(self) -> String {
        let (table, name, part) = match self {
            SchemaRef::MethodParams(name) => ("methods", name, "params"),
            SchemaRef::MethodResult(name) => ("methods", name, "result"),
            SchemaRef::TopicSnapshot(name) => ("topics", name, "snapshot"),
            SchemaRef::TopicEvent(name) => ("topics", name, "event"),
            SchemaRef::RequestParams(name) => ("clientRequests", name, "params"),
            SchemaRef::RequestResult(name) => ("clientRequests", name, "result"),
        };
        let name = name.replace('~', "~0").replace('/', "~1");
        format!("/{table}/{name}/{part}")
    }
}

const CLIENT_FRAMES: [&str; 5] = ["hello", "req", "cancel", "sub", "unsub"];

pub struct Schemas {
    document: Value,
    validators: Mutex<HashMap<String, Arc<jsonschema::Validator>>>,
}

impl Schemas {
    pub fn new(document: Value) -> Schemas {
        Schemas {
            document,
            validators: Mutex::new(HashMap::new()),
        }
    }

    pub fn global() -> &'static Schemas {
        static GLOBAL: OnceLock<Schemas> = OnceLock::new();
        GLOBAL.get_or_init(|| Schemas::new(minicode_host::api_document()))
    }

    pub fn frame_errors(&self, frame: &Value) -> Vec<String> {
        let client = frame
            .get("t")
            .and_then(Value::as_str)
            .is_some_and(|t| CLIENT_FRAMES.contains(&t));
        self.errors(
            if client {
                "/frames/client"
            } else {
                "/frames/server"
            },
            frame,
        )
    }

    pub fn payload_errors(&self, target: SchemaRef<'_>, value: &Value) -> Vec<String> {
        self.errors(&target.pointer(), value)
    }

    fn errors(&self, pointer: &str, value: &Value) -> Vec<String> {
        let validator = self.validator(pointer);
        validator
            .iter_errors(value)
            .map(|error| {
                format!(
                    "at {:?}: {error} (schema {})",
                    error.instance_path().as_str(),
                    error.schema_path().as_str()
                )
            })
            .collect()
    }

    fn validator(&self, pointer: &str) -> Arc<jsonschema::Validator> {
        let mut validators = self.validators.lock().unwrap();
        if let Some(validator) = validators.get(pointer) {
            return validator.clone();
        }
        assert!(
            self.document.pointer(pointer).is_some(),
            "the schema has nothing at {pointer}"
        );
        let mut root = self.document.clone();
        root["$ref"] = Value::String(format!("#{pointer}"));
        let validator =
            Arc::new(jsonschema::validator_for(&root).unwrap_or_else(|error| {
                panic!("the schema at {pointer} doesn't compile: {error}")
            }));
        validators.insert(pointer.to_owned(), validator.clone());
        validator
    }
}

pub fn assert_frame(frame: &Value) {
    let errors = Schemas::global().frame_errors(frame);
    assert!(
        errors.is_empty(),
        "frame breaks the schema:\n{}\nframe: {frame:.400}",
        errors.join("\n")
    );
}

pub fn assert_payload(target: SchemaRef<'_>, value: &Value) {
    let errors = Schemas::global().payload_errors(target, value);
    assert!(
        errors.is_empty(),
        "{target:?} breaks the schema:\n{}\nvalue: {value:.400}",
        errors.join("\n")
    );
}

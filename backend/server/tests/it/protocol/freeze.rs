use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use minicode_protocol::PROTOCOL_GENERATION;
use minicode_protocol::schema::render;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

fn fixtures() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/protocol")
}

fn baseline_name() -> String {
    format!("gen{PROTOCOL_GENERATION}-schema.json")
}

fn baseline() -> Value {
    let path = fixtures().join(baseline_name());
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{} is missing ({e}): a new generation adds its baseline (D286)",
            path.display()
        )
    });
    serde_json::from_str(&text).unwrap()
}

fn current() -> Value {
    serde_json::from_str(&render(&minicode_host::api_document())).unwrap()
}

struct Freeze<'a> {
    old_defs: &'a Map<String, Value>,
    new_defs: &'a Map<String, Value>,
    seen: HashSet<(String, String)>,
    problems: Vec<String>,
}

impl<'a> Freeze<'a> {
    fn new(old: &'a Value, new: &'a Value) -> Freeze<'a> {
        let defs = |doc: &'a Value| doc["$defs"].as_object().expect("$defs");
        Freeze {
            old_defs: defs(old),
            new_defs: defs(new),
            seen: HashSet::new(),
            problems: Vec::new(),
        }
    }

    fn table(&mut self, old: &Value, new: &Value, key: &str, parts: &[&str]) {
        let empty = Map::new();
        let new_table = new[key].as_object().unwrap_or(&empty);
        for (name, old_entry) in old[key].as_object().unwrap_or(&empty) {
            let Some(new_entry) = new_table.get(name) else {
                self.problems.push(format!("{key}.{name} was removed"));
                continue;
            };
            if old_entry.get("kind") != new_entry.get("kind") {
                self.problems.push(format!("{key}.{name} changed its kind"));
            }
            for part in parts {
                if let Some(old_schema) = old_entry.get(*part) {
                    let path = format!("{key}.{name}.{part}");
                    match new_entry.get(*part) {
                        Some(new_schema) => self.grows(old_schema, new_schema, &path),
                        None => self.problems.push(format!("{path} was removed")),
                    }
                }
            }
        }
    }

    fn resolve(defs: &Map<String, Value>, schema: &Value) -> (Value, Option<String>) {
        let Some(reference) = schema.get("$ref").and_then(Value::as_str) else {
            return (schema.clone(), None);
        };
        let name = reference
            .strip_prefix("#/$defs/")
            .expect("local reference")
            .to_owned();
        let mut merged = defs.get(&name).cloned().unwrap_or(Value::Null);
        if let (Some(target), Some(siblings)) = (merged.as_object_mut(), schema.as_object()) {
            for (key, value) in siblings {
                match (key.as_str(), target.get_mut(key)) {
                    ("$ref", _) => {}
                    ("properties", Some(Value::Object(properties))) => {
                        for (field, field_schema) in value.as_object().into_iter().flatten() {
                            properties.insert(field.clone(), field_schema.clone());
                        }
                    }
                    ("required", Some(Value::Array(required))) => {
                        for field in value.as_array().into_iter().flatten() {
                            if !required.contains(field) {
                                required.push(field.clone());
                            }
                        }
                    }
                    _ => {
                        target.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (merged, Some(name))
    }

    fn literals(&self, defs: &Map<String, Value>, schema: &Value) -> Option<BTreeSet<String>> {
        let (schema, _) = Freeze::resolve(defs, schema);
        if let Some(values) = schema.get("enum").and_then(Value::as_array) {
            return Some(values.iter().map(Value::to_string).collect());
        }
        if let Some(value) = schema.get("const") {
            return Some([value.to_string()].into());
        }
        let branches = schema
            .get("oneOf")
            .or_else(|| schema.get("anyOf"))?
            .as_array()?;
        let mut all = BTreeSet::new();
        for branch in branches {
            all.extend(self.literals(defs, branch)?);
        }
        Some(all)
    }

    fn types(schema: &Value) -> Option<BTreeSet<String>> {
        match schema.get("type")? {
            Value::String(kind) => Some([kind.clone()].into()),
            Value::Array(kinds) => Some(kinds.iter().map(Value::to_string).collect()),
            _ => None,
        }
        .map(|kinds: BTreeSet<String>| kinds.into_iter().map(|k| k.replace('"', "")).collect())
    }

    fn grows(&mut self, old: &Value, new: &Value, path: &str) {
        let (old_resolved, old_name) = Freeze::resolve(self.old_defs, old);
        let (new_resolved, new_name) = Freeze::resolve(self.new_defs, new);
        if let (Some(old_name), Some(new_name)) = (&old_name, &new_name)
            && !self.seen.insert((old_name.clone(), new_name.clone()))
        {
            return;
        }
        let (old, new) = (&old_resolved, &new_resolved);
        if old.is_null() || old == &json!(true) {
            return;
        }
        if new.is_null() {
            self.problems
                .push(format!("{path}: its definition was removed"));
            return;
        }
        if let Some(old_values) = self.literals(self.old_defs, old) {
            match self.literals(self.new_defs, new) {
                Some(new_values) => {
                    for value in old_values.difference(&new_values) {
                        self.problems
                            .push(format!("{path}: the variant {value} was removed"));
                    }
                }
                None if new == &json!(true) => {}
                None => self.problems.push(format!(
                    "{path}: an enum of {old_values:?} is no longer a set of values"
                )),
            }
            return;
        }
        if let (Some(old_types), Some(new_types)) = (Freeze::types(old), Freeze::types(new)) {
            for kind in old_types.difference(&new_types) {
                self.problems
                    .push(format!("{path}: it no longer takes a {kind}"));
            }
        }
        for key in ["oneOf", "anyOf"] {
            if let Some(branches) = old.get(key).and_then(Value::as_array) {
                let empty = Vec::new();
                let new_branches = new
                    .get("oneOf")
                    .or_else(|| new.get("anyOf"))
                    .and_then(Value::as_array)
                    .unwrap_or(&empty);
                for (index, branch) in branches.iter().enumerate() {
                    let branch_path = format!("{path}.{key}[{index}]");
                    let closest = new_branches
                        .iter()
                        .chain(new_branches.is_empty().then_some(new))
                        .map(|candidate| self.attempt(branch, candidate, &branch_path))
                        .min_by_key(Vec::len);
                    match closest {
                        Some(problems) => self.problems.extend(problems),
                        None => self
                            .problems
                            .push(format!("{branch_path}: no variant takes it any more")),
                    }
                }
            }
        }
        if let Some(properties) = old.get("properties").and_then(Value::as_object) {
            let empty = Map::new();
            let new_properties = new
                .get("properties")
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            let required = |schema: &Value| -> BTreeSet<String> {
                schema
                    .get("required")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            };
            let (old_required, new_required) = (required(old), required(new));
            for field in new_required.difference(&old_required) {
                let field_path = format!("{path}.{field}");
                if properties.contains_key(field) {
                    self.problems
                        .push(format!("{field_path} was optional and is now required"));
                } else {
                    self.problems
                        .push(format!("{field_path} is new and required"));
                }
            }
            for (field, old_field) in properties {
                let field_path = format!("{path}.{field}");
                let Some(new_field) = new_properties.get(field) else {
                    self.problems.push(format!("{field_path} was removed"));
                    continue;
                };
                self.grows(old_field, new_field, &field_path);
            }
        }
        for key in ["items", "additionalProperties"] {
            if let (Some(old_inner), Some(new_inner)) = (old.get(key), new.get(key))
                && old_inner.is_object()
                && new_inner.is_object()
            {
                self.grows(old_inner, new_inner, &format!("{path}.{key}"));
            }
        }
    }

    fn attempt(&mut self, old: &Value, new: &Value, path: &str) -> Vec<String> {
        let (problems, seen) = (std::mem::take(&mut self.problems), self.seen.clone());
        self.grows(old, new, path);
        let found = std::mem::replace(&mut self.problems, problems);
        self.seen = seen;
        found
    }
}

pub(super) fn shrinkage(old: &Value, new: &Value) -> Vec<String> {
    let mut freeze = Freeze::new(old, new);
    if old["protocol"] != new["protocol"] {
        return vec!["the protocol generation changed".to_owned()];
    }
    freeze.table(old, new, "methods", &["params", "result"]);
    freeze.table(old, new, "topics", &["params", "snapshot", "event"]);
    freeze.table(old, new, "clientRequests", &["params", "result"]);
    for side in ["client", "server"] {
        freeze.grows(
            &old["frames"][side],
            &new["frames"][side],
            &format!("frames.{side}"),
        );
    }
    freeze.grows(&old["error"], &new["error"], "error");
    freeze.problems
}

#[test]
fn the_schema_only_grows_within_its_generation() {
    let problems = shrinkage(&baseline(), &current());
    assert!(
        problems.is_empty(),
        "the schema shrank from generation {PROTOCOL_GENERATION}; a breaking change bumps \
         PROTOCOL_GENERATION and adds gen{}-schema.json (D286):\n{}",
        PROTOCOL_GENERATION + 1,
        problems.join("\n")
    );
}

#[test]
fn every_baseline_matches_its_frozen_hash() {
    let manifest = std::fs::read_to_string(fixtures().join("baselines.txt")).unwrap();
    let recorded: Vec<(u32, String)> = manifest
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (generation, hash) = line.split_once(' ').expect("generation sha256");
            (generation.parse().expect("generation"), hash.to_owned())
        })
        .collect();
    let generations: Vec<u32> = recorded.iter().map(|(generation, _)| *generation).collect();
    assert_eq!(
        generations.last(),
        Some(&PROTOCOL_GENERATION),
        "baselines.txt ends at the current generation"
    );
    for (generation, hash) in &recorded {
        let name = format!("gen{generation}-schema.json");
        let bytes = std::fs::read(fixtures().join(&name))
            .unwrap_or_else(|e| panic!("{name} is listed in baselines.txt but missing: {e}"));
        assert_eq!(
            &hex::encode(Sha256::digest(&bytes)),
            hash,
            "{name} changed in place; a breaking change bumps PROTOCOL_GENERATION and adds \
             gen{}-schema.json (D286)",
            PROTOCOL_GENERATION + 1
        );
    }
}

#[test]
fn the_freeze_check_catches_each_kind_of_shrinking() {
    let old = baseline();
    let edit = |change: &dyn Fn(&mut Value)| {
        let mut new = old.clone();
        change(&mut new);
        shrinkage(&old, &new)
    };
    assert!(shrinkage(&old, &old).is_empty());
    let removed_method = edit(&|new| {
        new["methods"]
            .as_object_mut()
            .unwrap()
            .remove("sessions.send");
    });
    assert_eq!(removed_method, ["methods.sessions.send was removed"]);
    let removed_field = edit(&|new| {
        let defs = new["$defs"].as_object_mut().unwrap();
        defs["Hello"]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("client");
    });
    assert!(
        removed_field
            .iter()
            .any(|problem| problem.ends_with(".client was removed")),
        "{removed_field:?}"
    );
    let now_required = edit(&|new| {
        let defs = new["$defs"].as_object_mut().unwrap();
        let session = &mut defs["SessionSendParams"];
        let optional = session["properties"]
            .as_object()
            .unwrap()
            .keys()
            .find(|field| {
                !session["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(field))
            })
            .unwrap()
            .clone();
        session["required"]
            .as_array_mut()
            .unwrap()
            .push(json!(optional));
    });
    assert!(
        now_required
            .iter()
            .any(|problem| problem.ends_with("was optional and is now required")),
        "{now_required:?}"
    );
    let new_required = edit(&|new| {
        let defs = new["$defs"].as_object_mut().unwrap();
        let session = &mut defs["SessionSendParams"];
        session["properties"]
            .as_object_mut()
            .unwrap()
            .insert("priority".to_owned(), json!({ "type": "string" }));
        session["required"]
            .as_array_mut()
            .unwrap()
            .push(json!("priority"));
    });
    assert!(
        new_required
            .iter()
            .any(|problem| problem.ends_with(".priority is new and required")),
        "{new_required:?}"
    );
    let dropped_unknown = edit(&|new| {
        let defs = new["$defs"].as_object_mut().unwrap();
        let branches = defs["ByeReason"]["oneOf"].as_array_mut().unwrap();
        let values = branches[0]["enum"].as_array_mut().unwrap();
        values.retain(|value| value != "unknown");
    });
    assert!(
        dropped_unknown
            .iter()
            .any(|problem| problem.contains("the variant \"unknown\" was removed")),
        "{dropped_unknown:?}"
    );
}

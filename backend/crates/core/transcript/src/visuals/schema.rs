use std::sync::LazyLock;

use schemars::generate::SchemaSettings;
use serde_json::{Map, Value};

use super::{VisualError, limit_name};
use minicode_protocol::visuals::VisualSpec;

pub static SPEC_SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    let generator = SchemaSettings::draft2020_12().into_generator();
    Value::from(generator.into_root_schema_for::<VisualSpec>())
});

const RESERVED_ENUM_VALUE: &str = "unknown";

pub fn definition<'a>(name: &str) -> Option<&'a Value> {
    SPEC_SCHEMA.get("$defs").and_then(|defs| defs.get(name))
}

pub fn resolve(schema: &Value) -> &Value {
    let mut at = schema;
    while let Some(target) = at.get("$ref").and_then(Value::as_str) {
        let found = target
            .strip_prefix("#/$defs/")
            .and_then(definition)
            .or_else(|| (target == "#").then_some(&*SPEC_SCHEMA));
        match found {
            Some(found) if at.get("properties").is_none() => at = found,
            _ => break,
        }
    }
    at
}

pub struct ObjectShape<'a> {
    pub properties: Vec<(&'a str, &'a Value)>,
    pub required: Vec<&'a str>,
    pub open: bool,
}

pub fn object_shape(schema: &Value) -> ObjectShape<'_> {
    let mut shape = ObjectShape {
        properties: Vec::new(),
        required: Vec::new(),
        open: false,
    };
    collect_shape(schema, &mut shape);
    shape
}

fn collect_shape<'a>(schema: &'a Value, shape: &mut ObjectShape<'a>) {
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        for (name, property) in properties {
            if !shape.properties.iter().any(|(known, _)| known == name) {
                shape.properties.push((name.as_str(), property));
            }
        }
    }
    for name in schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !shape.required.contains(&name) {
            shape.required.push(name);
        }
    }
    if schema.get("additionalProperties") == Some(&Value::Bool(true)) {
        shape.open = true;
    }
    if let Some(target) = schema
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|target| target.strip_prefix("#/$defs/"))
        .and_then(definition)
    {
        collect_shape(target, shape);
    }
}

pub fn branches(schema: &Value) -> Option<&Vec<Value>> {
    schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array)
}

fn discriminator(branches: &[Value]) -> Option<&str> {
    branches.iter().find_map(|branch| {
        branch
            .get("properties")
            .and_then(Value::as_object)?
            .iter()
            .find(|(_, property)| property.get("const").is_some())
            .map(|(name, _)| name.as_str())
    })
}

pub fn tag_of<'a>(branch: &'a Value, key: &str) -> Option<&'a str> {
    branch
        .get("properties")
        .and_then(|properties| properties.get(key))
        .and_then(|property| property.get("const"))
        .and_then(Value::as_str)
        .filter(|tag| *tag != RESERVED_ENUM_VALUE)
}

pub fn enum_values(schema: &Value) -> Option<Vec<&str>> {
    let schema = resolve(schema);
    let direct = schema.get("enum").and_then(Value::as_array);
    let mut values: Vec<&str> = Vec::new();
    if let Some(direct) = direct {
        values.extend(direct.iter().filter_map(Value::as_str));
    } else if let Some(const_value) = schema.get("const").and_then(Value::as_str) {
        values.push(const_value);
    } else {
        let branches = branches(schema)?;
        for branch in branches {
            if let Some(found) = branch.get("enum").and_then(Value::as_array) {
                values.extend(found.iter().filter_map(Value::as_str));
            } else {
                values.push(branch.get("const").and_then(Value::as_str)?);
            }
        }
    }
    values.retain(|value| *value != RESERVED_ENUM_VALUE);
    Some(values)
}

pub fn walk(schema: &Value, value: &Value, path: &str) -> Result<(), VisualError> {
    if schema == &Value::Bool(true) {
        return Ok(());
    }
    let schema = resolve(schema);
    if let Some(allowed) = enum_values(schema) {
        let Some(text) = value.as_str() else {
            return Err(VisualError::invalid(
                path,
                format!("expected one of {}", allowed.join(", ")),
            ));
        };
        if !allowed.contains(&text) {
            return Err(VisualError::invalid(
                path,
                format!("unknown value \"{text}\"; one of {}", allowed.join(", ")),
            ));
        }
        return Ok(());
    }
    if let Some(branches) = branches(schema) {
        return walk_branches(branches, value, path);
    }
    check_type(schema, value, path)?;
    match value {
        Value::String(text) => check_length(schema, text.chars().count(), path, "chars"),
        Value::Number(number) => check_range(schema, number.as_f64().unwrap_or(0.0), path),
        Value::Array(items) => {
            check_length(schema, items.len(), path, "items")?;
            if let Some(item) = schema.get("items") {
                for (index, element) in items.iter().enumerate() {
                    walk(item, element, &format!("{path}[{index}]"))?;
                }
            }
            Ok(())
        }
        Value::Object(fields) => walk_object(schema, fields, path),
        Value::Bool(_) | Value::Null => Ok(()),
    }
}

fn walk_branches(branches: &[Value], value: &Value, path: &str) -> Result<(), VisualError> {
    if value.is_null() && branches.iter().any(is_null_type) {
        return Ok(());
    }
    if let Some(key) = discriminator(branches) {
        let kinds: Vec<&str> = branches.iter().filter_map(|b| tag_of(b, key)).collect();
        let tag_path = join(path, key);
        let Some(object) = value.as_object() else {
            return Err(VisualError::invalid(path, "expected an object"));
        };
        let Some(tag) = object.get(key) else {
            return Err(VisualError::invalid(
                &tag_path,
                format!("missing; one of {}", kinds.join(", ")),
            ));
        };
        let Some(branch) = branches
            .iter()
            .find(|branch| tag.as_str().is_some() && tag_of(branch, key) == tag.as_str())
        else {
            let instead = if key == "kind" {
                "; tables and lists go in the reply as Markdown, and minicode-cli help visuals \
                 lists what exists"
            } else {
                ""
            };
            return Err(VisualError::invalid(
                &tag_path,
                format!("unknown {key} {tag}; one of {}{instead}", kinds.join(", ")),
            ));
        };
        return walk_object(branch, object, path);
    }
    let candidates: Vec<&Value> = branches.iter().filter(|b| !is_null_type(b)).collect();
    if let [only] = candidates.as_slice() {
        return walk(only, value, path);
    }
    let mut first_error = None;
    for candidate in &candidates {
        match walk(candidate, value, path) {
            Ok(()) => return Ok(()),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    let names: Vec<String> = candidates.iter().map(|c| type_name(c)).collect();
    Err(first_error
        .filter(|_| candidates.len() == 1)
        .unwrap_or_else(|| VisualError::invalid(path, format!("expected {}", names.join(" or ")))))
}

fn walk_object(schema: &Value, fields: &Map<String, Value>, path: &str) -> Result<(), VisualError> {
    let shape = object_shape(schema);
    for name in &shape.required {
        if !fields.contains_key(*name) {
            return Err(VisualError::invalid(&join(path, name), "missing"));
        }
    }
    for (name, value) in fields {
        match shape.properties.iter().find(|(known, _)| known == name) {
            Some((_, property)) => walk(property, value, &join(path, name))?,
            None if shape.open => {}
            None => {
                let known: Vec<&str> = shape.properties.iter().map(|(known, _)| *known).collect();
                return Err(VisualError::invalid(
                    &join(path, name),
                    format!("unknown field; fields here: {}", known.join(", ")),
                ));
            }
        }
    }
    Ok(())
}

fn is_null_type(schema: &Value) -> bool {
    schema.get("type").and_then(Value::as_str) == Some("null")
}

fn types(schema: &Value) -> Vec<&str> {
    match schema.get("type") {
        Some(Value::String(one)) => vec![one.as_str()],
        Some(Value::Array(many)) => many.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

pub fn type_name(schema: &Value) -> String {
    let schema = resolve(schema);
    if let Some(values) = enum_values(schema) {
        return values.join("|");
    }
    let named: Vec<&str> = types(schema).into_iter().filter(|t| *t != "null").collect();
    match named.as_slice() {
        ["array"] => format!(
            "list of {}",
            schema
                .get("items")
                .map_or_else(|| "values".to_owned(), type_name)
        ),
        ["string"] => "text".to_owned(),
        [] => match schema.get("$ref").and_then(Value::as_str) {
            Some(target) => target.trim_start_matches("#/$defs/").to_owned(),
            None => match branches(schema) {
                Some(branches) => branches
                    .iter()
                    .filter(|b| !is_null_type(b))
                    .map(type_name)
                    .collect::<Vec<_>>()
                    .join(" or "),
                None => "any".to_owned(),
            },
        },
        named => named.join(" or "),
    }
}

fn check_type(schema: &Value, value: &Value, path: &str) -> Result<(), VisualError> {
    let allowed = types(schema);
    if allowed.is_empty() {
        return Ok(());
    }
    let fits = allowed.iter().any(|kind| match *kind {
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.as_u64().is_some() || value.as_i64().is_some(),
        "boolean" => value.is_boolean(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "null" => value.is_null(),
        _ => false,
    });
    if fits {
        return Ok(());
    }
    Err(VisualError::invalid(
        path,
        format!("expected {}", type_name(schema)),
    ))
}

fn check_length(schema: &Value, actual: usize, path: &str, unit: &str) -> Result<(), VisualError> {
    let (min_key, max_key) = match unit {
        "chars" => ("minLength", "maxLength"),
        _ => ("minItems", "maxItems"),
    };
    let bound = |key: &str| schema.get(key).and_then(Value::as_u64);
    if let Some(min) = bound(min_key)
        && (actual as u64) < min
    {
        let what = if unit == "chars" {
            if min == 1 {
                "must not be empty".to_owned()
            } else {
                format!("needs at least {min} characters")
            }
        } else {
            format!(
                "needs at least {min} {}, has {actual}",
                if min == 1 { "item" } else { "items" }
            )
        };
        return Err(VisualError::invalid(path, what));
    }
    if let Some(max) = bound(max_key)
        && (actual as u64) > max
    {
        return Err(VisualError::limit(
            path,
            &limit_name(path, unit),
            max,
            actual as u64,
        ));
    }
    Ok(())
}

fn check_range(schema: &Value, actual: f64, path: &str) -> Result<(), VisualError> {
    if let Some(min) = schema.get("minimum").and_then(Value::as_f64)
        && actual < min
    {
        return Err(VisualError::invalid(
            path,
            format!("must be at least {min}, is {actual}"),
        ));
    }
    if let Some(max) = schema.get("maximum").and_then(Value::as_f64)
        && actual > max
    {
        return Err(VisualError::invalid(
            path,
            format!("must be at most {max}, is {actual}"),
        ));
    }
    Ok(())
}

pub fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

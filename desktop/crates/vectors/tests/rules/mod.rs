use serde_json::{Number, Value};

pub mod account_store;
pub mod accounts;
pub mod automations;
pub mod background;
pub mod diff;
pub mod files;
pub mod git;
pub mod labels;
pub mod machines;
pub mod mcp;
pub mod models;
pub mod prefs;
pub mod reminders;
pub mod session_search;
pub mod skill_document;
pub mod skills;
pub mod workspace;

fn integral(value: Value) -> Value {
    match value {
        Value::Number(number) => match number.as_f64() {
            Some(float) if float.fract() == 0.0 && float.abs() < 9.0e15 && number.is_f64() => {
                Value::Number(Number::from(float as i64))
            }
            _ => Value::Number(number),
        },
        Value::Array(items) => Value::Array(items.into_iter().map(integral).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| (key, integral(value)))
                .collect(),
        ),
        other => other,
    }
}

pub fn numeric_cases(
    cases: &Value,
    run: impl Fn(&Value) -> Result<Value, String>,
) -> Result<(), String> {
    super::typed_cases(
        cases,
        |output| Ok(integral(output.clone())),
        |input| run(input).map(integral),
    )
}

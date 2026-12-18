use minicode_app_client::rules::machines::{
    HISTORY_PAGE, MACHINE_HISTORY, MACHINE_ICONS, MachineEvent, MachineIdentityChange, MachineVia,
    adopt_device_identity, default_device_icon, default_machine_icon, device_name_problem,
    edit_device_identity, is_machine_icon, machine_event_title, machine_identity_params,
    machine_name_problem, same_connection, with_machine_event,
};
use minicode_protocol::auth::{DeviceIdentity, DeviceKind};
use serde_json::{Value, json};

use super::super::typed;
use super::accounts::to_json;
use super::numeric_cases as pure_cases;

pub fn history(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(event) = input.get("title") {
            let event: MachineEvent = typed(event, "machine event")?;
            return Ok(json!(machine_event_title(&event, "Studio", "this iPhone")));
        }
        let history: Vec<MachineEvent> = typed(&input["history"], "machine history")?;
        let event: MachineEvent = typed(&input["event"], "machine event")?;
        Ok(json!({
            "history": to_json(&with_machine_event(&history, event))?,
            "limit": MACHINE_HISTORY,
            "page": HISTORY_PAGE,
        }))
    })
}

pub fn identity(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(name) = input["name"].as_str() {
            return Ok(
                json!({ "machine": machine_name_problem(name), "device": device_name_problem(name) }),
            );
        }
        if let Some(change) = input.get("change") {
            let change: MachineIdentityChange = typed(change, "identity change")?;
            return to_json(&machine_identity_params(&change));
        }
        let current: DeviceIdentity = typed(&input["current"], "device identity")?;
        if let Some(edit) = input.get("edit") {
            let change: MachineIdentityChange = typed(edit, "identity change")?;
            let now = input["now"].as_i64().ok_or("input.now")?;
            return Ok(match edit_device_identity(&current, &change, now) {
                Ok(identity) => json!({ "ok": to_json(&identity)? }),
                Err(error) => json!({ "error": error }),
            });
        }
        let remote: DeviceIdentity = typed(&input["adopt"], "device identity")?;
        to_json(&adopt_device_identity(&current, &remote))
    })
}

pub fn icons(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if input.get("list").is_some() {
            return Ok(json!(MACHINE_ICONS));
        }
        if let Some(via) = input.get("via") {
            let via: MachineVia = typed(via, "machine via")?;
            return Ok(json!(default_machine_icon(via)));
        }
        if let Some(kind) = input.get("kind") {
            let kind: DeviceKind = typed(kind, "device kind")?;
            return Ok(json!(default_device_icon(kind)));
        }
        Ok(json!(is_machine_icon(input["icon"].as_str())))
    })
}

#[derive(PartialEq)]
enum Part<'a> {
    Shared(usize),
    Plain(&'a Value),
}

pub fn same(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let pool = input["pool"].as_array().ok_or("input.pool")?;
        let parts = |name: &str| -> Result<Vec<Part<'_>>, String> {
            let indexes: Vec<usize> = typed(&input[name], "pool indexes")?;
            Ok(indexes
                .into_iter()
                .map(|index| match &pool[index] {
                    Value::Object(_) | Value::Array(_) => Part::Shared(index),
                    plain => Part::Plain(plain),
                })
                .collect())
        };
        Ok(json!(same_connection(&parts("a")?, &parts("b")?)))
    })
}

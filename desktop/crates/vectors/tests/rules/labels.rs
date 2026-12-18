use minicode_app_client::rules::backend_labels::{
    MachineRelease, build_label, command_label, device_build_label, device_kind_label,
    device_update_note, running_items, system_label,
};
use minicode_app_client::rules::pairing_link::parse_pairing_link;
use minicode_minibot_logic::rules::machine_glyphs::{
    MACHINE_ICON_GLYPHS, device_glyph, machine_glyph, machine_icon_id,
};
use minicode_protocol::auth::{DeviceKind, DeviceView};
use minicode_protocol::backend::{BackendDescription, RunningWork};
use serde_json::{Map, Value, json};

use super::super::{optional_typed, pure_cases, typed};

fn device(fields: &Value) -> Result<DeviceView, String> {
    let mut wire = json!({
        "deviceId": "d", "name": "Device", "kind": "desktop", "app": "minicode",
        "createdAt": 0, "lastSeenAt": 0
    });
    for (key, value) in fields.as_object().ok_or("input.device is not an object")? {
        wire[key] = value.clone();
    }
    typed(&wire, "device")
}

fn description(fields: &Value) -> Result<BackendDescription, String> {
    let mut wire = json!({
        "environmentId": "e", "bootId": "b", "build": "dev", "namespace": "dev",
        "capabilities": [], "homeDir": "/synthetic", "defaultCwd": "/synthetic",
        "hostName": "studio"
    });
    for (key, value) in fields.as_object().ok_or("input.system is not an object")? {
        wire[key] = value.clone();
    }
    typed(&wire, "description")
}

pub fn backend(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(build) = input.get("build") {
            let release: Option<MachineRelease> = optional_typed(&build["release"], "release")?;
            return Ok(json!(build_label(
                release.as_ref(),
                build["build"].as_str()
            )));
        }
        if let Some(fields) = input.get("device") {
            let device = device(fields)?;
            return Ok(json!({
                "build": device_build_label(&device),
                "note": device_update_note(&device),
            }));
        }
        if let Some(fields) = input.get("system") {
            return Ok(json!(system_label(&description(fields)?)));
        }
        if let Some(running) = input.get("running") {
            let running: RunningWork = typed(running, "running work")?;
            return Ok(json!(running_items(&running)));
        }
        if let Some(kind) = input.get("kind") {
            let kind: DeviceKind = typed(kind, "device kind")?;
            return Ok(json!(device_kind_label(kind)));
        }
        let method = input["method"].as_str().ok_or("input has no case kind")?;
        Ok(json!(command_label(method)))
    })
}

pub fn glyphs(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if input.get("table").is_some() {
            return Ok(Value::Object(
                MACHINE_ICON_GLYPHS
                    .iter()
                    .map(|(id, glyph, label)| {
                        ((*id).to_owned(), json!({ "glyph": glyph, "label": label }))
                    })
                    .collect::<Map<_, _>>(),
            ));
        }
        let icon = input["icon"].as_str();
        if let Some(kind) = input.get("kind") {
            let kind: DeviceKind = typed(kind, "device kind")?;
            return Ok(json!(device_glyph(kind, icon)));
        }
        Ok(json!({ "id": machine_icon_id(icon), "glyph": machine_glyph(icon) }))
    })
}

pub fn pairing_link(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let link = input["link"].as_str().ok_or("input.link is not text")?;
        Ok(match parse_pairing_link(link) {
            Ok(parsed) => json!({ "ok": parsed }),
            Err(error) => json!({ "error": error }),
        })
    })
}

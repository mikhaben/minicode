use minicode_app_client::rules::appearance_prefs::{
    js_value_number, normalize_chat_background_opacity, normalize_project_rail_width,
    normalize_sidebar_blur, normalize_sidebar_opacity, parse_changes_view,
    parse_chat_background_path, parse_chat_background_scope, parse_flag,
    parse_new_thread_background_effect, parse_transcript_layout, stored_flag, stored_number,
};
use minicode_app_client::rules::settings::{
    AnySettingChange, MachineSettings, app_settings, auto_archive_choices, auto_archive_label,
    default_backend_settings,
};
use minicode_app_client::rules::ui_scale::{
    normalize_ui_scale, stored_ui_scale, ui_scale_percents, zoom_in_ui_scale, zoom_out_ui_scale,
};
use minicode_protocol::settings::{SettingChange, SettingsState};
use serde_json::{Map, Value, json};

use super::super::{text_field, typed};
use super::accounts::to_json;
use super::numeric_cases;

pub fn appearance(cases: &Value) -> Result<(), String> {
    numeric_cases(cases, |input| {
        if let Some(name) = input["normalize"].as_str() {
            let value = input["value"].as_f64();
            return Ok(json!(match name {
                "sidebarOpacity" => normalize_sidebar_opacity(value),
                "sidebarBlur" => normalize_sidebar_blur(value),
                "projectRailWidth" => normalize_project_rail_width(value),
                "chatBackgroundOpacity" => normalize_chat_background_opacity(value),
                other => return Err(format!("unknown normalizer {other}")),
            }));
        }
        if let Some(raw) = input.get("stored") {
            let raw = raw.as_str();
            return Ok(json!({
                "number": stored_number(raw),
                "flag": stored_flag(raw),
                "flagOrTrue": parse_flag(raw, true),
            }));
        }
        if let Some(name) = input["parse"].as_str() {
            let raw = input["raw"].as_str();
            return match name {
                "transcriptLayout" => to_json(&parse_transcript_layout(raw)),
                "changesView" => to_json(&parse_changes_view(raw)),
                "chatBackgroundScope" => to_json(&parse_chat_background_scope(raw)),
                "newThreadBackgroundEffect" => to_json(&parse_new_thread_background_effect(raw)),
                other => Err(format!("unknown parser {other}")),
            };
        }
        Ok(json!(parse_chat_background_path(input["path"].as_str())))
    })
}

pub fn ui_scale(cases: &Value) -> Result<(), String> {
    numeric_cases(cases, |input| {
        if input.get("percents").is_some() {
            return Ok(json!(ui_scale_percents()));
        }
        if let Some(value) = input.get("normalize") {
            return Ok(json!(normalize_ui_scale(js_value_number(Some(value)))));
        }
        if let Some(raw) = input.get("stored") {
            return Ok(json!(stored_ui_scale(raw.as_str())));
        }
        let zoom = &input["zoom"];
        let current = zoom["current"].as_f64().ok_or("input.zoom.current")?;
        Ok(json!(if zoom["direction"].as_i64() == Some(1) {
            zoom_in_ui_scale(current)
        } else {
            zoom_out_ui_scale(current)
        }))
    })
}

fn read_keys(values: &Value, keys: &Value) -> Result<Value, String> {
    let mut read = Map::new();
    for key in keys.as_array().ok_or("input.read")? {
        let key = key.as_str().ok_or("input.read key")?;
        read.insert(key.to_owned(), values[key].clone());
    }
    Ok(Value::Object(read))
}

pub fn merge(cases: &Value) -> Result<(), String> {
    numeric_cases(cases, |input| {
        if input.get("defaults").is_some() {
            return to_json(&default_backend_settings());
        }
        if let Some(archive) = input.get("archive") {
            let days = archive
                .as_u64()
                .map(|days| u32::try_from(days).map_err(|error| error.to_string()))
                .transpose()?;
            let label = (archive.as_str() != Some("unset")).then(|| auto_archive_label(days));
            return Ok(json!({ "label": label, "choices": auto_archive_choices(days) }));
        }
        if let Some(value) = input.get("app") {
            return to_json(&app_settings(value));
        }
        let mut machine = MachineSettings::default();
        let mut reads = Vec::new();
        for step in input["steps"].as_array().ok_or("input.steps")? {
            if let Some(snapshot) = step.get("snapshot") {
                let snapshot: SettingsState = typed(snapshot, "settings state")?;
                machine.snapshot(&snapshot);
            } else if let Some(change) = step.get("accept") {
                let change: SettingChange = typed(change, "setting change")?;
                let revision = step["revision"].as_u64().ok_or("step.revision")?;
                machine.accept(change, revision);
            } else {
                let change: AnySettingChange = typed(&step["edit"], "setting edit")?;
                machine.edit(change);
            }
            reads.push(read_keys(&to_json(&machine.values())?, &input["read"])?);
        }
        let _ = text_field(input, "name")?;
        Ok(Value::Array(reads))
    })
}

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::Edge;
use super::{CardLayout, CardTrigger, Ring, Scope, Settings, clamp_size, clamp_threshold};
use crate::readings::RingKey;

pub const FILE: &str = "settings.json";

pub fn path(data_root: &Path) -> PathBuf {
    data_root.join(FILE)
}

fn field<T: serde::de::DeserializeOwned>(object: &Map<String, Value>, key: &str) -> Option<T> {
    object
        .get(key)
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
}

fn finite(object: &Map<String, Value>, key: &str) -> Option<f64> {
    field::<f64>(object, key).filter(|value| value.is_finite())
}

fn rings(object: &Map<String, Value>) -> BTreeMap<String, Ring> {
    let Some(Value::Object(rings)) = object.get("rings") else {
        return BTreeMap::new();
    };
    rings
        .iter()
        .filter(|(key, _)| key.parse::<RingKey>().is_ok())
        .filter_map(|(key, value)| {
            let ring = value.as_object()?;
            let visible = ring.get("visible").and_then(Value::as_bool).unwrap_or(true);
            let scope = ring
                .get("scope")
                .and_then(Value::as_str)
                .and_then(Scope::parse)
                .unwrap_or(Scope::Primary);
            Some((key.clone(), Ring { visible, scope }))
        })
        .collect()
}

pub fn parse(text: &str) -> Settings {
    let defaults = Settings::default();
    let Ok(Value::Object(object)) = serde_json::from_str::<Value>(text) else {
        return defaults;
    };
    Settings {
        layout: field::<CardLayout>(&object, "layout").unwrap_or(defaults.layout),
        warning_at: finite(&object, "warningAt").map_or(defaults.warning_at, clamp_threshold),
        critical_at: finite(&object, "criticalAt").map_or(defaults.critical_at, clamp_threshold),
        card_trigger: field::<CardTrigger>(&object, "cardTrigger").unwrap_or(defaults.card_trigger),
        show_limit_resets: field(&object, "showLimitResets").unwrap_or(defaults.show_limit_resets),
        hide_inactive: field(&object, "hideInactive").unwrap_or(defaults.hide_inactive),
        size: finite(&object, "size").map_or(defaults.size, clamp_size),
        show_in_full_screen: field(&object, "showInFullScreen")
            .unwrap_or(defaults.show_in_full_screen),
        side: field::<Edge>(&object, "side").unwrap_or(defaults.side),
        display: field::<String>(&object, "display")
            .filter(|display| !display.is_empty())
            .map(|display| display.to_ascii_uppercase()),
        order: field::<Vec<String>>(&object, "order")
            .unwrap_or_default()
            .iter()
            .filter_map(|key| key.parse().ok())
            .collect(),
        rings: rings(&object),
    }
}

pub fn render(settings: &Settings) -> String {
    let rings: Map<String, Value> = settings
        .rings
        .iter()
        .map(|(key, ring)| {
            (
                key.clone(),
                json!({ "visible": ring.visible, "scope": ring.scope.raw() }),
            )
        })
        .collect();
    let value = json!({
        "layout": settings.layout,
        "warningAt": settings.warning_at,
        "criticalAt": settings.critical_at,
        "cardTrigger": settings.card_trigger,
        "showLimitResets": settings.show_limit_resets,
        "hideInactive": settings.hide_inactive,
        "size": settings.size,
        "showInFullScreen": settings.show_in_full_screen,
        "side": settings.side,
        "display": settings.display,
        "order": settings.order.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "rings": rings,
    });
    serde_json::to_string_pretty(&value).unwrap_or_default()
}

pub fn load(path: &Path) -> Settings {
    std::fs::read_to_string(path).map_or_else(|_| Settings::default(), |text| parse(&text))
}

pub fn save(path: &Path, settings: &Settings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let staged = path.with_extension("json.tmp");
    std::fs::write(&staged, render(settings))?;
    std::fs::rename(&staged, path)
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;

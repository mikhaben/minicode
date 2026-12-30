use std::collections::BTreeMap;

use minicode_protocol::plugins::{
    PluginAction, PluginIcon, PluginSettingControl, PluginSlot, PluginsListResult,
};
use minicode_protocol::settings::Settings;
use serde_json::{Value, json};

const CLOSED: [(&str, &str); 11] = [
    (
        "DeviceActionKind",
        "only clients send it; a simulator action the daemon doesn't know must fail to decode",
    ),
    (
        "Namespace",
        "a daemon is prod or dev; another namespace is another product",
    ),
    (
        "PreviewLineKind",
        "a diff line is added, deleted or context",
    ),
    (
        "SettingKey",
        "only clients send it; a name the daemon doesn't know must fail to decode",
    ),
    (
        "SettingChange",
        "only clients send it; a setting the daemon doesn't know must fail to decode",
    ),
    (
        "SettingsSetParams",
        "only clients send it; a setting the daemon doesn't know must fail to decode",
    ),
    (
        "SessionView",
        "only clients send it; a view the daemon doesn't know must fail to decode",
    ),
    (
        "SessionNoteAction",
        "only clients send it and an unknown response must fail before closing a sticky note",
    ),
    (
        "WorktreeRemovalReview",
        "only clients send it; an unknown confirmation must fail to decode before deletion",
    ),
    (
        "ClientFrame",
        "a new frame is a new generation, which a hello refuses first",
    ),
    (
        "ServerFrame",
        "a new frame is a new generation, which a hello refuses first",
    ),
];

fn literals(schema: &Value) -> Option<Vec<String>> {
    if let Some(values) = schema.get("enum").and_then(Value::as_array) {
        return values
            .iter()
            .map(|value| value.as_str().map(str::to_owned))
            .collect();
    }
    if let Some(value) = schema.get("const") {
        return value.as_str().map(|value| vec![value.to_owned()]);
    }
    let branches = schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))?
        .as_array()?;
    let mut values = Vec::new();
    for branch in branches {
        values.extend(literals(branch)?);
    }
    Some(values)
}

fn tags(schema: &Value) -> Option<Vec<String>> {
    let branches = schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))?
        .as_array()?;
    let mut tag: Option<&str> = None;
    let mut values = Vec::new();
    for branch in branches {
        let (name, value) = branch
            .get("properties")?
            .as_object()?
            .iter()
            .find_map(|(name, property)| Some((name.as_str(), property.get("const")?.as_str()?)))?;
        if tag.is_some_and(|tag| tag != name) {
            return None;
        }
        tag = Some(name);
        values.push(value.to_owned());
    }
    Some(values)
}

fn enums(document: &Value) -> BTreeMap<String, Vec<String>> {
    document["$defs"]
        .as_object()
        .unwrap()
        .iter()
        .filter_map(|(name, schema)| {
            Some((name.clone(), literals(schema).or_else(|| tags(schema))?))
        })
        .collect()
}

#[test]
fn every_enum_that_can_grow_has_an_unknown_value() {
    let enums = enums(&minicode_host::api_document());
    for known in [
        "ByeReason",
        "ErrorCode",
        "ClientKind",
        "SessionSync",
        "UsageSource",
    ] {
        assert!(
            enums
                .get(known)
                .is_some_and(|values| values.contains(&"unknown".to_owned())),
            "the walk missed {known}, so it would miss a new enum too: {:?}",
            enums.keys().collect::<Vec<_>>()
        );
    }
    for (closed, _why) in CLOSED {
        assert!(
            enums.contains_key(closed),
            "{closed} is listed closed but the schema has no such enum"
        );
    }
    let missing: Vec<&String> = enums
        .iter()
        .filter(|(name, values)| {
            !CLOSED.iter().any(|(closed, _)| closed == name)
                && !values.contains(&"unknown".to_owned())
        })
        .map(|(name, _)| name)
        .collect();
    assert!(
        missing.is_empty(),
        "these enums can grow but have no `unknown` value; add `#[serde(other)] Unknown`, or list \
         one in CLOSED with why it never grows: {missing:?}"
    );
}

#[test]
fn a_newer_daemons_plugin_names_never_fail_the_list_or_the_settings() {
    let list: PluginsListResult = serde_json::from_value(json!({
        "folder": "/plugins", "truncated": false,
        "plugins": [{
            "id": "future", "badges": [], "digest": "ab".repeat(32), "enabled": true,
            "changed": false,
            "commands": [{ "id": "a", "title": "A", "icon": "rocket",
                "action": { "kind": "panel.show", "panel": "p" } }],
            "placements": [{ "slot": "command.palette", "commandId": "a" }],
            "settings": [{ "id": "n", "label": "N",
                "control": { "kind": "number", "min": 0, "default": 1, "value": 2 } }]
        }]
    }))
    .unwrap();
    let plugin = &list.plugins[0];
    assert_eq!(plugin.commands[0].icon, PluginIcon::Unknown);
    assert_eq!(plugin.commands[0].action, PluginAction::Unknown);
    assert_eq!(plugin.placements[0].slot, PluginSlot::Unknown);
    assert_eq!(plugin.settings[0].control, PluginSettingControl::Unknown);
    let stored = json!({ "future": { "n": 2, "range": { "from": 1 }, "on": true, "t": "x" } });
    let settings: Settings = serde_json::from_value(json!({ "plugins.settings": stored })).unwrap();
    assert_eq!(
        serde_json::to_value(&settings.plugins_settings).unwrap(),
        stored
    );
}

#[test]
fn a_list_from_a_daemon_without_contributions_still_decodes() {
    let list: PluginsListResult = serde_json::from_value(json!({
        "folder": "/plugins", "truncated": false,
        "plugins": [{ "id": "old", "badges": [], "digest": "", "enabled": false,
            "changed": false }]
    }))
    .unwrap();
    assert!(list.plugins[0].commands.is_empty() && list.plugins[0].settings.is_empty());
}

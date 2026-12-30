use std::collections::BTreeMap;

use minicode_protocol::plugins::{EnabledPlugin, PluginInfo, PluginRunError, PluginSettings};

use crate::discovery::Found;
use crate::settings::with_stored;

pub(crate) fn info(
    found: Found,
    enabled: &[EnabledPlugin],
    stored: &PluginSettings,
    errors: &BTreeMap<String, PluginRunError>,
) -> PluginInfo {
    match found.manifest {
        Ok(manifest) => {
            let listed = enabled.iter().find(|entry| entry.id == manifest.id);
            let on = listed.is_some_and(|entry| entry.digest == found.digest);
            PluginInfo {
                last_error: errors
                    .get(&manifest.id)
                    .filter(|error| {
                        on && manifest
                            .badges
                            .iter()
                            .any(|badge| badge.key == error.badge_key)
                    })
                    .cloned(),
                settings: with_stored(manifest.settings, stored.get(&manifest.id)),
                id: manifest.id,
                name: Some(manifest.name),
                version: Some(manifest.version),
                description: manifest.description,
                badges: manifest.badges,
                commands: manifest.commands,
                placements: manifest.placements,
                digest: found.digest,
                enabled: on,
                changed: listed.is_some() && !on,
                problem: None,
            }
        }
        Err(problem) => PluginInfo {
            id: found.folder_name,
            name: None,
            version: None,
            description: None,
            badges: Vec::new(),
            commands: Vec::new(),
            placements: Vec::new(),
            settings: Vec::new(),
            digest: String::new(),
            enabled: false,
            changed: false,
            problem: Some(problem),
            last_error: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use minicode_protocol::plugins::PluginSettingValue;
    use serde_json::{Value, json};

    use super::*;
    use crate::discovery::{Found, scan};

    fn write_manifest(root: &std::path::Path, folder: &str, value: &Value) {
        let dir = root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("minicode-plugin.json"), value.to_string()).unwrap();
    }

    fn manifest(id: &str, name: &str, command: &[&str]) -> Value {
        json!({
            "schemaVersion": 1,
            "id": id,
            "name": name,
            "version": "1.0.0",
            "badges": [{ "key": "changes", "command": command }],
        })
    }

    fn found_by_id(root: &std::path::Path, id: &str) -> Found {
        scan(root)
            .unwrap()
            .found
            .into_iter()
            .find(|found| found.folder_name == id)
            .unwrap()
    }

    fn values(plugin: &PluginInfo) -> Value {
        serde_json::to_value(&plugin.settings)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|setting| {
                let id = setting["id"].as_str().unwrap().to_owned();
                (id, setting["control"]["value"].clone())
            })
            .collect::<serde_json::Map<_, _>>()
            .into()
    }

    #[test]
    fn an_invalid_manifest_is_listed_with_its_problem_and_is_not_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let mut unknown = manifest("unknown-field", "U", &["./a.sh"]);
        unknown["homepage"] = json!("https://example.invalid");
        let five: Vec<Value> = (0..5)
            .map(|n| json!({ "key": format!("k{n}"), "command": ["./a.sh"] }))
            .collect();
        let mut many = manifest("five-badges", "F", &["./a.sh"]);
        many["badges"] = json!(five);
        let cases = [
            ("unknown-field", unknown, "homepage"),
            ("differs", manifest("other", "D", &["./a.sh"]), "id"),
            ("five-badges", many, "badges"),
            (
                "empty-command",
                manifest("empty-command", "E", &[]),
                "badges[0].command",
            ),
        ];
        for (folder, value, _) in &cases {
            write_manifest(dir.path(), folder, value);
        }
        let enabled = [EnabledPlugin {
            id: "differs".to_owned(),
            digest: "0".repeat(64),
        }];
        let stored = PluginSettings::default();
        let errors = BTreeMap::new();
        for (folder, _, field) in &cases {
            let plugin = info(found_by_id(dir.path(), folder), &enabled, &stored, &errors);
            let problem = plugin.problem.clone().unwrap_or_default();
            assert!(problem.contains(field), "{folder}: {field} in {problem:?}");
            assert!(
                plugin.badges.is_empty() && plugin.digest.is_empty(),
                "{plugin:?}"
            );
            assert!(!plugin.enabled && !plugin.changed, "{plugin:?}");
        }
    }

    #[test]
    fn a_plugin_of_commands_only_lists_its_buttons_and_enables() {
        let dir = tempfile::tempdir().unwrap();
        let connector = json!({
            "schemaVersion": 1,
            "id": "preview-tools",
            "name": "Preview tools",
            "version": "1.0.0",
            "commands": [{
                "id": "capture",
                "title": "Open preview",
                "icon": "pen",
                "action": "url.open",
                "url": "sample-preview://open"
            }],
            "contributes": { "session.toolbar": ["capture"] }
        });
        write_manifest(dir.path(), "preview-tools", &connector);
        let found = found_by_id(dir.path(), "preview-tools");
        let enabled = [EnabledPlugin {
            id: "preview-tools".to_owned(),
            digest: found.digest.clone(),
        }];
        let plugin = info(
            found,
            &enabled,
            &PluginSettings::default(),
            &BTreeMap::new(),
        );
        assert!(plugin.enabled && plugin.badges.is_empty(), "{plugin:?}");
        assert_eq!(
            serde_json::to_value(&plugin.commands).unwrap(),
            json!([{
                "id": "capture",
                "title": "Open preview",
                "icon": "pen",
                "action": { "kind": "url.open", "url": "sample-preview://open" }
            }])
        );
        assert_eq!(
            serde_json::to_value(&plugin.placements).unwrap(),
            json!([{ "slot": "session.toolbar", "commandId": "capture" }])
        );
    }

    #[test]
    fn a_setting_value_is_checked_against_the_manifest_and_falls_back_once_stale() {
        let dir = tempfile::tempdir().unwrap();
        let mut with_settings = manifest("changes", "Changes", &["./changes.sh"]);
        with_settings["settings"] = json!([
            { "id": "short", "kind": "toggle", "label": "Short counts", "default": true },
            {
                "id": "scope",
                "kind": "select",
                "label": "Count",
                "default": "all",
                "options": [
                    { "value": "all", "label": "All changes" },
                    { "value": "staged", "label": "Staged only" }
                ]
            },
            { "id": "prefix", "kind": "text", "label": "Prefix", "default": "" }
        ]);
        write_manifest(dir.path(), "changes", &with_settings);
        let defaults = json!({ "short": true, "scope": "all", "prefix": "" });
        let initial = info(
            found_by_id(dir.path(), "changes"),
            &[],
            &PluginSettings::default(),
            &BTreeMap::new(),
        );
        assert_eq!(initial.problem, None);
        assert_eq!(values(&initial), defaults);

        let mut stored = PluginSettings::default();
        stored.insert(
            "changes".to_owned(),
            BTreeMap::from([
                (
                    "scope".to_owned(),
                    PluginSettingValue::Text("staged".to_owned()),
                ),
                (
                    "prefix".to_owned(),
                    PluginSettingValue::Text("git".to_owned()),
                ),
            ]),
        );
        let saved = info(
            found_by_id(dir.path(), "changes"),
            &[],
            &stored,
            &BTreeMap::new(),
        );
        assert_eq!(
            values(&saved),
            json!({ "short": true, "scope": "staged", "prefix": "git" })
        );

        let mut narrowed = with_settings;
        narrowed["settings"][1]["options"] = json!([{ "value": "all", "label": "All changes" }]);
        write_manifest(dir.path(), "changes", &narrowed);
        let stale = info(
            found_by_id(dir.path(), "changes"),
            &[],
            &stored,
            &BTreeMap::new(),
        );
        assert_eq!(
            values(&stale),
            json!({ "short": true, "scope": "all", "prefix": "git" })
        );
    }
}

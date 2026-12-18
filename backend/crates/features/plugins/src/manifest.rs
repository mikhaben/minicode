use std::collections::{BTreeMap, BTreeSet};

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

use minicode_protocol::plugins::{
    PLUGIN_ID_BYTES, PluginAction, PluginBadge, PluginCommand, PluginIcon, PluginPlacement,
    PluginSetting, PluginSettingControl, PluginSettingOption, PluginSettingValue, PluginSlot,
    is_plugin_id,
};

use crate::badges::{BADGE_KEY_BYTES, badge_key, is_key, refused_in_text};
use crate::settings::{Unfit, listed, put};

pub(crate) const MANIFEST_FILE: &str = "minicode-plugin.json";

const SCHEMA_VERSION: u64 = 1;

pub(crate) const BADGES_PER_PLUGIN: usize = 4;
const COMMANDS_PER_PLUGIN: usize = 8;
const SETTINGS_PER_PLUGIN: usize = 20;
const OPTIONS_PER_SETTING: usize = 20;

const NAME_CHARS: usize = 64;
const VERSION_CHARS: usize = 64;
const DESCRIPTION_CHARS: usize = 200;
const TITLE_CHARS: usize = 32;
const LABEL_CHARS: usize = 64;
const OPTION_VALUE_CHARS: usize = 64;
const URL_CHARS: usize = 2_048;

const ICONS: [(&str, PluginIcon); 2] = [
    ("clipboard", PluginIcon::Clipboard),
    ("pen", PluginIcon::Pen),
];

const SLOTS: [(&str, PluginSlot); 2] = [
    ("session.toolbar", PluginSlot::SessionToolbar),
    ("composer.actions", PluginSlot::ComposerActions),
];

const COMPOSER_PASTE: &str = "composer.paste";
const URL_OPEN: &str = "url.open";

const TOGGLE: &str = "toggle";
const SELECT: &str = "select";
const TEXT: &str = "text";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    pub badges: Vec<PluginBadge>,
    pub commands: Vec<PluginCommand>,
    pub placements: Vec<PluginPlacement>,
    pub settings: Vec<PluginSetting>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Versioned {
    schema_version: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    #[serde(rename = "schemaVersion")]
    _schema_version: IgnoredAny,
    id: String,
    name: String,
    version: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    badges: Vec<RawBadge>,
    #[serde(default)]
    commands: Vec<RawCommand>,
    #[serde(default)]
    contributes: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    settings: Vec<RawSetting>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBadge {
    key: String,
    command: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCommand {
    id: String,
    title: String,
    icon: String,
    action: String,
    #[serde(default, deserialize_with = "present_url")]
    url: Option<String>,
}

fn present_url<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSetting {
    id: String,
    kind: String,
    label: String,
    #[serde(default)]
    options: Option<Vec<RawOption>>,
    default: PluginSettingValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOption {
    value: String,
    label: String,
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn within(field: &str, name: &str, limit: usize, actual: usize) -> Result<(), String> {
    if actual > limit {
        return Err(format!(
            "{field} is over its limit: {name}={limit}, asked for {actual}"
        ));
    }
    Ok(())
}

fn display_text(field: &str, text: &str, name: &str, limit: usize) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err(format!("{field} is blank"));
    }
    if let Some(refused) = text.chars().find(|c| refused_in_text(*c)) {
        return Err(format!(
            "{field} is one line of visible characters; it holds U+{:04X}",
            u32::from(refused)
        ));
    }
    within(field, name, limit, text.chars().count())
}

fn named<T: Copy>(field: &str, raw: &str, known: &[(&str, T)]) -> Result<T, String> {
    known
        .iter()
        .find(|(name, _)| *name == raw)
        .map(|(_, value)| *value)
        .ok_or_else(|| not_named(field, raw, known.iter().map(|(name, _)| *name)))
}

fn not_named<'a>(field: &str, raw: &str, known: impl IntoIterator<Item = &'a str>) -> String {
    format!("{field} is {raw:?}; it is one of {}", listed(known))
}

fn unique_id(field: &str, id: &str, seen: &mut BTreeSet<String>) -> Result<(), String> {
    if !is_key(id) {
        return Err(format!(
            "{field} {id:?} isn't an id: 1 to {BADGE_KEY_BYTES} of a-z, 0-9, '_' and '-', \
             starting with a letter or digit"
        ));
    }
    if !seen.insert(id.to_owned()) {
        return Err(format!("{field} {id:?} repeats an earlier id"));
    }
    Ok(())
}

pub(crate) fn parse(folder_name: &str, bytes: &[u8]) -> Result<Manifest, String> {
    let unreadable = |error: serde_json::Error| format!("{MANIFEST_FILE}: {error}");
    let version: Versioned = serde_json::from_slice(bytes).map_err(unreadable)?;
    match version.schema_version {
        Some(version) if version == json!(SCHEMA_VERSION) => {}
        Some(version) => {
            return Err(format!(
                "schemaVersion is {version}; this Minicode reads {SCHEMA_VERSION}"
            ));
        }
        None => {
            return Err(format!(
                "schemaVersion is missing; this Minicode reads {SCHEMA_VERSION}"
            ));
        }
    }
    let raw: RawManifest = serde_json::from_slice(bytes).map_err(unreadable)?;
    if !is_plugin_id(&raw.id) {
        return Err(format!(
            "id {:?} isn't 1 to {PLUGIN_ID_BYTES} of a-z, 0-9 and '-', starting with a letter or \
             digit",
            raw.id
        ));
    }
    if raw.id != folder_name {
        return Err(format!(
            "id {:?} differs from its folder's name {folder_name:?}; they must be equal",
            raw.id
        ));
    }
    display_text("name", &raw.name, "plugin_name_chars", NAME_CHARS)?;
    display_text(
        "version",
        &raw.version,
        "plugin_version_chars",
        VERSION_CHARS,
    )?;
    if let Some(description) = &raw.description {
        display_text(
            "description",
            description,
            "plugin_description_chars",
            DESCRIPTION_CHARS,
        )?;
    }
    if raw.badges.is_empty() && raw.commands.is_empty() {
        return Err("a plugin declares at least one of badges or commands".to_owned());
    }
    let badges = badges(raw.badges)?;
    let commands = commands(raw.commands)?;
    let placements = placements(raw.contributes, &commands)?;
    Ok(Manifest {
        id: raw.id,
        name: raw.name,
        version: raw.version,
        description: raw.description,
        badges,
        commands,
        placements,
        settings: settings(raw.settings)?,
    })
}

fn badges(raw: Vec<RawBadge>) -> Result<Vec<PluginBadge>, String> {
    within("badges", "plugin_badges", BADGES_PER_PLUGIN, raw.len())?;
    let mut keys = BTreeSet::new();
    let mut badges = Vec::with_capacity(raw.len());
    for (index, badge) in raw.into_iter().enumerate() {
        let key = badge_key(&badge.key)
            .map_err(|error| format!("badges[{index}].key: {}", error.message))?;
        if !keys.insert(key.clone()) {
            return Err(format!(
                "badges[{index}].key {key:?} repeats an earlier badge's key; each key is used once"
            ));
        }
        if badge.command.first().is_none_or(String::is_empty) {
            return Err(format!(
                "badges[{index}].command is empty; it is the program to run and its arguments"
            ));
        }
        badges.push(PluginBadge {
            key,
            command: badge.command,
        });
    }
    Ok(badges)
}

fn commands(raw: Vec<RawCommand>) -> Result<Vec<PluginCommand>, String> {
    within(
        "commands",
        "plugin_commands",
        COMMANDS_PER_PLUGIN,
        raw.len(),
    )?;
    let mut ids = BTreeSet::new();
    let mut titles = BTreeMap::new();
    raw.into_iter()
        .enumerate()
        .map(|(index, command)| {
            let field = |name: &str| format!("commands[{index}].{name}");
            unique_id(&field("id"), &command.id, &mut ids)?;
            display_text(
                &field("title"),
                &command.title,
                "plugin_title_chars",
                TITLE_CHARS,
            )?;
            if let Some(previous) = titles.insert(command.title.clone(), command.id.clone()) {
                return Err(format!(
                    "{} {:?} is shared by commands {previous:?} and {:?}; command titles must be unique",
                    field("title"), command.title, command.id
                ));
            }
            let icon = named(&field("icon"), &command.icon, &ICONS)?;
            let action = match (command.action.as_str(), command.url) {
                (COMPOSER_PASTE, None) => PluginAction::ComposerPaste,
                (URL_OPEN, Some(url)) => {
                    openable(&field("url"), &url)?;
                    PluginAction::UrlOpen { url }
                }
                (URL_OPEN, None) => {
                    return Err(format!("{} is missing; {URL_OPEN} opens it", field("url")));
                }
                (COMPOSER_PASTE, Some(_)) => {
                    return Err(format!("{} belongs to {URL_OPEN} only", field("url")));
                }
                (unknown, _) => {
                    return Err(not_named(
                        &field("action"),
                        unknown,
                        [COMPOSER_PASTE, URL_OPEN],
                    ));
                }
            };
            Ok(PluginCommand {
                id: command.id,
                title: command.title,
                icon,
                action,
            })
        })
        .collect()
}

fn openable(field: &str, url: &str) -> Result<(), String> {
    within(field, "plugin_url_chars", URL_CHARS, url.chars().count())?;
    if url.chars().any(|c| c.is_whitespace() || refused_in_text(c)) {
        return Err(format!("{field} holds a space or an invisible character"));
    }
    let parsed =
        Url::parse(url).map_err(|error| format!("{field} isn't an absolute URL: {error}"))?;
    if parsed.scheme() == "file" {
        return Err(format!(
            "{field} is a file URL, which could launch a program on this machine"
        ));
    }
    Ok(())
}

fn placements(
    raw: BTreeMap<String, Vec<String>>,
    commands: &[PluginCommand],
) -> Result<Vec<PluginPlacement>, String> {
    let mut placements = Vec::new();
    for (name, ids) in raw {
        let slot = named("contributes", &name, &SLOTS)?;
        let mut placed = BTreeSet::new();
        for (index, command_id) in ids.into_iter().enumerate() {
            let field = format!("contributes.{name}[{index}]");
            if !commands.iter().any(|command| command.id == command_id) {
                return Err(format!(
                    "{field} {command_id:?} isn't the id of one of the plugin's commands"
                ));
            }
            if !placed.insert(command_id.clone()) {
                return Err(format!("{field} {command_id:?} is already in that slot"));
            }
            placements.push(PluginPlacement { slot, command_id });
        }
    }
    Ok(placements)
}

fn settings(raw: Vec<RawSetting>) -> Result<Vec<PluginSetting>, String> {
    within(
        "settings",
        "plugin_settings",
        SETTINGS_PER_PLUGIN,
        raw.len(),
    )?;
    let mut ids = BTreeSet::new();
    raw.into_iter()
        .enumerate()
        .map(|(index, setting)| {
            let field = |name: &str| format!("settings[{index}].{name}");
            unique_id(&field("id"), &setting.id, &mut ids)?;
            display_text(
                &field("label"),
                &setting.label,
                "plugin_label_chars",
                LABEL_CHARS,
            )?;
            let mut control = match (setting.kind.as_str(), setting.options) {
                (TOGGLE, None) => PluginSettingControl::Toggle {
                    default: false,
                    value: false,
                },
                (SELECT, Some(raw)) => PluginSettingControl::Select {
                    options: options(&field("options"), raw)?,
                    default: String::new(),
                    value: String::new(),
                },
                (TEXT, None) => PluginSettingControl::Text {
                    default: String::new(),
                    value: String::new(),
                },
                (SELECT, None) => {
                    return Err(format!(
                        "{} is missing; a {SELECT} offers them",
                        field("options")
                    ));
                }
                (TOGGLE | TEXT, Some(_)) => {
                    return Err(format!("{} belongs to {SELECT} only", field("options")));
                }
                (unknown, _) => {
                    return Err(not_named(&field("kind"), unknown, [TOGGLE, SELECT, TEXT]));
                }
            };
            put(&mut control, &setting.default).map_err(|unfit| match unfit {
                Unfit::Expected(expected) => {
                    format!("{} isn't {expected}", field("default"))
                }
                Unfit::TooLong(limit) => format!("{} is too long: {limit}", field("default")),
            })?;
            keep_as_default(&mut control);
            Ok(PluginSetting {
                id: setting.id,
                label: setting.label,
                control,
            })
        })
        .collect()
}

fn keep_as_default(control: &mut PluginSettingControl) {
    match control {
        PluginSettingControl::Toggle { default, value } => *default = *value,
        PluginSettingControl::Select { default, value, .. }
        | PluginSettingControl::Text { default, value } => default.clone_from(value),
        PluginSettingControl::Unknown => {}
    }
}

fn options(field: &str, raw: Vec<RawOption>) -> Result<Vec<PluginSettingOption>, String> {
    if raw.is_empty() {
        return Err(format!("{field} is empty; a {SELECT} offers at least one"));
    }
    within(
        field,
        "plugin_setting_options",
        OPTIONS_PER_SETTING,
        raw.len(),
    )?;
    let mut values = BTreeSet::new();
    raw.into_iter()
        .enumerate()
        .map(|(index, option)| {
            let value = format!("{field}[{index}].value");
            display_text(
                &value,
                &option.value,
                "plugin_option_value_chars",
                OPTION_VALUE_CHARS,
            )?;
            if !values.insert(option.value.clone()) {
                return Err(format!(
                    "{value} {:?} repeats an earlier option",
                    option.value
                ));
            }
            display_text(
                &format!("{field}[{index}].label"),
                &option.label,
                "plugin_label_chars",
                LABEL_CHARS,
            )?;
            Ok(PluginSettingOption {
                value: option.value,
                label: option.label,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn manifest(value: serde_json::Value) -> Result<Manifest, String> {
        parse("git-status", value.to_string().as_bytes())
    }

    fn valid() -> serde_json::Value {
        json!({ "schemaVersion": 1, "id": "git-status", "name": "Git status", "version": "1.0.0",
            "badges": [{ "key": "changes", "command": ["./changes.sh", "--short"] }] })
    }

    #[test]
    fn a_manifest_keeps_its_badges_and_commands_as_written() {
        let parsed = manifest(valid()).unwrap();
        assert_eq!(parsed.id, "git-status");
        assert_eq!(parsed.description, None);
        assert_eq!(
            parsed.badges,
            [PluginBadge {
                key: "changes".to_owned(),
                command: vec!["./changes.sh".to_owned(), "--short".to_owned()],
            }]
        );
    }

    fn connector() -> serde_json::Value {
        json!({ "schemaVersion": 1, "id": "git-status", "name": "Preview tools", "version": "1.0.0",
            "description": "Open a preview and paste into the composer.",
            "commands": [
                { "id": "capture", "title": "Open preview", "icon": "pen", "action": "url.open",
                  "url": "sample-preview://open" },
                { "id": "paste", "title": "Paste capture", "icon": "clipboard",
                  "action": "composer.paste" },
            ],
            "contributes": { "session.toolbar": ["capture"], "composer.actions": ["paste"] } })
    }

    fn with_settings(settings: serde_json::Value) -> serde_json::Value {
        let mut changed = valid();
        changed["settings"] = settings;
        changed
    }

    fn edited(
        mut from: serde_json::Value,
        pointer: &str,
        value: serde_json::Value,
    ) -> serde_json::Value {
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        let parent = from.pointer_mut(parent).unwrap();
        match key.parse::<usize>() {
            Ok(index) => parent[index] = value,
            Err(_) => parent[key] = value,
        }
        from
    }

    fn assert_refused(value: serde_json::Value, parts: &[&str]) {
        let problem = manifest(value.clone()).expect_err(&value.to_string());
        for part in parts {
            assert!(problem.contains(part), "{part:?} in {problem:?}");
        }
    }

    #[test]
    fn a_plugin_of_commands_only_lists_what_each_button_does_and_where_it_is() {
        let parsed = manifest(connector()).unwrap();
        assert!(parsed.badges.is_empty() && parsed.settings.is_empty());
        assert_eq!(
            serde_json::to_value(&parsed.commands).unwrap(),
            json!([
                { "id": "capture", "title": "Open preview", "icon": "pen",
                  "action": { "kind": "url.open", "url": "sample-preview://open" } },
                { "id": "paste", "title": "Paste capture", "icon": "clipboard",
                  "action": { "kind": "composer.paste" } },
            ])
        );
        let mut placements = serde_json::to_value(&parsed.placements).unwrap();
        let placements = placements.as_array_mut().unwrap();
        placements.sort_by_key(|placement| placement["slot"].to_string());
        assert_eq!(
            *placements,
            [
                json!({ "slot": "composer.actions", "commandId": "paste" }),
                json!({ "slot": "session.toolbar", "commandId": "capture" }),
            ]
        );
    }

    #[test]
    fn settings_list_their_kind_options_and_default() {
        let parsed = manifest(with_settings(json!([
            { "id": "short", "kind": "toggle", "label": "Short counts", "default": true },
            { "id": "scope", "kind": "select", "label": "Count", "default": "staged",
              "options": [{ "value": "all", "label": "All changes" },
                  { "value": "staged", "label": "Staged only" }] },
            { "id": "prefix", "kind": "text", "label": "Prefix", "default": "" },
        ])))
        .unwrap();
        assert_eq!(
            serde_json::to_value(&parsed.settings).unwrap(),
            json!([
                { "id": "short", "label": "Short counts",
                  "control": { "kind": "toggle", "default": true, "value": true } },
                { "id": "scope", "label": "Count",
                  "control": { "kind": "select", "default": "staged", "value": "staged",
                      "options": [{ "value": "all", "label": "All changes" },
                          { "value": "staged", "label": "Staged only" }] } },
                { "id": "prefix", "label": "Prefix",
                  "control": { "kind": "text", "default": "", "value": "" } },
            ])
        );
    }

    #[test]
    fn the_schema_version_is_required_and_must_be_1() {
        let mut missing = valid();
        missing.as_object_mut().unwrap().remove("schemaVersion");
        assert_refused(missing, &["schemaVersion is missing", "reads 1"]);
        for version in [json!(2), json!("1"), json!(0), json!(1.5), json!(null)] {
            assert_refused(
                edited(valid(), "/schemaVersion", version),
                &["schemaVersion", "reads 1"],
            );
        }
        let mut newer = edited(valid(), "/schemaVersion", json!(2));
        newer["panels"] = json!([]);
        assert_refused(newer, &["schemaVersion is 2"]);
    }

    #[test]
    fn a_plugin_declares_badges_or_commands() {
        for value in [
            edited(valid(), "/badges", json!([])),
            edited(connector(), "/commands", json!([])),
        ] {
            assert_refused(value, &["badges or commands"]);
        }
    }

    #[test]
    fn there_is_no_permissions_field() {
        assert_refused(
            edited(connector(), "/permissions", json!(["composer.paste"])),
            &["permissions"],
        );
    }

    #[test]
    fn an_unknown_name_is_refused_with_the_names_that_exist() {
        let setting = json!([{ "id": "a", "kind": "number", "label": "A", "default": 1 }]);
        for (value, parts) in [
            (
                edited(connector(), "/commands/0/action", json!("session.send")),
                &["commands[0].action", "composer.paste, url.open"][..],
            ),
            (
                edited(connector(), "/commands/1/icon", json!("unknown")),
                &["commands[1].icon", "clipboard, pen"],
            ),
            (
                edited(connector(), "/contributes/command.palette", json!([])),
                &["contributes", "session.toolbar, composer.actions"],
            ),
            (
                with_settings(setting),
                &["settings[0].kind", "toggle, select, text"],
            ),
        ] {
            assert_refused(value, parts);
        }
    }

    #[test]
    fn a_url_is_for_url_open_only_and_absolute_and_never_a_file() {
        let url = |url: serde_json::Value| edited(connector(), "/commands/0/url", url);
        for open in ["https://example.com/a?b#c", "mailto:a@example.com"] {
            assert!(manifest(url(json!(open))).is_ok(), "{open}");
        }
        let mut missing = connector();
        missing["commands"][0]
            .as_object_mut()
            .unwrap()
            .remove("url");
        assert_refused(missing, &["commands[0].url is missing"]);
        assert_refused(
            edited(connector(), "/commands/1/url", json!("https://example.com")),
            &["commands[1].url", "url.open only"],
        );
        for invalid in [json!(null), json!(42)] {
            assert_refused(
                edited(connector(), "/commands/1/url", invalid),
                &["expected a string"],
            );
        }
        for relative in ["capture", "/capture", "//host/capture", ""] {
            assert_refused(url(json!(relative)), &["commands[0].url", "absolute"]);
        }
        for file in [
            "file:///Applications/A.app",
            "FILE:/Applications/A.app",
            "file:a",
        ] {
            assert_refused(url(json!(file)), &["commands[0].url", "file URL"]);
        }
        for hidden in [" file:///a", "fi\nle:///a", "https://a.example/\u{202e}b"] {
            assert_refused(url(json!(hidden)), &["commands[0].url", "space"]);
        }
    }

    #[test]
    fn a_slot_holds_ids_of_commands_that_exist_once_each() {
        assert_refused(
            edited(
                connector(),
                "/contributes/session.toolbar",
                json!(["capture", "gone"]),
            ),
            &["contributes.session.toolbar[1]", "gone"],
        );
        assert_refused(
            edited(
                connector(),
                "/contributes/session.toolbar",
                json!(["capture", "capture"]),
            ),
            &["contributes.session.toolbar[1]", "already"],
        );
        let both = edited(
            connector(),
            "/contributes/composer.actions",
            json!(["paste", "capture"]),
        );
        assert_eq!(manifest(both).unwrap().placements.len(), 3);
    }

    #[test]
    fn ids_are_unique_and_follow_the_badge_key_grammar() {
        assert_refused(
            edited(connector(), "/commands/1/id", json!("capture")),
            &["commands[1].id", "repeats"],
        );
        let toggle =
            |id: &str| json!({ "id": id, "kind": "toggle", "label": "A", "default": true });
        assert_refused(
            with_settings(json!([toggle("a"), toggle("a")])),
            &["settings[1].id", "repeats"],
        );
        for id in ["", "A", "a.b", "__proto__", &"a".repeat(33)] {
            assert_refused(with_settings(json!([toggle(id)])), &["settings[0].id"]);
            assert_refused(
                edited(connector(), "/commands/0/id", json!(id)),
                &["commands[0].id"],
            );
        }
    }

    #[test]
    fn duplicate_command_titles_name_both_ids() {
        assert_refused(
            edited(connector(), "/commands/1/title", json!("Open preview")),
            &["commands[1].title", "\"capture\"", "\"paste\""],
        );
    }

    #[test]
    fn a_settings_default_and_options_fit_its_kind() {
        let option = json!({ "value": "all", "label": "All" });
        let select = |options: serde_json::Value, default: &str| {
            json!({ "id": "a", "kind": "select", "label": "A", "options": options,
                "default": default })
        };
        let plain = |kind: &str, default: serde_json::Value| json!({ "id": "a", "kind": kind, "label": "A", "default": default });
        for (setting, part) in [
            (plain("toggle", json!("true")), "settings[0].default"),
            (plain("text", json!(1)), "settings[0].default"),
            (plain("text", json!("a\nb")), "settings[0].default"),
            (plain("text", json!("x".repeat(1_025))), "asked for 1025"),
            (
                plain("select", json!("all")),
                "settings[0].options is missing",
            ),
            (select(json!([]), "all"), "settings[0].options is empty"),
            (select(json!([option]), "staged"), "settings[0].default"),
            (
                select(json!([option, option]), "all"),
                "settings[0].options[1].value",
            ),
            (
                json!({ "id": "a", "kind": "toggle", "label": "A", "options": [option],
                    "default": true }),
                "settings[0].options belongs to select",
            ),
            (
                json!({ "id": "a", "kind": "toggle", "label": "A" }),
                "default",
            ),
        ] {
            assert_refused(with_settings(json!([setting])), &[part]);
        }
    }

    #[test]
    fn text_a_plugin_supplies_is_one_visible_line() {
        let setting =
            json!([{ "id": "a", "kind": "toggle", "label": "a\u{200b}b", "default": true }]);
        for (value, part) in [
            (edited(valid(), "/name", json!("a\nb")), "name"),
            (edited(valid(), "/version", json!("1\u{202e}")), "version"),
            (
                edited(valid(), "/description", json!("a\u{2028}b")),
                "description",
            ),
            (
                edited(connector(), "/commands/0/title", json!("  ")),
                "commands[0].title",
            ),
            (with_settings(setting), "settings[0].label"),
        ] {
            assert_refused(value, &[part]);
        }
    }

    #[test]
    fn counts_keep_a_review_sheet_readable_and_match_the_limits_of_badges_and_model_settings() {
        let badge = |n: usize| json!({ "key": format!("k{n}"), "command": ["./a"] });
        let command = |n: usize| {
            json!({ "id": format!("c{n}"), "title": format!("C{n}"), "icon": "pen",
                "action": "composer.paste" })
        };
        let setting = |n: usize| json!({ "id": format!("s{n}"), "kind": "toggle", "label": "S", "default": true });
        let select = |count: usize| {
            let options: Vec<_> = (0..count)
                .map(|n| json!({ "value": format!("v{n}"), "label": "V" }))
                .collect();
            json!([{ "id": "a", "kind": "select", "label": "A", "options": options,
                "default": "v0" }])
        };
        let many = |from: &dyn Fn(usize) -> serde_json::Value, count: usize| {
            json!((0..count).map(from).collect::<Vec<_>>())
        };
        for (allowed, refused, limit) in [
            (
                edited(valid(), "/badges", many(&badge, 4)),
                edited(valid(), "/badges", many(&badge, 5)),
                "plugin_badges=4, asked for 5",
            ),
            (
                edited(valid(), "/commands", many(&command, 8)),
                edited(valid(), "/commands", many(&command, 9)),
                "plugin_commands=8, asked for 9",
            ),
            (
                with_settings(many(&setting, 20)),
                with_settings(many(&setting, 21)),
                "plugin_settings=20, asked for 21",
            ),
            (
                with_settings(select(20)),
                with_settings(select(21)),
                "plugin_setting_options=20, asked for 21",
            ),
        ] {
            assert_eq!(manifest(allowed).map(drop), Ok(()), "{limit}");
            assert_refused(refused, &[limit]);
        }
    }

    #[test]
    fn lengths_fit_the_row_button_or_field_that_shows_them() {
        let labelled = |label: &str, value: &str| {
            with_settings(json!([{ "id": "a", "kind": "select", "label": label,
                "options": [{ "value": value, "label": label }], "default": value }]))
        };
        let stops_at = |name: &str, limit: usize, with: &dyn Fn(&str) -> serde_json::Value| {
            let fitting = manifest(with(&"x".repeat(limit)));
            assert_eq!(fitting.map(drop), Ok(()), "{name}");
            let over = limit + 1;
            assert_refused(
                with(&"x".repeat(over)),
                &[&format!("{name}={limit}, asked for {over}")],
            );
        };
        stops_at("plugin_name_chars", 64, &|text| {
            edited(valid(), "/name", json!(text))
        });
        stops_at("plugin_version_chars", 64, &|text| {
            edited(valid(), "/version", json!(text))
        });
        stops_at("plugin_description_chars", 200, &|text| {
            edited(valid(), "/description", json!(text))
        });
        stops_at("plugin_title_chars", 32, &|text| {
            edited(connector(), "/commands/0/title", json!(text))
        });
        stops_at("plugin_label_chars", 64, &|text| labelled(text, "v"));
        stops_at("plugin_option_value_chars", 64, &|text| labelled("L", text));
        stops_at("plugin_url_chars", 2_048, &|text| {
            let url = format!("a:{}", &text[2..]);
            edited(connector(), "/commands/0/url", json!(url))
        });
    }

    #[test]
    fn each_refusal_names_its_field() {
        let badge = json!({ "key": "a", "command": ["./a"] });
        let with = |key: &str, value: serde_json::Value| {
            let mut changed = valid();
            changed[key] = value;
            changed
        };
        for (value, field) in [
            (
                with("homepage", json!("https://example.invalid")),
                "homepage",
            ),
            (with("id", json!("other")), "id"),
            (with("id", json!("Git-Status")), "id"),
            (
                with("badges", json!([{ "key": "a", "command": [] }])),
                "badges[0].command",
            ),
            (
                with("badges", json!([{ "key": "a", "command": [""] }])),
                "badges[0].command",
            ),
            (
                with("badges", json!([{ "key": "a.b", "command": ["./a"] }])),
                "badges[0].key",
            ),
            (
                with("badges", json!([badge, { "key": "a", "command": ["./b"] }])),
                "badges[1].key",
            ),
            (
                with(
                    "badges",
                    json!([{ "key": "a", "command": ["./a"], "shell": true }]),
                ),
                "shell",
            ),
        ] {
            let problem = manifest(value.clone()).unwrap_err();
            assert!(problem.contains(field), "{field} in {problem}");
        }
        assert!(
            parse("git-status", b"{")
                .unwrap_err()
                .starts_with(MANIFEST_FILE)
        );
    }

    #[test]
    fn the_digest_is_lowercase_hex_sha256_of_the_bytes() {
        assert_eq!(
            digest(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn plugin_ids_and_digests_follow_their_grammar() {
        use minicode_protocol::plugins::is_manifest_digest;
        for id in ["git-status", "a", "0", &"a".repeat(24)] {
            assert!(is_plugin_id(id), "{id}");
        }
        for id in ["", "-a", "A", "a_b", "a.b", &"a".repeat(25)] {
            assert!(!is_plugin_id(id), "{id}");
        }
        assert!(is_manifest_digest(&digest(b"x")));
        for digest in [
            "".to_owned(),
            "0A".repeat(32),
            "0a".repeat(31),
            "g".repeat(64),
        ] {
            assert!(!is_manifest_digest(&digest), "{digest}");
        }
    }
}

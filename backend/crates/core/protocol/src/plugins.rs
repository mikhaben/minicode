use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::automations::Acknowledged;
use crate::backend::NoParams;
use crate::{Attrs, Method};

pub const PLUGIN_ID_BYTES: usize = 24;

pub const MANIFEST_DIGEST_CHARS: usize = 64;

pub const PLUGIN_TEXT_SETTING_CHARS: usize = 1_024;

pub fn is_plugin_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    let first = bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
    first
        && id.len() <= PLUGIN_ID_BYTES
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

pub fn is_manifest_digest(digest: &str) -> bool {
    digest.len() == MANIFEST_DIGEST_CHARS
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub struct EnabledPlugin {
    pub id: String,
    pub digest: String,
}

pub struct PluginsList;

impl Method for PluginsList {
    const NAME: &'static str = "plugins.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NoParams;
    type Result = PluginsListResult;
}

pub struct PluginsSettingsSet;

impl Method for PluginsSettingsSet {
    const NAME: &'static str = "plugins.settings.set";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = PluginsSettingsSetParams;
    type Result = Acknowledged;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginsSettingsSetParams {
    pub plugin_id: String,
    pub setting_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<PluginSettingValue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PluginsListResult {
    pub folder: String,
    pub plugins: Vec<PluginInfo>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub badges: Vec<PluginBadge>,
    #[schemars(
        description = "What the plugin's buttons do. A command no placement names has none."
    )]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<PluginCommand>,
    #[schemars(
        description = "The plugin's buttons, each slot's in the manifest's order. `commandId` is the id of one of `commands`."
    )]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placements: Vec<PluginPlacement>,
    #[schemars(description = "The settings the plugin declares, in the manifest's order.")]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<PluginSetting>,
    pub digest: String,
    pub enabled: bool,
    pub changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<PluginRunError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PluginBadge {
    pub key: String,
    pub command: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PluginCommand {
    pub id: String,
    pub title: String,
    pub icon: PluginIcon,
    pub action: PluginAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PluginIcon {
    Clipboard,
    Pen,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind")]
pub enum PluginAction {
    #[serde(rename = "composer.paste")]
    ComposerPaste,
    #[serde(rename = "url.open")]
    UrlOpen { url: String },
    #[serde(other, rename = "unknown")]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum PluginSlot {
    #[serde(rename = "session.toolbar")]
    SessionToolbar,
    #[serde(rename = "composer.actions")]
    ComposerActions,
    #[serde(other, rename = "unknown")]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PluginPlacement {
    pub slot: PluginSlot,
    pub command_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PluginSetting {
    pub id: String,
    pub label: String,
    pub control: PluginSettingControl,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
#[schemars(
    description = "How a plugin setting is edited. `value` is the one in use: the stored value when it fits the manifest, else `default`."
)]
pub enum PluginSettingControl {
    Toggle {
        default: bool,
        value: bool,
    },
    Select {
        options: Vec<PluginSettingOption>,
        default: String,
        value: String,
    },
    Text {
        default: String,
        value: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginSettingOption {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum PluginSettingValue {
    Toggle(bool),
    Text(String),
    #[schemars(skip)]
    Unknown(Value),
}

pub type PluginSettings = BTreeMap<String, BTreeMap<String, PluginSettingValue>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PluginRunError {
    pub at: i64,
    pub badge_key: String,
    pub message: String,
}

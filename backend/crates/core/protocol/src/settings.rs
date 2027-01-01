//! Settings: the daemon's typed preferences, read by key (`settings.get`), changed one key at a
//! time (`settings.set`) and watched whole through the `settings` topic. Each machine keeps its
//! own settings; a client reaches another machine's through `env` (D02 of
//! `minicode-frontend/docs/plans/2026-10-12-multi-machine.md`).
//!
//! The keys and defaults are the product's (`MC/src/shared/contracts/backend/settings.ts:20-47`),
//! plus `accounts.manageCredentials` (D66). Harness-keyed settings hold only the four harnesses
//! (D75). Every enum here decodes a value from a newer peer as its `Unknown` variant (D63);
//! `settings.set` refuses `Unknown` with `bad_request`.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::common::HarnessId;
use super::plugins::{EnabledPlugin, PluginSettings};
use super::sessions::{RuntimeMode, WorkItemKind};
use super::traits::{Attrs, Method, Topic, TopicKind};

/// `settings.get`: the requested keys, each with its stored value or its default.
pub struct SettingsGet;

impl Method for SettingsGet {
    const NAME: &'static str = "settings.get";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SettingsGetParams;
    type Result = SettingsGetResult;
}

/// `settings.set`: validates the value by its key's type, saves it and publishes the new settings.
/// Returns the saved value with the settings revision it produced (D81).
pub struct SettingsSet;

impl Method for SettingsSet {
    const NAME: &'static str = "settings.set";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SettingsSetParams;
    type Result = SettingsSetResult;
}

/// `settings`, a `value` topic: every setting with its value or default, then the whole new
/// settings after each change (`MC/host/modules/settings/index.ts:53-60`).
pub struct SettingsTopic;

impl Topic for SettingsTopic {
    const NAME: &'static str = "settings";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SettingsTopicParams;
    type Snapshot = SettingsState;
    type Event = SettingsState;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SettingsGetParams {
    /// A key this daemon doesn't know is skipped, so a newer client still reads the rest while
    /// this daemon's update waits for running work (D63).
    #[serde(deserialize_with = "known_setting_keys")]
    pub keys: Vec<SettingKey>,
}

fn known_setting_keys<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<SettingKey>, D::Error> {
    let names = Vec::<String>::deserialize(deserializer)?;
    Ok(names
        .iter()
        .filter_map(|name| SettingKey::from_name(name))
        .collect())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SettingsGetResult {
    /// One per requested key this daemon knows, in the order asked.
    pub values: Vec<SettingChange>,
}

/// `{key, value}`. The handler decodes `value` by the key's type itself, so a refusal names both
/// the key and the JSON path; the schema is [`SettingChange`]'s.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(with = "SettingChange")]
pub struct SettingsSetParams {
    pub key: SettingKey,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SettingsSetResult {
    /// The value as saved: decoded by its key's type, so fields this daemon doesn't know are gone.
    pub saved: SettingChange,
    /// The settings revision this change produced. A `settings` item with a lower revision
    /// predates it.
    pub revision: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SettingsTopicParams {}

/// One item of the `settings` topic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SettingsState {
    /// Grows by one with every saved change and survives restarts.
    pub revision: u64,
    pub settings: Settings,
    /// Stored values that no longer decode. Each such key holds its default in `settings`; a
    /// `settings.set` of the key overwrites the stored row. Absent when every stored value decodes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub invalid: Vec<InvalidSetting>,
}

/// A stored setting value this daemon cannot decode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InvalidSetting {
    pub key: SettingKey,
    /// Why the stored value failed to decode, naming the JSON path.
    pub error: String,
}

/// Declares every setting once: its wire name, its [`SettingKey`] and [`SettingChange`] variant,
/// its [`Settings`] field, its type and its default.
macro_rules! settings {
    ($(
        $(#[doc = $doc:literal])*
        $name:literal => $variant:ident, $field:ident: $ty:ty = $default:expr;
    )*) => {
        /// A setting's name on the wire. Only clients send it, so a name this daemon doesn't know
        /// fails to decode instead of decoding as `Unknown`; `settings.get` skips such a name.
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
            JsonSchema,
        )]
        pub enum SettingKey {
            $( $(#[doc = $doc])* #[serde(rename = $name)] $variant, )*
        }

        impl SettingKey {
            /// Every key, in declaration order.
            pub const ALL: &'static [SettingKey] = &[$(SettingKey::$variant),*];

            pub fn as_str(self) -> &'static str {
                match self {
                    $(SettingKey::$variant => $name,)*
                }
            }

            /// The key named `name`, or `None` for a name this daemon doesn't know.
            pub fn from_name(name: &str) -> Option<SettingKey> {
                match name {
                    $($name => Some(SettingKey::$variant),)*
                    _ => None,
                }
            }
        }

        /// Every setting. A key missing from the JSON reads as its default.
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
        #[serde(default)]
        pub struct Settings {
            $( $(#[doc = $doc])* #[serde(rename = $name)] pub $field: $ty, )*
        }

        impl Default for Settings {
            fn default() -> Settings {
                Settings {
                    $($field: $default,)*
                }
            }
        }

        impl Settings {
            /// `key` with its value here.
            pub fn get(&self, key: SettingKey) -> SettingChange {
                match key {
                    $(SettingKey::$variant => SettingChange::$variant(self.$field.clone()),)*
                }
            }

            pub fn apply(&mut self, change: SettingChange) {
                match change {
                    $(SettingChange::$variant(value) => self.$field = value,)*
                }
            }
        }

        /// One setting with its value: `{key, value}`.
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
        #[serde(tag = "key", content = "value")]
        pub enum SettingChange {
            $( $(#[doc = $doc])* #[serde(rename = $name)] $variant($ty), )*
        }

        impl SettingChange {
            pub fn key(&self) -> SettingKey {
                match self {
                    $(SettingChange::$variant(_) => SettingKey::$variant,)*
                }
            }

            /// Decodes `value` by `key`'s type. The error's path is relative to `value`.
            pub fn decode(
                key: SettingKey,
                value: Value,
            ) -> Result<SettingChange, serde_path_to_error::Error<serde_json::Error>> {
                Ok(match key {
                    $(SettingKey::$variant => {
                        SettingChange::$variant(serde_path_to_error::deserialize(value)?)
                    })*
                })
            }

            /// The value alone, as JSON.
            pub fn value(&self) -> Result<Value, serde_json::Error> {
                match self {
                    $(SettingChange::$variant(value) => serde_json::to_value(value),)*
                }
            }
        }
    };
}

settings! {
    "worktrees.branchNamingMode" => WorktreesBranchNamingMode,
        worktrees_branch_naming_mode: BranchNamingMode = BranchNamingMode::Static;
    "worktrees.branchPrefix" => WorktreesBranchPrefix,
        worktrees_branch_prefix: String = "mc".to_owned();
    "worktrees.branchInstructions" => WorktreesBranchInstructions,
        worktrees_branch_instructions: String = String::new();
    "worktrees.deleteWithSession" => WorktreesDeleteWithSession,
        worktrees_delete_with_session: bool = false;
    "worktrees.deleteMerged" => WorktreesDeleteMerged,
        worktrees_delete_merged: bool = false;
    "worktrees.inactiveDays" => WorktreesInactiveDays,
        worktrees_inactive_days: Option<u32> = None;
    "worktrees.settledDays" => WorktreesSettledDays,
        worktrees_settled_days: Option<u32> = None;
    "worktrees.deleteUnchanged" => WorktreesDeleteUnchanged,
        worktrees_delete_unchanged: bool = false;
    "worktrees.keepLocalChanges" => WorktreesKeepLocalChanges,
        worktrees_keep_local_changes: WorktreeKeepWhen = WorktreeKeepWhen::UncommittedChanges;
    "worktrees.keepUnpushed" => WorktreesKeepUnpushed,
        worktrees_keep_unpushed: bool = true;
    /// Binary paths that replace lookup, per harness.
    "providers.binaryPaths" => ProvidersBinaryPaths,
        providers_binary_paths: BTreeMap<HarnessId, String> = BTreeMap::new();
    /// Whether this machine opportunistically compacts quiescent conversations after 50 minutes.
    "sessions.idleCompaction" => SessionsIdleCompaction,
        sessions_idle_compaction: bool = true;
    /// Whether new eligible Minicode usage limits automatically arm resume at reset.
    "sessions.autoResumeAtReset" => SessionsAutoResumeAtReset,
        sessions_auto_resume_at_reset: bool = false;
    /// How many days after its last activity an idle Minicode session archives itself; null is
    /// off.
    "sessions.autoArchiveDays.minicode" => SessionsAutoArchiveDaysMinicode,
        sessions_auto_archive_days_minicode: Option<u32> = None;
    /// How many days after its last activity an idle MiniBot sub-agent archives itself; null is
    /// off.
    "sessions.autoArchiveDays.minibot" => SessionsAutoArchiveDaysMinibot,
        sessions_auto_archive_days_minibot: Option<u32> = Some(7);
    /// What a message sent during a turn does.
    "sessions.followUpBehavior" => SessionsFollowUpBehavior,
        sessions_follow_up_behavior: FollowUpBehavior = FollowUpBehavior::Steer;
    /// The harness, models and model settings a new session starts with, as the user set them.
    "models.defaults" => ModelsDefaults,
        models_defaults: ModelDefaults = ModelDefaults::default();
    /// What the composer last picked, which a new session falls back to after the defaults.
    "models.lastUsed" => ModelsLastUsed,
        models_last_used: LastUsedModel = LastUsedModel::default();
    /// The models the user starred, in the order starred: the model picker's favorites and the
    /// first launches `minicode-cli help` and `models list` show.
    "models.favorites" => ModelsFavorites,
        models_favorites: Vec<FavoriteModel> = Vec::new();
    /// The models a session continues on, in order, when its model can't serve a turn: at most
    /// 5. Empty, sessions never fall back.
    "models.fallbacks" => ModelsFallbacks,
        models_fallbacks: Vec<FallbackModel> = Vec::new();
    /// Harnesses the model picker hides on this machine.
    "models.pickerHidden" => ModelsPickerHidden,
        models_picker_hidden: Vec<HarnessId> = Vec::new();
    /// Whether Claude Code runs the user's own hooks.
    "providers.claudeHooks" => ProvidersClaudeHooks,
        providers_claude_hooks: bool = true;
    /// Notification preferences per project id.
    "notifications.projects" => NotificationsProjects,
        notifications_projects: BTreeMap<String, NotificationPreference> = BTreeMap::new();
    /// The places notifications come from.
    "notifications.catalog" => NotificationsCatalog,
        notifications_catalog: Vec<NotificationSource> = Vec::new();
    /// Whether this machine alerts its registered phones (D361). A machine can't turn a phone on:
    /// only that phone can ask its OS for permission and a token.
    "notifications.push" => NotificationsPush,
        notifications_push: bool = true;
    /// Only accounts.rotation.set edits these controls.
    "accounts.autoRotate" => AccountsAutoRotate,
        accounts_auto_rotate: AutoRotate = AutoRotate::default();
    "accounts.rotationExcluded" => AccountsRotationExcluded,
        accounts_rotation_excluded: Vec<String> = Vec::new();
    /// Labels the user gave this machine's accounts, by account id.
    "accounts.labels" => AccountsLabels,
        accounts_labels: BTreeMap<String, String> = BTreeMap::new();
    /// What the inbox shows; `null` until the user picks.
    "inbox.scope" => InboxScope,
        inbox_scope: Option<InboxScope> = None;
    /// Whether a `dev` daemon manages the machine's live credentials when no other daemon does
    /// (D66). `prod` always tries to.
    "accounts.manageCredentials" => AccountsManageCredentials,
        accounts_manage_credentials: bool = false;
    /// Each CLI's data folder, by harness: absolute or `~/…`. Only `providers.setDataFolder`
    /// writes it; `settings.set` refuses it.
    "providers.dataFolders" => ProvidersDataFolders,
        providers_data_folders: BTreeMap<HarnessId, String> = BTreeMap::new();
    /// Whether each harness launches without its built-in subagent tools (Claude's `Agent` and
    /// `Workflow`, Codex's multi-agent tools, OpenCode's `subagent`), so agents start other
    /// agents through `minicode-cli`. Pi has none. Antigravity's stay on: `agy acp` has no switch.
    /// Applies to each session's next process.
    "agents.disableBuiltinSubagents" => AgentsDisableBuiltinSubagents,
        agents_disable_builtin_subagents: bool = false;
    /// Whether a machine this daemon reconnects to gets this build when it is strictly newer than
    /// the machine's, by release version and then commit time.
    "machines.updateMode" => MachinesUpdateMode,
        machines_update_mode: MachineUpdateMode = MachineUpdateMode::Manual;
    "plugins.enabled" => PluginsEnabled,
        plugins_enabled: Vec<EnabledPlugin> = Vec::new();
    "plugins.settings" => PluginsSettings,
        plugins_settings: PluginSettings = PluginSettings::new();
    /// Maximum concurrent local jobs on this machine (0 pauses admission; null derives from memory).
    "jobs.slots" => JobsSlots,
        jobs_slots: Option<u32> = None;
    /// Battery start and stop floors for jobs on this machine.
    "jobs.battery" => JobsBattery,
        jobs_battery: JobsBatteryPolicy = JobsBatteryPolicy::default();
    /// Whether this machine accepts remote jobs from other connected machines.
    "jobs.acceptRemote" => JobsAcceptRemote,
        jobs_accept_remote: bool = false;
    /// Whether this machine accepts remote subagent sessions from other connected machines.
    "agents.acceptRemote" => AgentsAcceptRemote,
        agents_accept_remote: bool = false;
    /// Maximum concurrent working remote subagent sessions on this machine (1 to 8).
    "agents.remoteLimit" => AgentsRemoteLimit,
        agents_remote_limit: u32 = 1;
    /// Whether this machine accepts remote simulator control from other connected machines.
    "simulators.acceptRemote" => SimulatorsAcceptRemote,
        simulators_accept_remote: bool = false;
    "connections.allowLocal" => ConnectionsAllowLocal,
        connections_allow_local: bool = false;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum BranchNamingMode {
    #[default]
    Static,
    Semantic,
    Custom,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum WorktreeKeepWhen {
    AnyLocalFiles,
    #[default]
    UncommittedChanges,
    TrackedChanges,
    #[serde(other)]
    Unknown,
}

/// How a machine's daemon is kept up to date.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MachineUpdateMode {
    /// Only the user's Update (`machines.update`) installs a build.
    #[default]
    Manual,
    /// A reconnect installs this build when it is strictly newer, as `machines.update` would.
    Auto,
    #[serde(other)]
    Unknown,
}

/// What a message sent while a turn runs does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FollowUpBehavior {
    /// Joins the running turn.
    #[default]
    Steer,
    /// Waits for the turn to end.
    Queue,
    #[serde(other)]
    Unknown,
}

/// A model setting's values by setting id, per harness: `{harness: {settingId: value}}`.
pub type ModelSettingsByHarness = BTreeMap<HarnessId, BTreeMap<String, String>>;

/// The explicit new-chat defaults. Fields this daemon doesn't know are ignored, so a stored value
/// with older fields still loads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelDefaults {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_harness: Option<HarnessId>,
    /// Each harness's default model.
    pub default_models: BTreeMap<HarnessId, String>,
    /// Each harness's default model settings.
    pub default_model_settings: ModelSettingsByHarness,
    /// The access new chats start with; absent, the last one picked (`LastUsedModel::runtime_mode`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<RuntimeMode>,
}

/// A starred model: its harness and its catalog id (`AgentModel.id`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteModel {
    pub harness: HarnessId,
    pub model: String,
}

/// A model a session falls back to, with the model settings it runs with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FallbackModel {
    pub harness: HarnessId,
    pub model: String,
    /// At most 20 settings, as in `sessions.create`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_settings: BTreeMap<String, String>,
}

/// What the composer last picked: the harness and model, and each harness's model settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct LastUsedModel {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub settings_by_harness: ModelSettingsByHarness,
    /// The access the composer last picked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<RuntimeMode>,
}

/// A project's notification preferences. Times are milliseconds since the Unix epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotificationPreference {
    /// Categories the user turned off.
    pub disabled: Vec<NotificationCategory>,
    /// Absent while notifications are on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<Mute>,
    /// When the user last unmuted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_at: Option<u64>,
    /// When each category was turned back on.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub enabled_after: BTreeMap<NotificationCategory, u64>,
}

/// How long a project's notifications stay muted: `"forever"` or `{"until": <ms>}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Mute {
    Forever,
    Until(u64),
    #[serde(other)]
    Unknown,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum NotificationCategory {
    PullRequests,
    Issues,
    AgentFinished,
    AgentInput,
    AutomationFinished,
    Reminders,
    #[serde(other)]
    Unknown,
}

/// A place notifications come from: a repository or a local folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NotificationSource {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub kind: NotificationSourceKind,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NotificationSourceKind {
    Repository,
    Local,
    #[serde(other)]
    Unknown,
}

/// What the inbox shows: the rail's projects, the sidebar's project and the saved filters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxScope {
    pub projects: Vec<String>,
    pub project: String,
    pub filters: InboxFilters,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxFilters {
    pub assigned_to_me: bool,
    pub hidden_projects: Vec<String>,
    pub hidden_kinds: Vec<WorkItemKind>,
    pub time: InboxTime,
    pub status: InboxStatusFilter,
}

/// How far back the inbox looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum InboxTime {
    #[serde(rename = "all")]
    All,
    #[serde(rename = "today")]
    Today,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
    #[serde(other, rename = "unknown")]
    Unknown,
}

/// The states the inbox shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InboxStatusFilter {
    pub open: bool,
    pub draft: bool,
    pub closed: bool,
    pub merged: bool,
}

/// Battery floors for jobs on this machine: `stop` must not exceed `start`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct JobsBatteryPolicy {
    /// Minimum battery percentage (0-100) to admit a job when unplugged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<u8>,
    /// Battery percentage (0-100) below which running jobs are stopped when unplugged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<u8>,
}

/// Subscription rotation is opt-in independently for each credential family.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct AutoRotate {
    pub claude: bool,
    pub codex: bool,
    pub opencode: bool,
    pub antigravity: bool,
}

impl AutoRotate {
    pub fn enabled(&self, provider: crate::accounts::AccountProvider) -> bool {
        match provider {
            crate::accounts::AccountProvider::Claude => self.claude,
            crate::accounts::AccountProvider::Codex => self.codex,
            crate::accounts::AccountProvider::Opencode => self.opencode,
            crate::accounts::AccountProvider::Antigravity => self.antigravity,
            crate::accounts::AccountProvider::Unknown => false,
        }
    }
}

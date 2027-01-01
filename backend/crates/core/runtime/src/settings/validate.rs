use std::collections::{BTreeMap, BTreeSet};

use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::HarnessId;
use minicode_protocol::plugins::{
    EnabledPlugin, PLUGIN_ID_BYTES, is_manifest_digest, is_plugin_id,
};
use minicode_protocol::sessions::{RuntimeMode, WorkItemKind};
use minicode_protocol::settings::{
    FollowUpBehavior, InboxTime, MachineUpdateMode, ModelSettingsByHarness, Mute,
    NotificationCategory, NotificationSourceKind, SettingChange, SettingKey,
};

const MODEL_SETTINGS: u64 = 20;
const MODEL_SETTING_KEY_CHARS: usize = 64;
const MODEL_SETTING_CHARS: u64 = 128;

const AUTO_ARCHIVE_DAYS: u64 = 3650;

const FALLBACK_MODELS: u64 = 5;

const JOBS_SLOTS_MAX: u64 = 16;

const AGENTS_REMOTE_LIMIT_MAX: u64 = 8;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownIds {
    pub harnesses: BTreeSet<HarnessId>,
}

impl KnownIds {
    fn harness_names(&self) -> String {
        listed(self.harnesses.iter().map(HarnessId::as_str))
    }
}

fn listed<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.collect();
    match names.split_last() {
        None => String::new(),
        Some((last, [])) => (*last).to_owned(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
    }
}
const CATEGORIES: &str = "pullRequests, issues, agentFinished, agentInput or reminders";

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Unknown {
    pub path: String,
    pub problem: String,
}

pub(super) fn set_refusal(key: SettingKey) -> Option<BackendError> {
    if key == SettingKey::PluginsSettings {
        return Some(
            BackendError::new(
                ErrorCode::BadRequest,
                "plugins.settings is changed with plugins.settings.set",
            )
            .with_reason("use_plugins_settings_set"),
        );
    }
    if matches!(
        key,
        SettingKey::AccountsAutoRotate | SettingKey::AccountsRotationExcluded
    ) {
        return Some(
            BackendError::new(
                ErrorCode::BadRequest,
                "rotation controls are changed with accounts.rotation.set",
            )
            .with_reason("use_rotation_set"),
        );
    }
    (key == SettingKey::ProvidersDataFolders).then(|| {
        BackendError::new(
            ErrorCode::BadRequest,
            "providers.dataFolders is changed with providers.setDataFolder",
        )
        .with_reason("use_set_data_folder")
    })
}

pub(super) fn first_unknown(change: &SettingChange, known_ids: &KnownIds) -> Option<Unknown> {
    match change {
        SettingChange::WorktreesBranchNamingMode(_)
        | SettingChange::WorktreesBranchPrefix(_)
        | SettingChange::WorktreesBranchInstructions(_)
        | SettingChange::WorktreesInactiveDays(_)
        | SettingChange::WorktreesSettledDays(_)
        | SettingChange::WorktreesKeepLocalChanges(_)
        | SettingChange::WorktreesDeleteWithSession(_)
        | SettingChange::WorktreesDeleteMerged(_)
        | SettingChange::WorktreesDeleteUnchanged(_)
        | SettingChange::WorktreesKeepUnpushed(_) => {
            super::worktrees::invalid(change).map(|problem| Unknown {
                path: String::new(),
                problem: problem.to_owned(),
            })
        }
        SettingChange::ProvidersBinaryPaths(paths) | SettingChange::ProvidersDataFolders(paths) => {
            harness_keys(known_ids, "", paths)
        }
        SettingChange::SessionsFollowUpBehavior(behavior) => {
            known(*behavior == FollowUpBehavior::Unknown, "", "steer or queue")
        }
        SettingChange::MachinesUpdateMode(mode) => {
            known(*mode == MachineUpdateMode::Unknown, "", "manual or auto")
        }
        SettingChange::ModelsDefaults(defaults) => defaults
            .default_harness
            .and_then(|id| harness(known_ids, "defaultHarness", id))
            .or_else(|| harness_keys(known_ids, "defaultModels", &defaults.default_models))
            .or_else(|| {
                harness_keys(
                    known_ids,
                    "defaultModelSettings",
                    &defaults.default_model_settings,
                )
            })
            .or_else(|| runtime_mode("runtimeMode", defaults.runtime_mode)),
        SettingChange::ModelsLastUsed(last) => last
            .harness
            .and_then(|id| harness(known_ids, "harness", id))
            .or_else(|| harness_keys(known_ids, "settingsByHarness", &last.settings_by_harness))
            .or_else(|| runtime_mode("runtimeMode", last.runtime_mode)),
        SettingChange::ModelsFavorites(favorites) => {
            favorites.iter().enumerate().find_map(|(index, favorite)| {
                harness_model(known_ids, index, favorite.harness, &favorite.model)
            })
        }
        SettingChange::ModelsFallbacks(fallbacks) => {
            fallbacks.iter().enumerate().find_map(|(index, fallback)| {
                harness_model(known_ids, index, fallback.harness, &fallback.model)
            })
        }
        SettingChange::ModelsPickerHidden(hidden) => hidden
            .iter()
            .enumerate()
            .find_map(|(index, id)| harness(known_ids, &item("", index), *id)),
        SettingChange::NotificationsProjects(projects) => {
            projects.iter().find_map(|(project, preference)| {
                preference
                    .disabled
                    .iter()
                    .enumerate()
                    .find_map(|(index, category)| {
                        known(
                            *category == NotificationCategory::Unknown,
                            &item(&field(project, "disabled"), index),
                            CATEGORIES,
                        )
                    })
                    .or_else(|| {
                        known(
                            preference.muted == Some(Mute::Unknown),
                            &field(project, "muted"),
                            "forever or until",
                        )
                    })
                    .or_else(|| {
                        let keys = preference.enabled_after.keys();
                        known(
                            keys.into_iter()
                                .any(|key| *key == NotificationCategory::Unknown),
                            &field(project, "enabledAfter"),
                            &format!("keys among {CATEGORIES}"),
                        )
                    })
            })
        }
        SettingChange::NotificationsCatalog(sources) => {
            sources.iter().enumerate().find_map(|(index, source)| {
                known(
                    source.kind == NotificationSourceKind::Unknown,
                    &field(&item("", index), "kind"),
                    "repository or local",
                )
            })
        }
        SettingChange::InboxScope(scope) => scope.as_ref().and_then(|scope| {
            let filters = &scope.filters;
            filters
                .hidden_kinds
                .iter()
                .enumerate()
                .find_map(|(index, kind)| {
                    known(
                        *kind == WorkItemKind::Unknown,
                        &item("filters.hiddenKinds", index),
                        "issue or pr",
                    )
                })
                .or_else(|| {
                    known(
                        filters.time == InboxTime::Unknown,
                        "filters.time",
                        "all, today, 7d or 30d",
                    )
                })
        }),
        SettingChange::SessionsAutoArchiveDaysMinicode(days)
        | SettingChange::SessionsAutoArchiveDaysMinibot(days) => {
            known(*days == Some(0), "", "1 or more, or null for off")
        }
        SettingChange::PluginsEnabled(enabled) => invalid_enabled_plugin(enabled),
        SettingChange::JobsBattery(battery) => known(
            battery.start.is_some_and(|floor| floor > 100),
            "start",
            "0 to 100",
        )
        .or_else(|| {
            known(
                battery.stop.is_some_and(|floor| floor > 100),
                "stop",
                "0 to 100",
            )
        })
        .or_else(|| {
            known(
                matches!((battery.start, battery.stop), (Some(start), Some(stop)) if stop > start),
                "stop",
                "less than or equal to start",
            )
        }),
        SettingChange::AgentsRemoteLimit(limit) => known(*limit == 0, "", "1 to 8"),
        SettingChange::JobsSlots(_)
        | SettingChange::JobsAcceptRemote(_)
        | SettingChange::AgentsAcceptRemote(_)
        | SettingChange::SimulatorsAcceptRemote(_)
        | SettingChange::ConnectionsAllowLocal(_)
        | SettingChange::SessionsIdleCompaction(_)
        | SettingChange::SessionsAutoResumeAtReset(_)
        | SettingChange::ProvidersClaudeHooks(_)
        | SettingChange::NotificationsPush(_)
        | SettingChange::AccountsAutoRotate(_)
        | SettingChange::AccountsRotationExcluded(_)
        | SettingChange::AccountsLabels(_)
        | SettingChange::AccountsManageCredentials(_)
        | SettingChange::AgentsDisableBuiltinSubagents(_)
        | SettingChange::PluginsSettings(_) => None,
    }
}

pub(super) fn limit_over(change: &SettingChange) -> Option<(LimitExceeded, &'static str)> {
    if let Some(limit) = super::worktrees::limit(change) {
        return Some(limit);
    }
    match change {
        SettingChange::SessionsAutoArchiveDaysMinicode(Some(days))
        | SettingChange::SessionsAutoArchiveDaysMinibot(Some(days)) => {
            (u64::from(*days) > AUTO_ARCHIVE_DAYS).then(|| {
                let limit = LimitExceeded {
                    name: "auto_archive_days",
                    limit: AUTO_ARCHIVE_DAYS,
                    actual: u64::from(*days),
                };
                (limit, "days")
            })
        }
        SettingChange::ModelsFallbacks(fallbacks) => {
            let count = fallbacks.len() as u64;
            (count > FALLBACK_MODELS).then(|| {
                let limit = LimitExceeded {
                    name: "models_fallbacks",
                    limit: FALLBACK_MODELS,
                    actual: count,
                };
                (limit, "fallback models")
            })
        }
        SettingChange::JobsSlots(Some(slots)) => {
            let count = u64::from(*slots);
            (count > JOBS_SLOTS_MAX).then(|| {
                let limit = LimitExceeded {
                    name: "jobs_slots",
                    limit: JOBS_SLOTS_MAX,
                    actual: count,
                };
                (limit, "job slots")
            })
        }
        SettingChange::AgentsRemoteLimit(limit) => {
            let count = u64::from(*limit);
            (count > AGENTS_REMOTE_LIMIT_MAX).then(|| {
                let limit = LimitExceeded {
                    name: "agents_remote_limit",
                    limit: AGENTS_REMOTE_LIMIT_MAX,
                    actual: count,
                };
                (limit, "remote agents")
            })
        }
        _ => None,
    }
}

fn invalid_enabled_plugin(enabled: &[EnabledPlugin]) -> Option<Unknown> {
    enabled.iter().enumerate().find_map(|(index, plugin)| {
        known(
            !is_plugin_id(&plugin.id),
            &field(&item("", index), "id"),
            &format!("1 to {PLUGIN_ID_BYTES} of a-z, 0-9 and '-', starting with a letter or digit"),
        )
        .or_else(|| {
            known(
                !is_manifest_digest(&plugin.digest),
                &field(&item("", index), "digest"),
                "64 lowercase hex digits, the SHA-256 of the plugin's manifest",
            )
        })
        .or_else(|| {
            known(
                enabled[..index]
                    .iter()
                    .any(|earlier| earlier.id == plugin.id),
                &field(&item("", index), "id"),
                "an id not listed before",
            )
        })
    })
}

fn runtime_mode(path: &str, mode: Option<RuntimeMode>) -> Option<Unknown> {
    known(
        mode == Some(RuntimeMode::Unknown),
        path,
        "supervised, auto-accept-edits, auto or full-access",
    )
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum BadModelSettings {
    Invalid(Unknown),
    Limit { path: String, limit: LimitExceeded },
}

pub(super) fn first_bad_model_settings(change: &SettingChange) -> Option<BadModelSettings> {
    match change {
        SettingChange::ModelsDefaults(defaults) => {
            by_harness("defaultModelSettings", &defaults.default_model_settings)
        }
        SettingChange::ModelsLastUsed(last) => {
            by_harness("settingsByHarness", &last.settings_by_harness)
        }
        SettingChange::ModelsFallbacks(fallbacks) => {
            fallbacks.iter().enumerate().find_map(|(index, fallback)| {
                bounded(
                    field(&item("", index), "modelSettings"),
                    &fallback.model_settings,
                )
            })
        }
        _ => None,
    }
}

fn by_harness(path: &str, map: &ModelSettingsByHarness) -> Option<BadModelSettings> {
    map.iter()
        .find_map(|(id, settings)| bounded(field(path, id.as_str()), settings))
}

fn bounded(path: String, settings: &BTreeMap<String, String>) -> Option<BadModelSettings> {
    let limit = |name, limit, actual| BadModelSettings::Limit {
        path: path.clone(),
        limit: LimitExceeded {
            name,
            limit,
            actual,
        },
    };
    let count = settings.len() as u64;
    if count > MODEL_SETTINGS {
        return Some(limit("model_settings", MODEL_SETTINGS, count));
    }
    settings.iter().find_map(|(key, value)| {
        let mut letters = key.chars();
        let valid_key = letters
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
            && letters.all(|rest| rest.is_ascii_alphanumeric())
            && key.len() <= MODEL_SETTING_KEY_CHARS;
        let invalid = |problem: String| {
            BadModelSettings::Invalid(Unknown {
                path: path.clone(),
                problem,
            })
        };
        if !valid_key {
            return Some(invalid(format!(
                "model setting {key:?} is not a letter followed by at most 63 letters or digits"
            )));
        }
        if value.contains('\0') {
            return Some(invalid(format!(
                "model setting {key} holds a NUL character"
            )));
        }
        let chars = value.chars().count() as u64;
        (chars > MODEL_SETTING_CHARS)
            .then(|| limit("model_setting_chars", MODEL_SETTING_CHARS, chars))
    })
}

fn known(unknown: bool, path: &str, expected: &str) -> Option<Unknown> {
    unknown.then(|| Unknown {
        path: path.to_owned(),
        problem: format!("expected {expected}"),
    })
}

fn harness_model(ids: &KnownIds, index: usize, id: HarnessId, model: &str) -> Option<Unknown> {
    harness(ids, &field(&item("", index), "harness"), id).or_else(|| {
        known(
            model.trim().is_empty(),
            &field(&item("", index), "model"),
            "a model id",
        )
    })
}

fn harness(ids: &KnownIds, path: &str, id: HarnessId) -> Option<Unknown> {
    known(!ids.harnesses.contains(&id), path, &ids.harness_names())
}

fn harness_keys<V>(ids: &KnownIds, path: &str, map: &BTreeMap<HarnessId, V>) -> Option<Unknown> {
    known(
        map.keys().any(|id| !ids.harnesses.contains(id)),
        path,
        &format!("keys among {}", ids.harness_names()),
    )
}

fn field(path: &str, name: &str) -> String {
    if path.is_empty() {
        name.to_owned()
    } else {
        format!("{path}.{name}")
    }
}

fn item(path: &str, index: usize) -> String {
    format!("{path}[{index}]")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use minicode_protocol::settings::SettingKey;

    fn known() -> KnownIds {
        KnownIds {
            harnesses: ["claude", "codex", "opencode", "pi", "antigravity"]
                .into_iter()
                .map(HarnessId::new)
                .collect(),
        }
    }

    fn unknown_in(key: SettingKey, value: serde_json::Value) -> Option<Unknown> {
        first_unknown(&SettingChange::decode(key, value).unwrap(), &known())
    }

    #[test]
    fn an_enabled_plugin_needs_its_id_grammar_a_digest_and_no_repeat() {
        let digest = "0a".repeat(32);
        assert_eq!(
            unknown_in(
                SettingKey::PluginsEnabled,
                json!([{ "id": "git-status", "digest": digest }, { "id": "other", "digest": digest }]),
            ),
            None
        );
        for (value, path) in [
            (json!([{ "id": "Git", "digest": digest }]), "[0].id"),
            (
                json!([{ "id": "a".repeat(25), "digest": digest }]),
                "[0].id",
            ),
            (
                json!([{ "id": "git", "digest": "0A".repeat(32) }]),
                "[0].digest",
            ),
            (
                json!([{ "id": "git", "digest": "0a".repeat(31) }]),
                "[0].digest",
            ),
            (
                json!([{ "id": "git", "digest": digest }, { "id": "git", "digest": digest }]),
                "[1].id",
            ),
        ] {
            let found = unknown_in(SettingKey::PluginsEnabled, value.clone()).unwrap();
            assert_eq!(found.path, path, "{value}");
        }
    }

    #[test]
    fn an_unknown_harness_key_is_found() {
        let found = unknown_in(
            SettingKey::ProvidersBinaryPaths,
            json!({ "claude": "/x/claude", "cursor": "/x/cursor" }),
        )
        .unwrap();
        assert_eq!(found.path, "");
        assert_eq!(
            found.problem,
            "expected keys among antigravity, claude, codex, opencode or pi"
        );
    }

    #[test]
    fn nested_unknown_values_are_found_with_their_path() {
        let cases = [
            (
                SettingKey::ModelsDefaults,
                json!({ "defaultHarness": "grok" }),
                "defaultHarness",
            ),
            (
                SettingKey::ModelsDefaults,
                json!({ "defaultModelSettings": { "grok": {} } }),
                "defaultModelSettings",
            ),
            (
                SettingKey::ModelsLastUsed,
                json!({ "harness": "grok" }),
                "harness",
            ),
            (
                SettingKey::ModelsLastUsed,
                json!({ "settingsByHarness": { "grok": {} } }),
                "settingsByHarness",
            ),
            (
                SettingKey::ModelsDefaults,
                json!({ "runtimeMode": "yolo" }),
                "runtimeMode",
            ),
            (
                SettingKey::ModelsLastUsed,
                json!({ "runtimeMode": "yolo" }),
                "runtimeMode",
            ),
            (SettingKey::ModelsPickerHidden, json!(["pi", "fx"]), "[1]"),
            (
                SettingKey::ModelsFavorites,
                json!([{ "harness": "pi", "model": "pi:a" }, { "harness": "fx", "model": "m" }]),
                "[1].harness",
            ),
            (
                SettingKey::ModelsFavorites,
                json!([{ "harness": "pi", "model": " " }]),
                "[0].model",
            ),
            (
                SettingKey::ModelsDefaults,
                json!({ "defaultModels": { "omp": "m" } }),
                "defaultModels",
            ),
            (SettingKey::SessionsFollowUpBehavior, json!("interrupt"), ""),
            (SettingKey::MachinesUpdateMode, json!("always"), ""),
            (
                SettingKey::NotificationsProjects,
                json!({ "p1": { "disabled": ["issues", "digest"] } }),
                "p1.disabled[1]",
            ),
            (
                SettingKey::NotificationsProjects,
                json!({ "p1": { "disabled": [], "enabledAfter": { "digest": 1 } } }),
                "p1.enabledAfter",
            ),
            (
                SettingKey::NotificationsCatalog,
                json!([{ "id": "a", "name": "a", "detail": "", "kind": "github", "paths": [] }]),
                "[0].kind",
            ),
            (
                SettingKey::InboxScope,
                json!({ "projects": [], "project": "", "filters": {
                    "assignedToMe": false, "hiddenProjects": [],
                    "hiddenKinds": ["epic"], "time": "all",
                    "status": { "open": true, "draft": true, "closed": false, "merged": false } } }),
                "filters.hiddenKinds[0]",
            ),
            (
                SettingKey::InboxScope,
                json!({ "projects": [], "project": "", "filters": {
                    "assignedToMe": false, "hiddenProjects": [],
                    "hiddenKinds": [], "time": "90d",
                    "status": { "open": true, "draft": true, "closed": false, "merged": false } } }),
                "filters.time",
            ),
        ];
        for (key, value, path) in cases {
            let found = unknown_in(key, value.clone())
                .unwrap_or_else(|| panic!("{} {value} passed", key.as_str()));
            assert_eq!(found.path, path, "{} {value}", key.as_str());
        }
    }

    #[test]
    fn known_values_pass() {
        let defaults = minicode_protocol::settings::Settings::default();
        for key in SettingKey::ALL {
            assert_eq!(
                first_unknown(&defaults.get(*key), &known()),
                None,
                "{}",
                key.as_str()
            );
        }
    }

    fn bad(key: SettingKey, value: serde_json::Value) -> Option<BadModelSettings> {
        first_bad_model_settings(&SettingChange::decode(key, value).unwrap())
    }

    fn limit(path: &str, name: &'static str, limit: u64, actual: u64) -> BadModelSettings {
        BadModelSettings::Limit {
            path: path.to_owned(),
            limit: LimitExceeded {
                name,
                limit,
                actual,
            },
        }
    }

    #[test]
    fn model_settings_maps_are_capped() {
        let many: serde_json::Map<String, serde_json::Value> =
            (0..21).map(|n| (format!("s{n}"), json!("v"))).collect();
        let twenty: serde_json::Map<String, serde_json::Value> =
            many.clone().into_iter().take(20).collect();
        assert_eq!(
            bad(
                SettingKey::ModelsDefaults,
                json!({ "defaultModelSettings": { "claude": many } })
            ),
            Some(limit(
                "defaultModelSettings.claude",
                "model_settings",
                20,
                21
            ))
        );
        assert_eq!(
            bad(
                SettingKey::ModelsLastUsed,
                json!({ "settingsByHarness": { "codex": { "effort": "x".repeat(129) } } })
            ),
            Some(limit(
                "settingsByHarness.codex",
                "model_setting_chars",
                128,
                129
            ))
        );
        let refused = |value| match bad(SettingKey::ModelsDefaults, value) {
            Some(BadModelSettings::Invalid(unknown)) => unknown.path,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            refused(json!({ "defaultModelSettings": { "pi": { "1effort": "x" } } })),
            "defaultModelSettings.pi"
        );
        assert_eq!(
            refused(json!({ "defaultModelSettings": { "pi": { "effort": "a\0b" } } })),
            "defaultModelSettings.pi"
        );
        let key = format!("k{}", "a".repeat(64));
        assert_eq!(
            refused(json!({ "defaultModelSettings": { "pi": { key: "x" } } })),
            "defaultModelSettings.pi"
        );
        assert_eq!(
            bad(
                SettingKey::ModelsDefaults,
                json!({ "defaultModelSettings": { "claude": twenty, "pi": { "effort": "x".repeat(128) } } })
            ),
            None
        );
    }

    #[test]
    fn jobs_settings_reject_invalid_floors_and_excess_slots() {
        assert_eq!(
            unknown_in(SettingKey::JobsBattery, json!({ "start": 30, "stop": 20 })),
            None
        );
        assert_eq!(
            unknown_in(SettingKey::JobsBattery, json!({ "start": 30, "stop": 30 })),
            None
        );
        assert_eq!(
            unknown_in(SettingKey::JobsBattery, json!({ "start": 20, "stop": 30 }))
                .unwrap()
                .path,
            "stop"
        );
        assert_eq!(
            unknown_in(SettingKey::JobsBattery, json!({ "start": 101 }))
                .unwrap()
                .path,
            "start"
        );
        assert_eq!(limit_over(&SettingChange::JobsSlots(Some(16))), None);
        assert_eq!(
            limit_over(&SettingChange::JobsSlots(Some(17))),
            Some((
                LimitExceeded {
                    name: "jobs_slots",
                    limit: 16,
                    actual: 17,
                },
                "job slots"
            ))
        );
        assert_eq!(unknown_in(SettingKey::AgentsRemoteLimit, json!(1)), None);
        assert_eq!(
            unknown_in(SettingKey::AgentsRemoteLimit, json!(0))
                .unwrap()
                .path,
            ""
        );
        assert_eq!(limit_over(&SettingChange::AgentsRemoteLimit(8)), None);
        assert_eq!(
            limit_over(&SettingChange::AgentsRemoteLimit(9)),
            Some((
                LimitExceeded {
                    name: "agents_remote_limit",
                    limit: 8,
                    actual: 9,
                },
                "remote agents"
            ))
        );
    }
}

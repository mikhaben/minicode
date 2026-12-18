use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value};

use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::plugins::{
    PLUGIN_ID_BYTES, PLUGIN_TEXT_SETTING_CHARS, PluginSetting, PluginSettingControl,
    PluginSettingValue, PluginsSettingsSetParams, is_plugin_id,
};
use minicode_protocol::settings::SettingKey;
use minicode_runtime::settings::SettingsService;

use crate::discovery::read_plugin;

type Values = BTreeMap<String, PluginSettingValue>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Unfit {
    Expected(String),
    TooLong(LimitExceeded),
}

pub(crate) fn listed<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    names.into_iter().collect::<Vec<_>>().join(", ")
}

pub(crate) fn put(
    control: &mut PluginSettingControl,
    given: &PluginSettingValue,
) -> Result<(), Unfit> {
    match (control, given) {
        (PluginSettingControl::Toggle { value, .. }, PluginSettingValue::Toggle(given)) => {
            *value = *given;
        }
        (PluginSettingControl::Toggle { .. }, _) => {
            return Err(Unfit::Expected("true or false".to_owned()));
        }
        (PluginSettingControl::Select { options, value, .. }, given) => match given {
            PluginSettingValue::Text(given)
                if options.iter().any(|option| option.value == *given) =>
            {
                value.clone_from(given);
            }
            _ => {
                return Err(Unfit::Expected(format!(
                    "one of {}",
                    listed(options.iter().map(|option| option.value.as_str()))
                )));
            }
        },
        (PluginSettingControl::Text { value, .. }, PluginSettingValue::Text(given)) => {
            let chars = given.chars().count();
            if chars > PLUGIN_TEXT_SETTING_CHARS {
                return Err(Unfit::TooLong(LimitExceeded {
                    name: "plugin_text_setting_chars",
                    limit: PLUGIN_TEXT_SETTING_CHARS as u64,
                    actual: chars as u64,
                }));
            }
            if given.chars().any(char::is_control) {
                return Err(Unfit::Expected("one line of text".to_owned()));
            }
            value.clone_from(given);
        }
        (PluginSettingControl::Text { .. }, _) => {
            return Err(Unfit::Expected("text".to_owned()));
        }
        (PluginSettingControl::Unknown, _) => {
            return Err(Unfit::Expected("a kind this daemon knows".to_owned()));
        }
    }
    Ok(())
}

pub(crate) fn with_stored(
    mut settings: Vec<PluginSetting>,
    stored: Option<&Values>,
) -> Vec<PluginSetting> {
    for setting in &mut settings {
        if let Some(value) = stored.and_then(|stored| stored.get(&setting.id)) {
            let _ = put(&mut setting.control, value);
        }
    }
    settings
}

pub(crate) fn stdin_values(settings: &[PluginSetting]) -> Map<String, Value> {
    settings
        .iter()
        .filter_map(|setting| {
            let value = match &setting.control {
                PluginSettingControl::Toggle { value, .. } => Value::from(*value),
                PluginSettingControl::Select { value, .. }
                | PluginSettingControl::Text { value, .. } => Value::from(value.as_str()),
                PluginSettingControl::Unknown => return None,
            };
            Some((setting.id.clone(), value))
        })
        .collect()
}

fn at(path: &str) -> String {
    format!(
        "setting {} at value.{path}:",
        SettingKey::PluginsSettings.as_str()
    )
}

fn refused(path: &str, problem: &str) -> BackendError {
    BackendError::new(ErrorCode::BadRequest, format!("{} {problem}", at(path)))
}

pub(crate) fn declared(
    folder: &Path,
    edit: &PluginsSettingsSetParams,
) -> Result<PluginSetting, BackendError> {
    let plugin = &edit.plugin_id;
    if !is_plugin_id(plugin) {
        return Err(refused(
            plugin,
            &format!(
                "expected a plugin id, 1 to {PLUGIN_ID_BYTES} of a-z, 0-9 and '-', starting \
                 with a letter or digit"
            ),
        ));
    }
    read_plugin(&folder.join(plugin), plugin)
        .manifest
        .map_err(|problem| refused(plugin, &problem))?
        .settings
        .into_iter()
        .find(|setting| setting.id == edit.setting_id)
        .ok_or_else(|| {
            refused(
                &format!("{plugin}.{}", edit.setting_id),
                "the plugin declares no setting of that id",
            )
        })
}

fn check_value(
    mut declared: PluginSetting,
    edit: &PluginsSettingsSetParams,
) -> Result<(), BackendError> {
    let Some(value) = &edit.value else {
        return Ok(());
    };
    let path = format!("{}.{}", edit.plugin_id, edit.setting_id);
    put(&mut declared.control, value).map_err(|unfit| match unfit {
        Unfit::Expected(expected) => refused(&path, &format!("expected {expected}")),
        Unfit::TooLong(limit) => {
            BackendError::limit(limit, &format!("{} the text is too long.", at(&path)))
        }
    })
}

pub(crate) async fn save_edit(
    settings: &SettingsService,
    edit: PluginsSettingsSetParams,
    read: impl FnOnce(&PluginsSettingsSetParams) -> Result<PluginSetting, BackendError> + Send + 'static,
) -> Result<(), BackendError> {
    let (declared, edit) =
        tokio::task::spawn_blocking(move || read(&edit).map(|declared| (declared, edit)))
            .await
            .map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("reading the plugin's manifest failed: {error}"),
                )
            })??;
    settings
        .edit_plugin_setting(edit, move |edit| check_value(declared, edit))
        .await
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use minicode_kernel::Clock;
    use minicode_platform::store::{ModuleSchema, Store};
    use minicode_protocol::plugins::{EnabledPlugin, PluginSettings};
    use minicode_protocol::settings::SettingChange;
    use minicode_runtime::settings::SCHEMA;
    use serde_json::json;

    use super::*;

    fn folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("git-status");
        std::fs::create_dir(&root).unwrap();
        let manifest = json!({ "schemaVersion": 1, "id": "git-status", "name": "Git status",
            "version": "1.0.0", "badges": [{ "key": "changes", "command": ["./changes.sh"] }],
            "settings": [
                { "id": "short", "kind": "toggle", "label": "Short counts", "default": true },
                { "id": "scope", "kind": "select", "label": "Count", "default": "all",
                  "options": [{ "value": "all", "label": "All changes" },
                      { "value": "staged", "label": "Staged only" }] },
                { "id": "prefix", "kind": "text", "label": "Prefix", "default": "" },
            ] });
        std::fs::write(root.join("minicode-plugin.json"), manifest.to_string()).unwrap();
        dir
    }

    fn settings(value: Value) -> PluginSettings {
        serde_json::from_value(value).unwrap()
    }

    fn check(plugin_id: &str, setting_id: &str, value: Value) -> Result<(), BackendError> {
        let dir = folder();
        let value = serde_json::from_value(value).unwrap();
        let edit = PluginsSettingsSetParams {
            plugin_id: plugin_id.to_owned(),
            setting_id: setting_id.to_owned(),
            value,
        };
        check_value(declared(dir.path(), &edit)?, &edit)
    }

    #[tokio::test]
    async fn a_stalled_manifest_read_holds_up_no_other_daemon_write() {
        const HANG_GUARD: Duration = Duration::from_secs(10);
        let data = tempfile::tempdir().unwrap();
        let schema = ModuleSchema {
            id: "settings",
            schema: SCHEMA,
            migrations: &[],
        };
        let store = Store::open(&data.path().join("host.db"), &[schema]).unwrap();
        let service = SettingsService::new(store, Clock::system(), Default::default());
        let plugins = folder();
        let root = plugins.path().to_owned();
        let (reading, entered) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let edit = PluginsSettingsSetParams {
            plugin_id: "git-status".to_owned(),
            setting_id: "scope".to_owned(),
            value: Some(PluginSettingValue::Text("staged".to_owned())),
        };
        let saving = tokio::spawn({
            let service = service.clone();
            async move {
                save_edit(&service, edit, move |edit| {
                    let _ = reading.send(());
                    let _ = released.recv();
                    declared(&root, edit)
                })
                .await
            }
        });
        entered.await.unwrap();
        let enabled = vec![EnabledPlugin {
            id: "git-status".to_owned(),
            digest: "0".repeat(64),
        }];
        tokio::time::timeout(
            HANG_GUARD,
            service.set(SettingChange::PluginsEnabled(enabled.clone())),
        )
        .await
        .expect("an unrelated write waits for the stalled manifest read")
        .unwrap();
        assert!(
            service
                .snapshot()
                .await
                .unwrap()
                .plugins_settings
                .is_empty()
        );
        release.send(()).unwrap();
        saving.await.unwrap().unwrap();
        let stored = service.snapshot().await.unwrap();
        assert_eq!(stored.plugins_enabled, enabled);
        assert_eq!(
            stored.plugins_settings,
            settings(json!({ "git-status": { "scope": "staged" } }))
        );
    }

    #[test]
    fn values_the_manifest_allows_are_accepted() {
        for (setting, value) in [
            ("short", json!(false)),
            ("scope", json!("staged")),
            ("prefix", json!("x".repeat(1_024))),
            ("prefix", Value::Null),
        ] {
            assert_eq!(check("git-status", setting, value), Ok(()));
        }
    }

    #[test]
    fn a_value_the_manifest_does_not_allow_is_refused_naming_its_path() {
        for (plugin, setting, value, path) in [
            (
                "git-status",
                "short",
                json!("yes"),
                "git-status.short: expected true or false",
            ),
            (
                "git-status",
                "scope",
                json!("unstaged"),
                "git-status.scope: expected one of all, staged",
            ),
            ("git-status", "scope", json!(true), "git-status.scope"),
            (
                "git-status",
                "prefix",
                json!(3),
                "git-status.prefix: expected text",
            ),
            ("git-status", "prefix", json!("a\nb"), "git-status.prefix"),
            ("git-status", "colour", json!("red"), "git-status.colour"),
            (
                "missing",
                "short",
                json!(true),
                "missing: minicode-plugin.json is missing",
            ),
            ("git-status", "removed", Value::Null, "git-status.removed"),
            (
                "../git-status",
                "short",
                json!(true),
                "../git-status: expected a plugin id",
            ),
        ] {
            let error = check(plugin, setting, value).unwrap_err();
            assert_eq!(error.code, ErrorCode::BadRequest, "{error:?}");
            assert!(
                error
                    .message
                    .starts_with(&format!("setting plugins.settings at value.{path}")),
                "{path} in {}",
                error.message
            );
        }
    }

    #[test]
    fn text_longer_than_a_macos_path_is_over_the_limit() {
        let error = check("git-status", "prefix", json!("x".repeat(1_025))).unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert!(
            error
                .message
                .ends_with("plugin_text_setting_chars=1024, asked for 1025"),
            "{}",
            error.message
        );
    }

    #[test]
    fn a_stored_value_that_no_longer_fits_reads_as_the_default() {
        let dir = folder();
        let declared = read_plugin(&dir.path().join("git-status"), "git-status")
            .manifest
            .unwrap()
            .settings;
        let values = |stored: Value| {
            let stored = settings(json!({ "git-status": stored }));
            Value::Object(stdin_values(&with_stored(
                declared.clone(),
                stored.get("git-status"),
            )))
        };
        let defaults = json!({ "short": true, "scope": "all", "prefix": "" });
        assert_eq!(values(json!({})), defaults);
        assert_eq!(
            values(json!({ "short": "no", "scope": "gone", "prefix": ["a"], "dropped": 1 })),
            defaults
        );
        assert_eq!(
            values(json!({ "short": false, "scope": "gone", "prefix": "git " })),
            json!({ "short": false, "scope": "all", "prefix": "git " })
        );
    }
}

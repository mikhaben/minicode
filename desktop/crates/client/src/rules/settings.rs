use std::collections::BTreeMap;

use minicode_protocol::settings::{SettingChange, SettingKey, Settings, SettingsState};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(rename = "notifications.enabled")]
    pub notifications_enabled: bool,
    #[serde(rename = "editor.formatOnSave")]
    pub editor_format_on_save: bool,
    #[serde(rename = "editor.autosave")]
    pub editor_autosave: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            notifications_enabled: false,
            editor_format_on_save: true,
            editor_autosave: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "key", content = "value")]
pub enum AppSettingChange {
    #[serde(rename = "notifications.enabled")]
    NotificationsEnabled(bool),
    #[serde(rename = "editor.formatOnSave")]
    EditorFormatOnSave(bool),
    #[serde(rename = "editor.autosave")]
    EditorAutosave(bool),
}

impl AppSettingChange {
    pub fn key(self) -> &'static str {
        match self {
            Self::NotificationsEnabled(_) => "notifications.enabled",
            Self::EditorFormatOnSave(_) => "editor.formatOnSave",
            Self::EditorAutosave(_) => "editor.autosave",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AnySettingChange {
    Daemon(SettingChange),
    App(AppSettingChange),
}

impl AnySettingChange {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Daemon(change) => change.key().as_str(),
            Self::App(change) => change.key(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct SettingValues {
    #[serde(flatten)]
    pub daemon: Settings,
    #[serde(flatten)]
    pub app: AppSettings,
}

impl SettingValues {
    pub fn apply(&mut self, change: &AnySettingChange) {
        match change {
            AnySettingChange::Daemon(change) => self.daemon.apply(change.clone()),
            AnySettingChange::App(change) => match *change {
                AppSettingChange::NotificationsEnabled(value) => {
                    self.app.notifications_enabled = value
                }
                AppSettingChange::EditorFormatOnSave(value) => {
                    self.app.editor_format_on_save = value
                }
                AppSettingChange::EditorAutosave(value) => self.app.editor_autosave = value,
            },
        }
    }
}

pub fn default_backend_settings() -> SettingValues {
    SettingValues::default()
}

pub const AUTO_ARCHIVE_DAYS: [u32; 3] = [1, 7, 30];

pub fn auto_archive_label(days: Option<u32>) -> String {
    match days {
        None => "Off".to_owned(),
        Some(1) => "1 day".to_owned(),
        Some(days) => format!("{days} days"),
    }
}

pub fn auto_archive_choices(current: Option<u32>) -> Vec<Option<u32>> {
    let mut days = AUTO_ARCHIVE_DAYS.to_vec();
    if let Some(current) = current
        && !days.contains(&current)
    {
        days.push(current);
        days.sort_unstable();
    }
    std::iter::once(None)
        .chain(days.into_iter().map(Some))
        .collect()
}

pub fn app_settings(value: &Value) -> AppSettings {
    let fallback = AppSettings::default();
    let flag = |key: &str, default: bool| {
        value
            .as_object()
            .and_then(|stored| stored.get(key))
            .and_then(Value::as_bool)
            .unwrap_or(default)
    };
    AppSettings {
        notifications_enabled: flag("notifications.enabled", fallback.notifications_enabled),
        editor_format_on_save: flag("editor.formatOnSave", fallback.editor_format_on_save),
        editor_autosave: flag("editor.autosave", fallback.editor_autosave),
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MachineSettings {
    pub confirmed: SettingValues,
    pub revisions: BTreeMap<SettingKey, u64>,
    pub pending: Vec<AnySettingChange>,
}

impl MachineSettings {
    pub fn accept(&mut self, change: SettingChange, revision: u64) {
        let key = change.key();
        if self
            .revisions
            .get(&key)
            .is_some_and(|seen| revision < *seen)
        {
            return;
        }
        self.revisions.insert(key, revision);
        self.confirmed.daemon.apply(change);
    }

    pub fn snapshot(&mut self, state: &SettingsState) {
        for key in SettingKey::ALL {
            self.accept(state.settings.get(*key), state.revision);
        }
    }

    pub fn accept_document(&mut self, value: &Value) {
        self.confirmed.app = app_settings(value);
    }

    pub fn edit(&mut self, change: AnySettingChange) {
        match self
            .pending
            .iter_mut()
            .find(|held| held.key() == change.key())
        {
            Some(held) => *held = change,
            None => self.pending.push(change),
        }
    }

    pub fn settle(&mut self, key: &str) {
        self.pending.retain(|held| held.key() != key);
    }

    pub fn values(&self) -> SettingValues {
        let mut values = self.confirmed.clone();
        for change in &self.pending {
            values.apply(change);
        }
        values
    }
}

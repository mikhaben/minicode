use std::time::Duration;

use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
use minicode_app_client::rules::notification_prefs::{
    self, MuteChange, Patch, Preferences, next_deadline, toggled_category, updated,
};
use minicode_app_client::rules::notification_projects::{
    known_project, known_selection, remembered,
};
use minicode_connection::minicode_protocol::settings::{
    NotificationCategory, NotificationPreference, NotificationSource, SettingChange,
};

use minicode_notifications::projects::ProjectRule;

use crate::machine::Machine;
use minicode_app_core::machine_settings::Data;
use crate::usage_limit::unix_ms;

pub fn now() -> u64 {
    u64::try_from(unix_ms()).unwrap_or(0)
}

pub struct ProjectNotifications {
    data: Entity<Data>,
    preferences: Preferences,
    catalog: Vec<NotificationSource>,
    loaded: bool,
    error: Option<String>,
    _deadline: Option<Task<()>>,
    _data: Subscription,
}

struct Current(Entity<ProjectNotifications>);

impl Global for Current {}

pub fn install(machine: Machine, cx: &mut App) -> Entity<ProjectNotifications> {
    let store = cx.new(|cx| ProjectNotifications::new(machine, cx));
    cx.set_global(Current(store.clone()));
    store
}

pub fn of(cx: &App) -> Option<Entity<ProjectNotifications>> {
    cx.try_global::<Current>().map(|current| current.0.clone())
}

impl ProjectNotifications {
    pub fn new(machine: Machine, cx: &mut Context<Self>) -> Self {
        let data = Data::shared(machine, cx);
        let observed = cx.observe(&data, |store: &mut Self, _, cx| {
            store.follow_data(cx);
        });
        let mut store = Self {
            data,
            preferences: Preferences::new(),
            catalog: Vec::new(),
            loaded: false,
            error: None,
            _deadline: None,
            _data: observed,
        };
        store.follow_data(cx);
        store
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn preferences(&self) -> &Preferences {
        &self.preferences
    }

    pub fn preference(&self, project_id: &str) -> Option<&NotificationPreference> {
        self.preferences.get(project_id)
    }

    pub fn catalog(&self) -> &[NotificationSource] {
        &self.catalog
    }

    pub fn project_for(&self, path: &str) -> Option<NotificationSource> {
        known_project(&self.catalog, path)
    }

    pub fn selection(&self, paths: &[String]) -> Vec<NotificationSource> {
        known_selection(&self.catalog, paths)
    }

    pub fn allows(
        &self,
        project_id: &str,
        category: NotificationCategory,
        occurred_at: i64,
    ) -> bool {
        ProjectRule::of(self.preferences.get(project_id), category).allows(occurred_at, unix_ms())
    }

    pub fn is_muted(&self, project_id: &str) -> bool {
        self.preferences
            .get(project_id)
            .is_some_and(|preference| notification_prefs::is_muted(preference, now()))
    }

    fn follow_data(&mut self, cx: &mut Context<Self>) {
        let data = self.data.read(cx);
        let values = data.values().daemon;
        self.preferences = values.notifications_projects;
        self.catalog = values.notifications_catalog;
        self.loaded = data.loaded;
        self.error = if matches!(
            data.error_key,
            Some("notifications.projects" | "notifications.catalog")
        ) {
            data.error.clone()
        } else {
            data.failures.get("Settings").cloned()
        };
        self.schedule(cx);
        cx.notify();
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        self._deadline = next_deadline(&self.preferences, now()).map(|deadline| {
            let wait = Duration::from_millis(deadline.saturating_sub(now()));
            cx.spawn(async move |store, cx| {
                cx.background_executor().timer(wait).await;
                let _ = store.update(cx, |store, cx| {
                    store.schedule(cx);
                    cx.notify();
                });
            })
        });
    }

    pub fn update(&mut self, project_ids: &[String], patch: &Patch, cx: &mut Context<Self>) {
        if project_ids.is_empty() || self.unloaded("notifications.projects", cx) {
            return;
        }
        let next = updated(&self.preferences, project_ids, patch, now());
        self.save(SettingChange::NotificationsProjects(next), cx);
    }

    pub fn mute(&mut self, project_ids: &[String], change: MuteChange, cx: &mut Context<Self>) {
        self.update(
            project_ids,
            &Patch {
                mute: Some(change),
                ..Patch::default()
            },
            cx,
        );
    }

    pub fn set_category(
        &mut self,
        project_id: &str,
        category: NotificationCategory,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let disabled = toggled_category(&self.preferences, project_id, category, enabled);
        self.update(
            &[project_id.to_owned()],
            &Patch {
                disabled: Some(disabled),
                ..Patch::default()
            },
            cx,
        );
    }

    pub fn remember(&mut self, projects: &[NotificationSource], cx: &mut Context<Self>) {
        if self.unloaded("notifications.catalog", cx) {
            return;
        }
        let Some(next) = remembered(&self.catalog, projects) else {
            return;
        };
        self.save(SettingChange::NotificationsCatalog(next), cx);
    }

    fn unloaded(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if !self.loaded {
            self.error = Some(format!(
                "The machine's {key} hasn't loaded yet, so it can't be changed."
            ));
            cx.notify();
        }
        !self.loaded
    }

    fn save(&mut self, change: SettingChange, cx: &mut Context<Self>) {
        self.data.update(cx, |data, cx| data.set(change, cx));
        self.follow_data(cx);
    }
}

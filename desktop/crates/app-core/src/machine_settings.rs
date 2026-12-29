use crate::machine::Machine;
use gpui::{App, AppContext, Context, Entity, EntityId, Global, Subscription, Task};
use minicode_app_client::rules::machine_status::PROTOCOL_MISMATCH_TEXT;
use minicode_app_client::rules::settings::{
    AnySettingChange, AppSettingChange, MachineSettings, SettingValues,
};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::backend::{
    ClientDocument, ClientDocumentKey, ClientDocumentTopic, ClientDocumentUpdate,
    ClientDocumentUpdateParams,
};
use minicode_connection::minicode_protocol::settings::{
    SettingChange, SettingKey, SettingsSet, SettingsSetParams, SettingsTopic, SettingsTopicParams,
};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

#[derive(Default)]
struct Shared(HashMap<(EntityId, minicode_connection::machines::MachineId), Entity<Data>>);

impl Global for Shared {}

fn refused_save(error: &CommandError) -> String {
    match error {
        CommandError::Server(refusal)
            if refusal.message.starts_with("settings.set params at key:") =>
        {
            PROTOCOL_MISMATCH_TEXT.backend.to_owned()
        }
        error => error.to_string(),
    }
}

enum Write {
    Daemon(SettingKey, serde_json::Value),
    App(&'static str, bool),
}

impl Write {
    fn key(&self) -> &'static str {
        match self {
            Self::Daemon(key, _) => key.as_str(),
            Self::App(key, _) => key,
        }
    }
}

pub fn online(machine: &Machine, cx: &App) -> bool {
    matches!(
        machine.status(cx),
        Some(minicode_connection::link::MachineStatus::Open { .. })
    )
}

pub struct Data {
    pub machine: Machine,
    pub settings: MachineSettings,
    pub loaded: bool,
    pub app_loaded: bool,
    pub failures: BTreeMap<&'static str, String>,
    pub pending: HashSet<&'static str>,
    pub error: Option<String>,
    pub error_key: Option<&'static str>,
    app_at: Option<i64>,
    writes: VecDeque<Write>,
    writing: bool,
    online: bool,
    feeds: Vec<Task<()>>,
    _status: Subscription,
}

impl Data {
    pub fn shared(machine: Machine, cx: &mut App) -> Entity<Self> {
        let key = (machine.machines.entity_id(), machine.id.clone());
        if let Some(data) = cx.default_global::<Shared>().0.get(&key) {
            return data.clone();
        }
        let data = cx.new(|cx| Self::new(machine, cx));
        cx.global_mut::<Shared>().0.insert(key, data.clone());
        data
    }

    pub fn new(machine: Machine, cx: &mut Context<Self>) -> Self {
        let online_now = online(&machine, cx);
        let status = cx.observe(&machine.machines, |data: &mut Self, _, cx| {
            let online_now = online(&data.machine, cx);
            let reconnect = online_now && !data.online;
            data.online = online_now;
            if reconnect {
                data.watch(cx);
            }
            cx.notify();
        });
        let mut data = Self {
            machine,
            settings: Default::default(),
            loaded: false,
            app_loaded: false,
            failures: BTreeMap::new(),
            pending: HashSet::new(),
            error: None,
            error_key: None,
            app_at: None,
            writes: VecDeque::new(),
            writing: false,
            online: online_now,
            feeds: Vec::new(),
            _status: status,
        };
        data.watch(cx);
        data
    }

    pub fn values(&self) -> SettingValues {
        self.settings.values()
    }

    pub fn refusal_of(&self, owns: impl Fn(&str) -> bool) -> Option<String> {
        self.error
            .clone()
            .filter(|_| self.error_key.is_some_and(owns))
    }

    pub fn disabled(&self, key: &str, cx: &gpui::App) -> bool {
        !online(&self.machine, cx)
            || if key.starts_with("editor.") || key == "notifications.enabled" {
                !self.app_loaded
            } else {
                !self.loaded
            }
    }

    pub fn watch(&mut self, cx: &mut Context<Self>) {
        self.feeds.clear();
        let feed = self
            .machine
            .subscribe::<SettingsTopic>(SettingsTopicParams {}, cx);
        self.feeds.push(cx.spawn(async move |data, cx| {
            let mut feed = match feed {
                Ok(feed) => feed,
                Err(error) => {
                    let _ = data.update(cx, |data, cx| {
                        data.failures.insert("Settings", error.to_string());
                        cx.notify();
                    });
                    return;
                }
            };
            while let Some(step) = feed.next().await {
                if data
                    .update(cx, |data, cx| {
                        match step {
                            Ok(
                                Step::Snapshot { data: state, .. }
                                | Step::Event { data: state, .. },
                            ) => {
                                data.settings.snapshot(&state);
                                data.loaded = true;
                                data.failures.remove("Settings");
                                for invalid in &state.invalid {
                                    data.failures.insert(
                                        "Settings",
                                        format!("{}: {}", invalid.key.as_str(), invalid.error),
                                    );
                                }
                            }
                            Err(error) => {
                                data.failures.insert("Settings", error.to_string());
                            }
                            Ok(_) => {
                                data.failures.insert(
                                    "Settings",
                                    "Settings updates ended. Retry to reconnect.".into(),
                                );
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
        let feed = self.machine.subscribe::<ClientDocumentTopic>(
            ClientDocumentKey {
                key: "settings".into(),
                app: None,
            },
            cx,
        );
        self.feeds.push(cx.spawn(async move |data, cx| {
            let mut feed = match feed {
                Ok(feed) => feed,
                Err(error) => {
                    let _ = data.update(cx, |data, cx| {
                        data.failures.insert("App settings", error.to_string());
                        cx.notify();
                    });
                    return;
                }
            };
            while let Some(step) = feed.next().await {
                if data
                    .update(cx, |data, cx| {
                        match step {
                            Ok(
                                Step::Snapshot { data: document, .. }
                                | Step::Event { data: document, .. },
                            ) => {
                                data.accept_document(document);
                                data.failures.remove("App settings");
                            }
                            Err(error) => {
                                data.failures.insert("App settings", error.to_string());
                            }
                            Ok(_) => {
                                data.failures.insert(
                                    "App settings",
                                    "App settings updates ended. Retry to reconnect.".into(),
                                );
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
        cx.notify();
    }

    fn accept_document(&mut self, document: ClientDocument) {
        if self.app_loaded && document.updated_at < self.app_at {
            return;
        }
        self.app_at = document.updated_at;
        self.settings.accept_document(&document.value);
        self.app_loaded = true;
    }

    fn refusal(&self, key: &str, cx: &gpui::App) -> Option<String> {
        if !online(&self.machine, cx) {
            Some(format!(
                "This machine is offline, so its {key} can't be changed."
            ))
        } else if self.disabled(key, cx) {
            Some(format!(
                "The machine's {key} hasn't loaded yet, so it can't be changed."
            ))
        } else {
            None
        }
    }

    fn refuse(&mut self, key: &'static str, cx: &mut Context<Self>) -> bool {
        let refusal = self.refusal(key, cx);
        let refused = refusal.is_some();
        if refused {
            self.error = refusal;
            self.error_key = Some(key);
            cx.notify();
        }
        refused
    }

    pub fn set(&mut self, change: SettingChange, cx: &mut Context<Self>) {
        let key = change.key();
        if self.refuse(key.as_str(), cx) {
            return;
        }
        let value = match change.value() {
            Ok(value) => value,
            Err(error) => {
                self.error = Some(error.to_string());
                self.error_key = Some(key.as_str());
                cx.notify();
                return;
            }
        };
        self.settings.edit(AnySettingChange::Daemon(change));
        self.queue(Write::Daemon(key, value), cx);
    }

    pub fn set_app(&mut self, change: AppSettingChange, cx: &mut Context<Self>) {
        let key = change.key();
        if self.refuse(key, cx) {
            return;
        }
        let value = match change {
            AppSettingChange::NotificationsEnabled(value)
            | AppSettingChange::EditorFormatOnSave(value)
            | AppSettingChange::EditorAutosave(value) => value,
        };
        self.settings.edit(AnySettingChange::App(change));
        self.queue(Write::App(key, value), cx);
    }

    fn queue(&mut self, write: Write, cx: &mut Context<Self>) {
        self.pending.insert(write.key());
        self.error = None;
        self.error_key = None;
        self.writes.push_back(write);
        self.save_next(cx);
        cx.notify();
    }

    fn save_next(&mut self, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        let Some(write) = self.writes.pop_front() else {
            return;
        };
        self.writing = true;
        let key = write.key();
        match write {
            Write::Daemon(setting, value) => {
                let request = self.machine.request::<SettingsSet>(
                    SettingsSetParams {
                        key: setting,
                        value,
                    },
                    cx,
                );
                cx.spawn(async move |data, cx| {
                    let result = request.await;
                    let _ = data.update(cx, |data, cx| {
                        match result {
                            Ok(saved) => data.settings.accept(saved.saved, saved.revision),
                            Err(error) => {
                                data.error = Some(refused_save(&error));
                                data.error_key = Some(key);
                            }
                        }
                        data.saved(key, cx);
                    });
                })
                .detach();
            }
            Write::App(entry, value) => {
                let request = self.machine.request::<ClientDocumentUpdate>(
                    ClientDocumentUpdateParams {
                        key: "settings".into(),
                        entry: entry.into(),
                        value: value.into(),
                        app: None,
                    },
                    cx,
                );
                cx.spawn(async move |data, cx| {
                    let result = request.await;
                    let _ = data.update(cx, |data, cx| {
                        match result {
                            Ok(document) => data.accept_document(document),
                            Err(error) => {
                                data.error = Some(error.to_string());
                                data.error_key = Some(key);
                            }
                        }
                        data.saved(key, cx);
                    });
                })
                .detach();
            }
        }
    }

    fn saved(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.writing = false;
        if !self.writes.iter().any(|write| write.key() == key) {
            self.settings.settle(key);
            self.pending.remove(key);
        }
        self.save_next(cx);
        cx.notify();
    }
}

pub fn observe<T: 'static>(data: &Entity<Data>, cx: &mut Context<T>) -> Subscription {
    cx.observe(data, |_, _, cx| cx.notify())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{MachineFixture as Fixture, until};
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn editing_one_app_setting_keeps_the_machines_other_entries_and_saves_the_daemon_key(
        cx: &mut TestAppContext,
    ) {
        let fixture = Fixture::new(cx);
        let page = cx.new(|cx| Data::new(fixture.machine.clone(), cx));
        until(cx, "machine settings arrive", |cx| {
            page.read(cx).loaded && page.read(cx).app_loaded
        });
        let before = page.read_with(cx, |page, _| page.values());
        page.update(cx, |page, cx| {
            page.set_app(
                AppSettingChange::NotificationsEnabled(!before.app.notifications_enabled),
                cx,
            )
        });
        until(cx, "app flag saved", |cx| {
            !page.read(cx).pending.contains("notifications.enabled")
        });
        page.read_with(cx, |page, _| {
            assert!(page.error.is_none(), "{:?}", page.error);
            assert_eq!(
                page.values().app.notifications_enabled,
                !before.app.notifications_enabled
            );
            assert_eq!(
                page.values().app.editor_format_on_save,
                before.app.editor_format_on_save
            );
            assert_eq!(
                page.values().app.editor_autosave,
                before.app.editor_autosave
            );
        });
        let calls = fixture.calls("client.document.update");
        assert_eq!(
            calls.last().expect("entry update")["params"]["entry"],
            "notifications.enabled"
        );
        page.update(cx, |page, cx| {
            page.set(
                SettingChange::SessionsIdleCompaction(!before.daemon.sessions_idle_compaction),
                cx,
            )
        });
        until(cx, "daemon flag saved", |cx| {
            !page.read(cx).pending.contains("sessions.idleCompaction")
        });
        page.read_with(cx, |page, _| {
            assert!(page.error.is_none(), "{:?}", page.error);
            assert_eq!(
                page.values().daemon.sessions_idle_compaction,
                !before.daemon.sessions_idle_compaction
            );
        });
    }

    #[gpui::test]
    fn overlapping_writes_save_in_order_and_an_unloaded_key_says_why(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let page = cx.new(|cx| Data::new(fixture.machine.clone(), cx));
        page.update(cx, |page, cx| {
            page.set(SettingChange::SessionsIdleCompaction(true), cx)
        });
        page.read_with(cx, |page, _| {
            let error = page.error.clone().unwrap_or_default();
            assert!(error.contains("hasn't loaded yet"), "{error:?}");
        });
        until(cx, "machine settings arrive", |cx| {
            page.read(cx).loaded && page.read(cx).app_loaded
        });
        let before = page.read_with(cx, |page, _| page.values());
        let app = before.app.notifications_enabled;
        let daemon = before.daemon.sessions_idle_compaction;
        page.update(cx, |page, cx| {
            page.set_app(AppSettingChange::NotificationsEnabled(!app), cx);
            page.set_app(AppSettingChange::NotificationsEnabled(app), cx);
            page.set(SettingChange::SessionsIdleCompaction(!daemon), cx);
            page.set(SettingChange::SessionsIdleCompaction(daemon), cx);
            assert_eq!(page.values().app.notifications_enabled, app);
            assert_eq!(page.values().daemon.sessions_idle_compaction, daemon);
        });
        until(cx, "every write saved", |cx| {
            page.read(cx).pending.is_empty()
        });
        page.read_with(cx, |page, _| {
            assert!(page.error.is_none(), "{:?}", page.error);
            assert_eq!(page.values().app.notifications_enabled, app);
            assert_eq!(page.values().daemon.sessions_idle_compaction, daemon);
        });
        let entries: Vec<_> = fixture
            .calls("client.document.update")
            .iter()
            .map(|call| call["params"]["value"].clone())
            .collect();
        assert_eq!(entries, [serde_json::json!(!app), serde_json::json!(app)]);
        let sets: Vec<_> = fixture
            .calls("settings.set")
            .iter()
            .map(|call| call["params"]["value"].clone())
            .collect();
        assert_eq!(
            sets,
            [serde_json::json!(!daemon), serde_json::json!(daemon)]
        );
    }
}

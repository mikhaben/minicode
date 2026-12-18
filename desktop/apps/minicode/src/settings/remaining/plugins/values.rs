use std::collections::{BTreeMap, HashMap};

use futures::FutureExt;
use futures::channel::oneshot;
use futures::future::Shared;
use gpui::{App, AppContext, Context, Entity, EntityId, Focusable, Global, Subscription, Window};
use minicode_connection::local_plugins::Moment;
use minicode_connection::machines::{MachineId, Route};
use minicode_connection::minicode_protocol::plugins::{
    PluginInfo, PluginSettingControl, PluginSettingValue, PluginsSettingsSet,
    PluginsSettingsSetParams,
};
use minicode_ui::{Field, FieldEvent, FieldKind};

use super::Plugins;
use crate::machine::Machine;

type Setting = (String, String);
type Finished = Shared<oneshot::Receiver<()>>;

struct Writing {
    sequence: u64,
    value: PluginSettingValue,
    finished: Finished,
}

struct Saved<T> {
    at: Moment,
    value: T,
}

impl<T> Saved<T> {
    fn unlisted(&self, listed: Option<Moment>) -> Option<&T> {
        listed
            .is_none_or(|asked| asked < self.at)
            .then_some(&self.value)
    }
}

#[derive(Default)]
pub(super) struct Saves {
    route: Option<Route>,
    sequence: u64,
    last_saved: Option<Moment>,
    writing: BTreeMap<Setting, Writing>,
    saved: BTreeMap<Setting, Saved<PluginSettingValue>>,
    enabled: BTreeMap<String, Saved<bool>>,
    errors: BTreeMap<Setting, String>,
}

#[derive(Default)]
struct MachineSaves(HashMap<(EntityId, MachineId), Entity<Saves>>);

impl Global for MachineSaves {}

pub(super) fn leads_to_its_machine(machine: &Machine, cx: &App) -> bool {
    machine.machines.read(cx).leads_to_its_machine(&machine.id)
}

pub(super) fn saves_for(machine: &Machine, cx: &mut App) -> Entity<Saves> {
    let key = (machine.machines.entity_id(), machine.id.clone());
    let route = machine.machines.read(cx).route(&machine.id);
    let known = cx.default_global::<MachineSaves>().0.get(&key).cloned();
    if let Some(saves) = known.filter(|saves| saves.read(cx).route == route) {
        return saves;
    }
    let saves = cx.new(|_| Saves {
        route,
        ..Saves::default()
    });
    cx.global_mut::<MachineSaves>().0.insert(key, saves.clone());
    saves
}

struct TextSetting {
    field: Entity<Field>,
    dirty: bool,
    blur: Option<Subscription>,
    _events: Subscription,
}

pub(super) struct Values {
    saves: Entity<Saves>,
    last_saved: Option<Moment>,
    listed: Option<Moment>,
    text_plugin: Option<String>,
    texts: BTreeMap<String, TextSetting>,
}

impl Values {
    pub fn new(saves: Entity<Saves>, cx: &App) -> Self {
        Self {
            last_saved: saves.read(cx).last_saved,
            saves,
            listed: None,
            text_plugin: None,
            texts: BTreeMap::new(),
        }
    }

    pub fn saved_since_last_change(&mut self, cx: &App) -> bool {
        let saved = self.saves.read(cx).last_saved;
        std::mem::replace(&mut self.last_saved, saved) != saved
    }

    pub fn listed_as_of(&mut self, asked: Moment) {
        self.listed = Some(asked);
    }

    pub fn own_the_route_of(&self, machine: &Machine, cx: &App) -> bool {
        let route = &self.saves.read(cx).route;
        route.is_some() && *route == machine.machines.read(cx).route(&machine.id)
    }

    pub fn errors<'a>(&self, plugin: &str, cx: &'a App) -> impl Iterator<Item = &'a str> + use<'a> {
        let plugin = plugin.to_owned();
        self.saves
            .read(cx)
            .errors
            .iter()
            .filter_map(move |((id, _), error)| (id == &plugin).then_some(error.as_str()))
    }

    #[cfg(test)]
    pub fn setting_error<'a>(&self, plugin: &str, setting: &str, cx: &'a App) -> Option<&'a str> {
        self.saves
            .read(cx)
            .errors
            .get(&(plugin.to_owned(), setting.to_owned()))
            .map(String::as_str)
    }

    #[cfg(test)]
    pub fn is_saving(&self, cx: &App) -> bool {
        !self.saves.read(cx).writing.is_empty()
    }

    pub fn field(&self, setting: &str) -> Option<&Entity<Field>> {
        self.texts.get(setting).map(|text| &text.field)
    }

    fn unlisted<'a>(
        &self,
        plugin: &str,
        setting: &str,
        cx: &'a App,
    ) -> Option<&'a PluginSettingValue> {
        let key = (plugin.to_owned(), setting.to_owned());
        let saves = self.saves.read(cx);
        saves
            .writing
            .get(&key)
            .map(|write| &write.value)
            .or_else(|| saves.saved.get(&key)?.unlisted(self.listed))
    }

    pub fn enabled(&self, plugin: &str, cx: &App) -> Option<bool> {
        let saved = self.saves.read(cx).enabled.get(plugin)?;
        saved.unlisted(self.listed).copied()
    }

    pub fn enabled_saved(&self, plugins: impl IntoIterator<Item = (String, bool)>, cx: &mut App) {
        self.saves.update(cx, |saves, cx| {
            let at = Moment::next();
            saves.last_saved = Some(at);
            saves.enabled.extend(
                plugins
                    .into_iter()
                    .map(|(id, value)| (id, Saved { at, value })),
            );
            cx.notify();
        });
    }

    pub fn toggle(&self, plugin: &str, setting: &str, listed: bool, cx: &App) -> bool {
        match self.unlisted(plugin, setting, cx) {
            Some(PluginSettingValue::Toggle(on)) => *on,
            _ => listed,
        }
    }

    pub fn text(&self, plugin: &str, setting: &str, listed: &str, cx: &App) -> String {
        match self.unlisted(plugin, setting, cx) {
            Some(PluginSettingValue::Text(text)) => text.clone(),
            _ => listed.to_owned(),
        }
    }

    fn save(&self, machine: Machine, edit: PluginsSettingsSetParams, cx: &mut App) {
        if !self.own_the_route_of(&machine, cx) || !leads_to_its_machine(&machine, cx) {
            return;
        }
        let Some(value) = edit.value.clone() else {
            return;
        };
        let saved = value.clone();
        let key = (edit.plugin_id.clone(), edit.setting_id.clone());
        let (done, finished) = oneshot::channel();
        let (sequence, previous) = self.saves.update(cx, |saves, cx| {
            saves.sequence += 1;
            let sequence = saves.sequence;
            let previous = saves.writing.insert(
                key.clone(),
                Writing {
                    sequence,
                    value,
                    finished: finished.shared(),
                },
            );
            saves.errors.remove(&key);
            cx.notify();
            (sequence, previous)
        });
        let saves = self.saves.clone();
        let request = machine
            .machines
            .read(cx)
            .request_after::<PluginsSettingsSet>(
                &machine.id,
                edit,
                async move {
                    if let Some(previous) = previous {
                        let _ = previous.finished.await;
                    }
                },
                cx,
            );
        cx.spawn(async move |cx| {
            let result = request.await;
            saves.update(cx, |saves, cx| {
                if result.is_ok() {
                    let at = Moment::next();
                    saves.last_saved = Some(at);
                    saves.saved.insert(key.clone(), Saved { at, value: saved });
                }
                if saves
                    .writing
                    .get(&key)
                    .is_some_and(|writing| writing.sequence == sequence)
                {
                    saves.writing.remove(&key);
                    if let Err(error) = result {
                        saves.errors.insert(key, error.to_string());
                    }
                }
                cx.notify();
            });
            let _ = done.send(());
        })
        .detach();
    }
}

impl Plugins {
    pub(super) fn edit(&mut self, edit: PluginsSettingsSetParams, cx: &mut Context<Self>) {
        self.values.save(self.machine.clone(), edit, cx);
    }

    pub(super) fn show_stored_texts(&mut self, cx: &mut Context<Self>) {
        let Some(plugin) = self.opened().cloned() else {
            if self.list.is_some() {
                self.open = None;
                self.forget_texts();
            }
            return;
        };
        if self.values.text_plugin.as_deref() != Some(&plugin.id) {
            self.forget_texts();
            self.values.text_plugin = Some(plugin.id.clone());
        }
        self.values
            .texts
            .retain(|id, _| text_settings(&plugin).any(|(setting, _, _)| setting == id));
        for (setting, label, listed) in text_settings(&plugin) {
            let stored = self.values.text(&plugin.id, setting, listed, cx);
            let text = self
                .values
                .texts
                .entry(setting.to_owned())
                .or_insert_with(|| text_setting(setting, label, cx));
            if !text.dirty && text.field.read(cx).text() != stored {
                text.field
                    .update(cx, |field, cx| field.set_text(stored, cx));
            }
        }
    }

    pub(super) fn save_text(&mut self, setting: &str, cx: &mut Context<Self>) {
        if super::super::online(&self.machine, cx)
            && let Some(edit) = self.take_typed(setting, cx)
        {
            self.edit(edit, cx);
        }
    }

    pub(super) fn forget_texts(&mut self) {
        self.values.text_plugin = None;
        self.values.texts.clear();
    }

    pub(super) fn save_texts_on_blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (setting, text) in &mut self.values.texts {
            if text.blur.is_none() {
                let setting = setting.clone();
                let focus = text.field.focus_handle(cx);
                text.blur = Some(cx.on_blur(&focus, window, move |page, _, cx| {
                    page.save_text(&setting, cx);
                }));
            }
        }
    }

    pub(super) fn finish_edits(&mut self, cx: &mut App) {
        let settings: Vec<_> = self.values.texts.keys().cloned().collect();
        for setting in settings {
            if let Some(edit) = self.take_typed(&setting, cx) {
                self.values.save(self.machine.clone(), edit, cx);
            }
        }
    }

    fn take_typed(&mut self, setting: &str, cx: &App) -> Option<PluginsSettingsSetParams> {
        let plugin_id = self.values.text_plugin.clone()?;
        let text = self.values.texts.get_mut(setting)?;
        if !std::mem::take(&mut text.dirty) {
            return None;
        }
        Some(PluginsSettingsSetParams {
            plugin_id,
            setting_id: setting.to_owned(),
            value: Some(PluginSettingValue::Text(
                text.field.read(cx).text().to_owned(),
            )),
        })
    }
}

fn text_settings(plugin: &PluginInfo) -> impl Iterator<Item = (&String, &String, &String)> {
    plugin
        .settings
        .iter()
        .filter_map(|setting| match &setting.control {
            PluginSettingControl::Text { value, .. } => Some((&setting.id, &setting.label, value)),
            _ => None,
        })
}

fn text_setting(setting: &str, label: &str, cx: &mut Context<Plugins>) -> TextSetting {
    let field = cx.new(|cx| {
        let mut field = Field::new(FieldKind::SingleLine, cx);
        field.set_label(label.to_owned());
        field.set_locator_id(format!("plugin-setting-{setting}-field"));
        field
    });
    let setting = setting.to_owned();
    let events = cx.subscribe(&field, move |page, _, event: &FieldEvent, cx| match event {
        FieldEvent::Changed => {
            if let Some(text) = page.values.texts.get_mut(&setting) {
                text.dirty = true;
            }
        }
        FieldEvent::Submit => page.save_text(&setting, cx),
        FieldEvent::SubmitSecondary => {}
    });
    TextSetting {
        field,
        dirty: false,
        blur: None,
        _events: events,
    }
}

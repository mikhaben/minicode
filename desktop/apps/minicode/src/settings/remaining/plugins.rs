mod page;
mod review;
mod values;

pub use page::{BACK, SETTINGS_ERROR};
pub use review::{CANCEL, ENABLE, REVIEW};

use crate::machine::Machine;
use gpui::{
    Context, Entity, Hsla, Role, ScrollHandle, SharedString, Subscription, Task, Window, div,
    point, prelude::*, px,
};
use minicode_app_client::rules::plugins::command_line;
use minicode_connection::local_plugins::{Listing, LocalPlugins, Moment};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::backend::NoParams;
use minicode_connection::minicode_protocol::plugins::{
    EnabledPlugin, PluginInfo, PluginsList, PluginsListResult,
};
use minicode_connection::minicode_protocol::settings::{
    SettingChange, SettingKey, SettingsGet, SettingsGetParams, SettingsSet, SettingsSetParams,
    SettingsSetResult, SettingsTopic, SettingsTopicParams,
};
use minicode_theme::Theme;
use minicode_ui::a11y::Named;
use minicode_ui::controls::{SettingsGroup, Toggle, ToggleLook};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::locator::{Target, locator};
use minicode_ui::modal::ModalFocus;
use minicode_ui::type_scale::{PX_12, TypeScaled};

pub const CHANGED: &str = "Changed since it was turned on";
pub const TRUST_NOTE: &str = "plugins-trust-note";
pub const TRUNCATED: &str = "plugins-truncated";
pub const UNIDENTIFIED: &str = "plugins-unidentified";
const ANOTHER_MACHINE: &str =
    "This connection now leads to another machine. Its plugins are not shown.";
const TRUST: &str =
    "Plugin commands run as this machine's user, and the scripts they call run as edited.";
const MORE: &str = "This folder holds more plugins than the list shows.";
const LINE_GAP: f32 = 4.;

type Written = Result<SettingsSetResult, minicode_connection::link::CommandError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginState {
    Problem(String),
    Changed,
    Failed(String),
}

impl PluginState {
    fn text(&self) -> &str {
        match self {
            PluginState::Problem(text) | PluginState::Failed(text) => text,
            PluginState::Changed => CHANGED,
        }
    }

    fn ink(&self, theme: &Theme) -> Hsla {
        match self {
            PluginState::Changed => theme.needs,
            PluginState::Problem(_) | PluginState::Failed(_) => theme.failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRow {
    pub id: String,
    pub title: String,
    pub version: Option<String>,
    pub digest: String,
    pub commands: Vec<String>,
    pub enabled: bool,
    pub can_enable: bool,
    pub state: Option<PluginState>,
}

pub fn page_states(info: &PluginInfo) -> Vec<PluginState> {
    let problem = info.problem.clone().map(PluginState::Problem);
    let changed = info.changed.then_some(PluginState::Changed);
    let failed = info
        .last_error
        .as_ref()
        .map(|error| PluginState::Failed(error.message.clone()));
    problem.into_iter().chain(changed).chain(failed).collect()
}

fn name(info: &PluginInfo) -> String {
    info.name.clone().unwrap_or_else(|| info.id.clone())
}

pub fn plugin_row(info: &PluginInfo) -> PluginRow {
    PluginRow {
        id: info.id.clone(),
        title: name(info),
        version: info.version.clone(),
        digest: info.digest.clone(),
        commands: info
            .badges
            .iter()
            .map(|badge| command_line(&badge.command))
            .collect(),
        enabled: info.enabled,
        can_enable: info.problem.is_none(),
        state: page_states(info).into_iter().next(),
    }
}

pub fn enabled_after(
    mut entries: Vec<EnabledPlugin>,
    id: &str,
    digest: &str,
    on: bool,
) -> Vec<EnabledPlugin> {
    entries.retain(|entry| entry.id != id);
    if on {
        entries.push(EnabledPlugin {
            id: id.to_owned(),
            digest: digest.to_owned(),
        });
    }
    entries.sort();
    entries
}

pub fn empty_line(list: &PluginsListResult) -> Option<String> {
    list.plugins
        .is_empty()
        .then(|| format!("No plugins in {}", list.folder))
}

pub struct Plugins {
    machine: Machine,
    machine_name: String,
    scroll: Option<ScrollHandle>,
    open: Option<String>,
    review: Option<review::Review>,
    review_focus: ModalFocus,
    values: values::Values,
    local_plugins: Option<Entity<LocalPlugins>>,
    list: Option<PluginsListResult>,
    error: Option<String>,
    save_error: Option<String>,
    saving: bool,
    wanted: std::collections::BTreeMap<String, (String, bool)>,
    inflight: std::collections::BTreeMap<String, (String, bool)>,
    online: bool,
    generation: u64,
    _load: Option<Task<()>>,
    _watch_settings: Option<Task<()>>,
    _save: Option<Task<()>>,
    _status: Subscription,
    _local_plugins: Option<Subscription>,
    _values: Subscription,
    _release: Subscription,
}

impl Plugins {
    pub fn new(machine: Machine, cx: &mut Context<Self>) -> Self {
        let online = super::online(&machine, cx);
        let status = cx.observe(&machine.machines, |page: &mut Self, _, cx| {
            page.start_over_on_a_replaced_route(cx);
            let online = super::online(&page.machine, cx);
            if online != page.online {
                page.online = online;
                page.watch_remote_settings(cx);
                if online {
                    page.load(cx);
                }
            }
            cx.notify();
        });
        let local_plugins = machine
            .machines
            .read(cx)
            .owns_local_service(&machine.id)
            .then(|| LocalPlugins::shared(&machine.machines, cx));
        let local_changes = local_plugins.as_ref().map(|source| {
            cx.observe(source, |page: &mut Self, source, cx| {
                page.accept_listing(source.read(cx).listing().cloned(), cx);
            })
        });
        let saves = values::saves_for(&machine, cx);
        let values = cx.observe(&saves, |page: &mut Self, _, cx| {
            if page.values.saved_since_last_change(cx) {
                page.load(cx);
            } else {
                page.show_stored_texts(cx);
            }
            cx.notify();
        });
        let machine_name = if machine.id == MachineId::local() {
            crate::notice::THIS_COMPUTER.to_owned()
        } else {
            machine.id.to_string()
        };
        let mut page = Self {
            machine,
            machine_name,
            scroll: None,
            open: None,
            review: None,
            review_focus: ModalFocus::new(cx),
            values: values::Values::new(saves, cx),
            local_plugins,
            list: None,
            error: None,
            save_error: None,
            saving: false,
            wanted: Default::default(),
            inflight: Default::default(),
            online,
            generation: 0,
            _load: None,
            _watch_settings: None,
            _save: None,
            _status: status,
            _local_plugins: local_changes,
            _values: values,
            _release: cx.on_release(|page, cx| page.finish_edits(cx)),
        };
        if let Some(source) = &page.local_plugins {
            page.accept_listing(source.read(cx).listing().cloned(), cx);
        }
        page.watch_remote_settings(cx);
        page.load(cx);
        page
    }

    fn start_over_on_a_replaced_route(&mut self, cx: &mut Context<Self>) {
        let routed = self.machine.machines.read(cx).route(&self.machine.id);
        if routed.is_none() || self.values.own_the_route_of(&self.machine, cx) {
            return;
        }
        *self = Self {
            machine_name: std::mem::take(&mut self.machine_name),
            scroll: self.scroll.take(),
            ..Self::new(self.machine.clone(), cx)
        };
        self.scroll_to_top();
    }

    pub fn shown_in(mut self, machine_name: String, scroll: ScrollHandle) -> Self {
        self.machine_name = machine_name;
        self.scroll = Some(scroll);
        self
    }

    fn opened(&self) -> Option<&PluginInfo> {
        self.info(self.open.as_deref()?)
    }

    fn info(&self, id: &str) -> Option<&PluginInfo> {
        self.list
            .as_ref()?
            .plugins
            .iter()
            .find(|plugin| plugin.id == id)
    }

    fn open_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        self.open = Some(id.to_owned());
        self.show_stored_texts(cx);
        self.scroll_to_top();
        cx.notify();
    }

    fn close_plugin(&mut self, cx: &mut Context<Self>) {
        self.finish_edits(cx);
        self.forget_texts();
        self.open = None;
        self.scroll_to_top();
        cx.notify();
    }

    fn scroll_to_top(&self) {
        if let Some(scroll) = &self.scroll {
            scroll.set_offset(point(px(0.), px(0.)));
        }
    }

    pub fn rows(&self) -> Vec<PluginRow> {
        self.list
            .as_ref()
            .map(|list| list.plugins.iter().map(plugin_row).collect())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(in crate::settings) fn listed(&self) -> Option<&PluginsListResult> {
        self.list.as_ref()
    }

    #[cfg(test)]
    pub(in crate::settings) fn typed(&self, setting: &str, cx: &gpui::App) -> Option<String> {
        let field = self.values.field(setting)?;
        Some(field.read(cx).text().to_owned())
    }

    #[cfg(test)]
    pub(in crate::settings) fn settings_error<'a>(&self, cx: &'a gpui::App) -> Option<&'a str> {
        self.values.errors(self.open.as_deref()?, cx).next()
    }

    #[cfg(test)]
    pub(in crate::settings) fn setting_error<'a>(
        &self,
        setting: &str,
        cx: &'a gpui::App,
    ) -> Option<&'a str> {
        self.values
            .setting_error(self.open.as_deref()?, setting, cx)
    }

    #[cfg(test)]
    pub(in crate::settings) fn enabling(&self) -> bool {
        self.saving
    }

    #[cfg(test)]
    pub(in crate::settings) fn enable_error(&self) -> Option<&str> {
        self.save_error.as_deref()
    }

    #[cfg(test)]
    pub(in crate::settings) fn settings_saving(&self, cx: &gpui::App) -> bool {
        self.values.is_saving(cx)
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if !values::leads_to_its_machine(&self.machine, cx) {
            self.accept_listing(None, cx);
            return;
        }
        if let Some(source) = &self.local_plugins {
            source.update(cx, |plugins, cx| plugins.refresh(cx));
            return;
        }
        self.generation += 1;
        let generation = self.generation;
        let asked = Moment::next();
        let request = self.machine.request::<PluginsList>(NoParams {}, cx);
        self._load = Some(cx.spawn(async move |page, cx| {
            let result = request.await.map_err(|error| error.to_string());
            let _ = page.update(cx, |page, cx| {
                if page.generation == generation {
                    page.accept_listing(Some(Listing { asked, result }), cx);
                }
            });
        }));
    }

    pub(super) fn accept_listing(&mut self, listing: Option<Listing>, cx: &mut Context<Self>) {
        (self.list, self.error) = match listing {
            Some(Listing {
                asked,
                result: Ok(list),
            }) => {
                self.values.listed_as_of(asked);
                (Some(list), None)
            }
            Some(Listing {
                result: Err(error), ..
            }) => (None, Some(error)),
            None => (None, None),
        };
        self.show_stored_texts(cx);
        cx.notify();
    }

    fn watch_remote_settings(&mut self, cx: &mut Context<Self>) {
        self._watch_settings = None;
        if !self.online || self.local_plugins.is_some() {
            return;
        }
        let Ok(mut subscription) = self
            .machine
            .subscribe::<SettingsTopic>(SettingsTopicParams {}, cx)
        else {
            return;
        };
        self._watch_settings = Some(cx.spawn(async move |page, cx| {
            let mut last = None;
            while let Some(step) = subscription.next().await {
                let state = match step {
                    Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => data.settings,
                    Ok(Step::End { .. }) | Err(_) => break,
                    Ok(_) => continue,
                };
                let next = (state.plugins_enabled, state.plugins_settings);
                if last.as_ref() != Some(&next) {
                    last = Some(next);
                    if page.update(cx, |page, cx| page.load(cx)).is_err() {
                        break;
                    }
                }
            }
        }));
    }

    fn flip(&mut self, plugin: PluginInfo, on: bool, cx: &mut Context<Self>) {
        self.set_enabled(plugin.id, plugin.digest, on, cx);
        crate::notifications::host::play_ui_sound(
            minicode_notifications::sounds::Sound::Toggle,
            cx,
        );
    }

    fn set_enabled(&mut self, id: String, digest: String, on: bool, cx: &mut Context<Self>) {
        if !super::online(&self.machine, cx) || !values::leads_to_its_machine(&self.machine, cx) {
            return;
        }
        self.wanted.insert(id, (digest, on));
        if !self.saving {
            self.save(cx);
        }
        cx.notify();
    }

    fn shown(&self, id: &str, listed: bool, cx: &gpui::App) -> bool {
        self.wanted
            .get(id)
            .or_else(|| self.inflight.get(id))
            .map(|(_, on)| *on)
            .or_else(|| self.values.enabled(id, cx))
            .unwrap_or(listed)
    }

    fn pending(&self, id: &str) -> bool {
        self.wanted.contains_key(id) || self.inflight.contains_key(id)
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.inflight = std::mem::take(&mut self.wanted);
        if self.inflight.is_empty() {
            return;
        }
        self.saving = true;
        self.save_error = None;
        let batch = self.inflight.clone();
        let read = self.machine.request::<SettingsGet>(
            SettingsGetParams {
                keys: vec![SettingKey::PluginsEnabled],
            },
            cx,
        );
        self._save = Some(cx.spawn(async move |page, cx| {
            let entries = match read.await {
                Ok(current) => current
                    .values
                    .into_iter()
                    .find_map(|change| match change {
                        SettingChange::PluginsEnabled(entries) => Some(entries),
                        _ => None,
                    })
                    .ok_or_else(|| "The machine did not return plugins.enabled".to_owned()),
                Err(error) => Err(error.to_string()),
            };
            let written = match entries {
                Ok(entries) => {
                    let next = batch.iter().fold(entries, |entries, (id, (digest, on))| {
                        enabled_after(entries, id, digest, *on)
                    });
                    let write = page.update(cx, |page, cx| page.write(next, cx));
                    let Ok(write) = write else {
                        return;
                    };
                    write.await.map(drop).map_err(|error| error.to_string())
                }
                Err(error) => Err(error),
            };
            let _ = page.update(cx, |page, cx| {
                page.saving = false;
                let batch = std::mem::take(&mut page.inflight);
                match written {
                    Ok(()) => page
                        .values
                        .enabled_saved(batch.into_iter().map(|(id, (_, on))| (id, on)), cx),
                    Err(error) => page.save_error = Some(error),
                }
                page.save(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn write(&self, entries: Vec<EnabledPlugin>, cx: &Context<Self>) -> Task<Written> {
        self.machine.request::<SettingsSet>(
            SettingsSetParams {
                key: SettingKey::PluginsEnabled,
                value: serde_json::to_value(entries).expect("enabled plugins serialize"),
            },
            cx,
        )
    }

    fn switch(&self, plugin: &PluginInfo, writable: bool, cx: &Context<Self>) -> Toggle {
        let reviewed = plugin.clone();
        Toggle::new(
            SharedString::from(format!("plugin-toggle-{}", plugin.id)),
            name(plugin),
            self.shown(&plugin.id, plugin.enabled, cx),
            ToggleLook::minicode(minicode_ui::theme(cx)),
        )
        .disabled(!writable || plugin.problem.is_some())
        .pending(self.pending(&plugin.id))
        .on_change({
            let page = cx.weak_entity();
            move |on, window, cx| {
                let plugin = reviewed.clone();
                let _ = page.update(cx, |page, cx| {
                    if on {
                        page.start_review(plugin, window, cx);
                    } else {
                        page.flip(plugin, false, cx);
                    }
                });
            }
        })
    }

    fn row(
        &self,
        plugin: &PluginInfo,
        first: bool,
        writable: bool,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let look = super::look(cx);
        let theme = minicode_ui::theme(cx);
        let mono = minicode_ui::font::mono_family(cx);
        let row = plugin_row(plugin);
        let selector = format!("plugin-{}", row.id);
        let save_error = self.values.errors(&row.id, cx).next().map(|_| {
            let id = format!("{selector}-settings-error");
            state_lines(
                &[PluginState::Failed("A setting could not be saved".into())],
                theme,
            )
            .debug_selector(move || id)
        });
        let title = SharedString::from(row.title);
        let opened = row.id;
        let text = div()
            .id(SharedString::from(selector.clone()))
            .named(Role::Button, title.clone())
            .reachable(minicode_outline(theme))
            .relative()
            .children(locator(
                cx,
                Target::Press,
                Some(selector.clone().into()),
                title.clone(),
            ))
            .debug_selector(move || selector)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(LINE_GAP))
            .pl(look.row_padding_x)
            .py(look.row_padding_y)
            .text_step(PX_12)
            .child(
                div()
                    .text_step(look.label_size)
                    .font_weight(look.label_weight)
                    .text_color(look.ink)
                    .child(title),
            )
            .children(row.version.map(|version| {
                div()
                    .text_step(look.row_description_size)
                    .text_color(look.muted)
                    .child(version)
            }))
            .children(row.commands.into_iter().map(|command| {
                div()
                    .font_family(mono.clone())
                    .text_color(theme.text_secondary)
                    .child(command)
            }))
            .children(row.state.map(|state| state_lines(&[state], theme)))
            .children(save_error)
            .on_click(cx.listener(move |page, _, _, cx| page.open_plugin(&opened, cx)));
        div()
            .flex()
            .items_start()
            .gap_x(look.row_gap)
            .pr(look.row_padding_x)
            .when(!first, |row| row.border_t_1().border_color(look.separator))
            .hover(move |row| row.bg(look.row_hover_fill))
            .child(text)
            .child(
                div()
                    .flex_none()
                    .py(look.row_padding_y)
                    .child(self.switch(plugin, writable, cx)),
            )
    }
}

fn state_lines(states: &[PluginState], theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(LINE_GAP))
        .text_step(PX_12)
        .children(states.iter().map(|state| {
            div()
                .text_color(state.ink(theme))
                .child(state.text().to_owned())
        }))
}

impl Render for Plugins {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.save_texts_on_blur(window, cx);
        let theme = *minicode_ui::theme(cx);
        let writable = super::online(&self.machine, cx);
        let note = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .text_step(PX_12)
                .text_color(theme.text_tertiary)
                .child(text)
        };
        let mut page = div().flex().flex_col().gap_6();
        if !values::leads_to_its_machine(&self.machine, cx) {
            let state = super::state_text(&self.machine, false, cx);
            return page.child(
                div()
                    .debug_selector(|| UNIDENTIFIED.into())
                    .child(state.unwrap_or_else(|| ANOTHER_MACHINE.into())),
            );
        }
        page = page
            .children(
                super::state_text(&self.machine, self.list.is_some(), cx)
                    .map(|state| div().child(state)),
            )
            .children(
                [&self.error, &self.save_error]
                    .into_iter()
                    .flatten()
                    .map(|error| super::error(error.clone(), cx)),
            );
        let Some(list) = &self.list else {
            return page;
        };
        page = page.children(self.render_review(writable, window, cx));
        if let Some(plugin) = self.opened() {
            return page.children(self.render_plugin(plugin, writable, cx));
        }
        let mut group = SettingsGroup::new(super::look(cx));
        if let Some(empty) = empty_line(list) {
            group = group.empty(empty);
        }
        for (index, plugin) in list.plugins.iter().enumerate() {
            group = group.child(self.row(plugin, index == 0, writable, cx));
        }
        page = page.child(group);
        if list.truncated {
            page = page.child(note(TRUNCATED, MORE));
        }
        if !list.plugins.is_empty() {
            page = page.child(note(TRUST_NOTE, TRUST));
        }
        page
    }
}

use std::collections::{BTreeMap, HashMap};

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, ParentElement, Render, Styled, Subscription, Window, div, prelude::*,
};
use minicode_app_client::rules::catalog::HARNESSES;
use minicode_app_client::rules::models::{
    CurrentModel, ModelCatalogState, ModelPickerTab, ModelPickerView, PickerList, model_id_name,
    model_picker_view, toggled_favorites,
};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::{
    AgentModel, ModelSetting, ModelSettingKind,
};
use minicode_connection::minicode_protocol::settings::{
    FavoriteModel, LastUsedModel, SettingChange,
};
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::{AnchorSlot, theme};

use crate::machine::Machine;

#[path = "model_picker/browser.rs"]
mod browser;
#[path = "model_picker/card.rs"]
mod card;
#[path = "model_picker/effort_rail.rs"]
pub(crate) mod effort_rail;
#[cfg(test)]
#[path = "model_picker/list_tests.rs"]
mod list_tests;
#[path = "model_picker/menus.rs"]
mod menus;
#[path = "model_picker/preferences.rs"]
mod preferences;
#[path = "model_picker/strip.rs"]
pub mod strip;

pub use card::{CARD_FAST, CARD_MODEL, MODEL_BUTTON, MODEL_CARD, MODEL_EFFORT, MODEL_NAME};

pub const RECENT_LIMIT: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelPickerEvent {
    Model { harness: HarnessId, model: String },
    Settings(BTreeMap<String, String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Submenu {
    Models,
    Setting(String),
}

pub use minicode_app_client::rules::model_choice::{
    effort_setting, picker_settings, setting_label, setting_value, setting_value_label,
    trigger_name,
};

pub fn resolve_model(
    state: Option<&ModelCatalogState>,
    harness: HarnessId,
    id: &str,
) -> AgentModel {
    state
        .and_then(|state| {
            minicode_app_client::rules::remote_models::find_remote_model(state.models(&harness), id)
        })
        .cloned()
        .unwrap_or_else(|| AgentModel {
            id: id.to_owned(),
            harness,
            name: model_id_name(id).to_owned(),
            native_id: None,
            provider: None,
            settings: Vec::new(),
            context_window: None,
        })
}

pub fn recent_models(
    recents: &[FavoriteModel],
    current: &AgentModel,
    find: impl Fn(&str) -> Option<AgentModel>,
) -> Vec<AgentModel> {
    let mut models: Vec<AgentModel> = recents
        .iter()
        .filter_map(|choice| find(&choice.model).filter(|model| model.harness == choice.harness))
        .collect();
    if !models.iter().any(|model| model.id == current.id) {
        models.push(current.clone());
    }
    models.truncate(RECENT_LIMIT);
    models
}

pub struct ModelPicker {
    machine: Machine,
    project: Option<String>,
    harness: HarnessId,
    model: String,
    values: BTreeMap<String, String>,
    enabled: bool,
    settings_locked: bool,
    open: bool,
    inline: bool,
    submenu: Option<Submenu>,
    active_model: usize,
    activity: minicode_ui::menu::picker::PickerActivity,
    active_setting: usize,
    tab: ModelPickerTab,
    query: Entity<Field>,
    recents: Vec<FavoriteModel>,
    recent: Option<Vec<AgentModel>>,
    recent_active: usize,
    favorites: Vec<FavoriteModel>,
    preference_error: Option<String>,
    favorites_loaded: bool,
    preferences: Entity<minicode_app_core::machine_settings::Data>,
    hidden: Vec<String>,
    last_used: Option<LastUsedModel>,
    catalogs: Entity<ModelCatalogs>,
    anchor: AnchorSlot,
    row_anchor: AnchorSlot,
    flyout: AnchorSlot,
    model_scroll: gpui::ScrollHandle,
    tab_focus: std::cell::RefCell<HashMap<String, minicode_ui::focus::ButtonFocus>>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    card: card::ModelCard,
    _settings: Subscription,
    _catalog: Subscription,
    _query: Subscription,
}

impl EventEmitter<ModelPickerEvent> for ModelPicker {}

impl Focusable for ModelPicker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ModelPicker {
    pub fn new(
        machine: Machine,
        project: Option<String>,
        harness: HarnessId,
        model: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let preferences =
            minicode_app_core::machine_settings::Data::shared(machine.clone(), cx);
        let settings = cx.observe(&preferences, |picker: &mut Self, _, cx| {
            picker.read_settings(cx)
        });
        let catalogs = ModelCatalogs::shared(cx);
        let catalog = cx.observe(&catalogs, |picker: &mut Self, _, cx| {
            if picker.recent.is_some() {
                let current = picker.current(cx);
                picker.recent = Some(picker.available_recents(&current, cx));
            }
            cx.notify();
        });
        let query = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder("Search models", cx);
            field.set_label("Search models");
            field
        });
        let typed = cx.subscribe(&query, |picker: &mut Self, _, event, cx| match event {
            FieldEvent::Changed => {
                picker.active_model = picker.current_index(cx);
                cx.notify();
            }
            FieldEvent::Submit | FieldEvent::SubmitSecondary => {}
        });
        let mut picker = Self {
            machine,
            project,
            harness,
            model,
            values: BTreeMap::new(),
            enabled: true,
            settings_locked: false,
            open: false,
            inline: false,
            submenu: None,
            active_model: 0,
            activity: Default::default(),
            active_setting: 0,
            tab: ModelPickerTab::Harness(harness),
            query,
            recents: Vec::new(),
            recent: None,
            recent_active: 0,
            favorites: Vec::new(),
            preference_error: None,
            favorites_loaded: false,
            preferences,
            hidden: Vec::new(),
            last_used: None,
            catalogs,
            anchor: AnchorSlot::default(),
            row_anchor: AnchorSlot::default(),
            flyout: AnchorSlot::default(),
            model_scroll: gpui::ScrollHandle::new(),
            tab_focus: Default::default(),
            focus: cx.focus_handle(),
            restore: None,
            card: card::ModelCard::new(cx),
            _settings: settings,
            _catalog: catalog,
            _query: typed,
        };
        picker.load(false, cx);
        picker.read_settings(cx);
        picker
    }

    pub fn load(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let (machines, id, project) = (
            self.machine.machines.clone(),
            self.machine.id.clone(),
            self.project.clone(),
        );
        self.catalogs.update(cx, |catalogs, cx| {
            catalogs.load(&machines, &id, project, &HARNESSES, refresh, cx)
        });
    }

    fn visible_harnesses(&self) -> Vec<HarnessId> {
        HARNESSES
            .into_iter()
            .filter(|harness| !self.hidden.iter().any(|hidden| hidden == harness.as_str()))
            .collect()
    }

    pub(super) fn recover_failed(&mut self, cx: &mut Context<Self>) {
        let harnesses = self.visible_harnesses();
        if harnesses.is_empty() {
            return;
        }
        let (machines, id, project) = (
            self.machine.machines.clone(),
            self.machine.id.clone(),
            self.project.clone(),
        );
        self.catalogs.update(cx, |catalogs, cx| {
            catalogs.retry_failed(&machines, &id, project, &harnesses, cx)
        });
    }

    pub fn set_choice(
        &mut self,
        harness: HarnessId,
        model: String,
        values: BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        if self.harness != harness || self.model != model || self.values != values {
            self.harness = harness;
            self.model = model;
            self.values = values;
            cx.notify();
        }
    }

    pub fn set_recents(&mut self, recents: Vec<FavoriteModel>, cx: &mut Context<Self>) {
        if self.recents != recents {
            self.recents = recents;
            cx.notify();
        }
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            if !enabled {
                self.dismiss(None, cx);
            }
            cx.notify();
        }
    }

    pub fn lock_settings(&mut self, locked: bool, cx: &mut Context<Self>) {
        if self.settings_locked != locked {
            self.settings_locked = locked;
            cx.notify();
        }
    }

    pub fn is_open(&self) -> bool {
        self.open || self.recent.is_some()
    }

    pub fn recent_open(&self) -> bool {
        self.recent.is_some()
    }

    pub fn state<'a>(&self, cx: &'a App) -> Option<&'a ModelCatalogState> {
        self.catalogs
            .read(cx)
            .state(&self.machine.id, self.project.as_deref())
    }

    pub fn current(&self, cx: &App) -> AgentModel {
        let mut current = resolve_model(self.state(cx), self.harness, &self.model);
        let listed = self.state(cx).and_then(|state| {
            minicode_app_client::rules::remote_models::find_remote_model(
                state.models(&self.harness),
                &self.model,
            )
        });
        current.settings = minicode_app_client::rules::remote_models::remote_settings(
            listed,
            self.harness.as_str(),
            &self.model,
            &self.values,
        );
        current
    }

    pub fn last_used(&self) -> Option<&LastUsedModel> {
        self.last_used.as_ref()
    }

    pub fn values(&self) -> &BTreeMap<String, String> {
        &self.values
    }

    fn harnesses(&self, cx: &App) -> Vec<HarnessId> {
        use minicode_app_client::rules::model_availability::{
            Input, Selection, resolve_model_availability,
        };
        let Some(state) = self.state(cx) else {
            return Vec::new();
        };
        let mut input = Input::from_state(state, Selection::Offers);
        input.hidden = HARNESSES
            .into_iter()
            .filter(|harness| self.hidden.iter().any(|hidden| hidden == harness.as_str()))
            .collect();
        let models = resolve_model_availability(&input).models;
        HARNESSES
            .into_iter()
            .filter(|harness| models.contains_key(harness))
            .collect()
    }

    fn is_offered(&self, model: &AgentModel, cx: &App) -> bool {
        self.harnesses(cx).contains(&model.harness)
            && self.state(cx).is_some_and(|state| {
                state
                    .models(&model.harness)
                    .iter()
                    .any(|item| item.id == model.id)
            })
    }

    fn favorite_ids(&self) -> Vec<String> {
        self.favorites
            .iter()
            .map(|favorite| favorite.model.clone())
            .collect()
    }

    fn list<'a>(&self, cx: &'a App) -> PickerList<'a> {
        self.browser_view(cx).list
    }

    fn browser_view<'a>(&self, cx: &'a App) -> ModelPickerView<'a> {
        self.picker_view(Some(&self.tab), self.query.read(cx).text(), None, cx)
    }

    fn picker_view<'a>(
        &self,
        tab: Option<&ModelPickerTab>,
        query: &str,
        current: Option<&CurrentModel<'_>>,
        cx: &'a App,
    ) -> ModelPickerView<'a> {
        model_picker_view(
            tab,
            query,
            self.state(cx).map(|state| &state.catalog),
            &self.harnesses(cx),
            &self.favorite_ids(),
            current,
        )
    }

    fn current_index(&self, cx: &App) -> usize {
        self.list(cx)
            .rows
            .iter()
            .position(|model| model.id == self.model)
            .unwrap_or(0)
    }

    fn read_settings(&mut self, cx: &mut Context<Self>) {
        let data = self.preferences.read(cx);
        let settings = data.values().daemon;
        self.favorites_loaded = data.loaded;
        self.favorites = settings.models_favorites;
        self.hidden = settings
            .models_picker_hidden
            .iter()
            .map(ToString::to_string)
            .collect();
        self.last_used = data.loaded.then_some(settings.models_last_used);
        self.preference_error = (data.error_key == Some("models.favorites"))
            .then(|| data.error.clone())
            .flatten()
            .or_else(|| data.failures.get("Settings").cloned());
        cx.notify();
    }

    fn prepare_open(&mut self, cx: &mut Context<Self>) {
        self.recent = None;
        self.open = true;
        self.submenu = None;
        self.query.update(cx, |field, cx| field.set_text("", cx));
        let current = self.current(cx);
        self.tab = self
            .picker_view(
                None,
                "",
                Some(&CurrentModel {
                    id: &current.id,
                    harness: current.harness.as_str(),
                }),
                cx,
            )
            .shown;
        self.read_settings(cx);
        self.load(false, cx);
        self.recover_failed(cx);
    }

    pub fn open_recent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.activity.pointer();
        if !self.enabled {
            return;
        }
        let current = self.current(cx);
        let models = self.available_recents(&current, cx);
        self.recent_active = models
            .iter()
            .position(|model| model.id == current.id)
            .unwrap_or(0);
        self.open = false;
        self.submenu = None;
        self.recent = Some(models);
        self.read_settings(cx);
        self.recover_failed(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn available_recents(&self, current: &AgentModel, cx: &App) -> Vec<AgentModel> {
        let state = self.state(cx);
        recent_models(&self.recents, current, |id| {
            state.and_then(|state| state.find(id)).cloned()
        })
        .into_iter()
        .filter(|model| {
            self.harnesses(cx).contains(&model.harness)
                && state.is_some_and(|state| {
                    state
                        .models(&model.harness)
                        .iter()
                        .any(|item| item.id == model.id)
                })
        })
        .collect()
    }

    pub fn toggle_recent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recent.is_some() {
            self.dismiss(Some(window), cx);
        } else {
            self.open_recent(window, cx);
        }
    }

    pub fn restore_focus_to(&mut self, focus: FocusHandle) {
        self.restore = Some(focus);
    }

    pub fn attach(&mut self, trigger: AnchorSlot, beside: AnchorSlot) {
        self.anchor = trigger;
        self.row_anchor = beside;
    }

    pub fn beside(&self) -> Option<&Submenu> {
        self.open.then_some(self.submenu.as_ref()).flatten()
    }

    pub fn beside_surface(&self) -> AnchorSlot {
        self.flyout.clone()
    }

    pub fn open_beside(&mut self, submenu: Submenu, window: &mut Window, cx: &mut Context<Self>) {
        if self.beside() == Some(&submenu) {
            self.dismiss(Some(window), cx);
            return;
        }
        if !self.enabled {
            return;
        }
        self.prepare_open(cx);
        self.show_submenu(submenu, window, cx);
        if self.submenu.is_none() {
            self.open = false;
        }
        if matches!(self.submenu, Some(Submenu::Setting(_))) {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.is_open() {
            self.dismiss(None, cx);
        }
    }

    fn dismiss(&mut self, restore: Option<&mut Window>, cx: &mut Context<Self>) {
        let was_open = self.is_open();
        self.open = false;
        self.recent = None;
        self.submenu = None;
        if was_open && let (Some(window), Some(focus)) = (restore, &self.restore) {
            window.focus(focus, cx);
        }
        cx.notify();
    }

    fn pick_model(&mut self, model: &AgentModel, window: &mut Window, cx: &mut Context<Self>) {
        if !self.harnesses(cx).contains(&model.harness)
            || self.state(cx).is_none_or(|state| {
                !state
                    .models(&model.harness)
                    .iter()
                    .any(|item| item.id == model.id)
            })
        {
            return;
        }
        cx.emit(ModelPickerEvent::Model {
            harness: model.harness,
            model: model.id.clone(),
        });
        if self.inline {
            cx.notify();
            return;
        }
        self.dismiss(Some(window), cx);
    }

    fn pick_active_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self
            .list(cx)
            .rows
            .get(self.active_model)
            .map(|model| (*model).clone());
        if let Some(model) = model {
            self.pick_model(&model, window, cx);
        }
    }

    pub fn set_setting(&mut self, id: &str, value: &str, cx: &mut Context<Self>) {
        if self.settings_locked {
            return;
        }
        let mut values = self.values.clone();
        values.insert(id.to_owned(), value.to_owned());
        cx.emit(ModelPickerEvent::Settings(values));
    }

    fn pick_setting(&mut self, id: &str, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.set_setting(id, value, cx);
        self.dismiss(Some(window), cx);
    }

    fn toggle_favorite(&mut self, model: &AgentModel, cx: &mut Context<Self>) {
        let favorites = toggled_favorites(&self.favorites, model);
        self.write_favorites(favorites, cx);
    }

    fn select_tab(&mut self, tab: ModelPickerTab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.query.update(cx, |field, cx| field.set_text("", cx));
        self.active_model = 0;
        cx.notify();
    }

    fn show_submenu(&mut self, submenu: Submenu, window: &mut Window, cx: &mut Context<Self>) {
        self.activity.pointer();
        let current = self.current(cx);
        self.submenu = match submenu {
            Submenu::Models => {
                self.active_model = self.current_index(cx);
                window.focus(&self.query.focus_handle(cx), cx);
                Some(Submenu::Models)
            }
            Submenu::Setting(id) => picker_settings(&current)
                .into_iter()
                .find(|setting| setting.id == id && setting.kind == ModelSettingKind::Select)
                .map(|setting| {
                    let value = setting_value(setting, &self.values);
                    self.active_setting = setting
                        .options
                        .iter()
                        .position(|option| option.value == value)
                        .unwrap_or(0);
                    Submenu::Setting(setting.id.clone())
                }),
        };
        cx.notify();
    }

    fn submenu_setting(&self, cx: &App) -> Option<ModelSetting> {
        let Some(Submenu::Setting(id)) = &self.submenu else {
            return None;
        };
        self.current(cx)
            .settings
            .into_iter()
            .find(|setting| &setting.id == id)
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if (self.open || self.recent.is_some()) && matches!(key, "up" | "down") {
            self.activity.navigation();
        }
        if self.step_tab(key, window, cx) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let typing =
            self.query.focus_handle(cx).is_focused(window) || self.focus.is_focused(window);
        if self.open && !typing && matches!(key, "enter" | "space") {
            return;
        }
        if let Some(models) = self.recent.clone() {
            match key {
                "down" | "up" if !models.is_empty() => {
                    let len = models.len();
                    let step = if key == "down" { 1 } else { len - 1 };
                    self.recent_active = (self.recent_active + step) % len;
                }
                "enter" | "space" => {
                    if let Some(model) = models.get(self.recent_active) {
                        self.pick_model(model, window, cx);
                    }
                }
                "escape" => self.dismiss(Some(window), cx),
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if !self.open {
            return;
        }
        if self.submenu == Some(Submenu::Models) && matches!(key, "left" | "right" | "space") {
            return;
        }
        match (key, &self.submenu) {
            ("escape", _) => self.dismiss(Some(window), cx),
            ("down", Some(Submenu::Models)) => {
                let last = self.list(cx).rows.len().saturating_sub(1);
                self.active_model = (self.active_model + 1).min(last);
            }
            ("up", Some(Submenu::Models)) => {
                self.active_model = self.active_model.saturating_sub(1);
            }
            ("enter", Some(Submenu::Models)) => self.pick_active_model(window, cx),
            ("down", Some(Submenu::Setting(_))) => {
                let last = self
                    .submenu_setting(cx)
                    .map_or(0, |setting| setting.options.len().saturating_sub(1));
                self.active_setting = (self.active_setting + 1).min(last);
            }
            ("up", Some(Submenu::Setting(_))) => {
                self.active_setting = self.active_setting.saturating_sub(1)
            }
            ("enter", Some(Submenu::Setting(_))) => {
                if let Some(setting) = self.submenu_setting(cx)
                    && let Some(option) = setting.options.get(self.active_setting)
                {
                    self.pick_setting(&setting.id, &option.value, window, cx);
                }
            }
            ("left", Some(Submenu::Setting(_))) => self.dismiss(Some(window), cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for ModelPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let current = self.current(cx);
        if !self.inline {
            return div()
                .track_focus(&self.focus)
                .capture_key_down(cx.listener(Self::key))
                .children(self.render_beside(&theme, &current, cx));
        }
        let strip = self.render_strip(&theme, &current, cx);
        div()
            .relative()
            .children(minicode_ui::locator::surface(
                cx,
                "model-picker-menu",
                "Model selector",
            ))
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key))
            .flex()
            .flex_col()
            .min_h_0()
            .child(strip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, harness: &str, name: &str) -> AgentModel {
        serde_json::from_value(serde_json::json!({ "id": id, "harness": harness, "name": name }))
            .expect("a model")
    }

    #[test]
    fn an_unknown_id_shows_without_its_harness() {
        let unknown = resolve_model(None, HarnessId::new("codex"), "codex:gpt-9");
        assert_eq!(unknown.name, "gpt-9");
    }

    #[test]
    fn recent_models_keep_their_harness_add_the_current_one_and_stop_at_six() {
        let known: Vec<AgentModel> = (0..8)
            .map(|index| model(&format!("claude:m{index}"), "claude", &format!("M{index}")))
            .collect();
        let find = |id: &str| known.iter().find(|model| model.id == id).cloned();
        let choice = |harness: &str, model: &str| FavoriteModel {
            harness: HarnessId::new(harness),
            model: model.to_owned(),
        };
        let current = model("claude:now", "claude", "Now");
        let picked = recent_models(
            &[choice("codex", "claude:m0"), choice("claude", "claude:m1")],
            &current,
            find,
        );
        let ids: Vec<&str> = picked.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, ["claude:m1", "claude:now"]);
        let many: Vec<FavoriteModel> = (0..8)
            .map(|index| choice("claude", &format!("claude:m{index}")))
            .collect();
        assert_eq!(recent_models(&many, &current, find).len(), RECENT_LIMIT);
    }
}

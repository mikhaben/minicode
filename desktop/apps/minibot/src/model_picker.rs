mod browser;
mod card;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla, IntoElement,
    KeyDownEvent, ParentElement, Render, SharedString, Subscription, Window, div,
};
use minicode_app_client::rules::model_choice::{
    EffortTier, effort_and_fast, model_choice_label, trigger_name, with_setting,
};
use minicode_app_client::rules::models::{
    CurrentModel, ModelPickerTab, ModelPickerView, PickerList, model_id_name, model_picker_view,
};
use minicode_app_client::rules::remote_models::{find_remote_model, remote_settings};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::{AgentModel, HostModelCatalog};
use minicode_theme::MiniTokens;
use minicode_ui::popover::{AnchorSlot, Side};
use minicode_ui::{Field, FieldEvent, FieldKind, minibot_tokens};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelChoice {
    pub harness: HarnessId,
    pub model: String,
    pub values: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelPickerEvent {
    Model(AgentModel),
    Settings(BTreeMap<String, String>),
}

pub struct Face {
    pub harness: HarnessId,
    pub name: String,
    pub effort: Option<(String, EffortTier)>,
    pub fast: bool,
    pub label: String,
}

pub fn tier_ink(tier: EffortTier, t: &MiniTokens) -> Option<Hsla> {
    match tier {
        EffortTier::Plain => None,
        EffortTier::Extra => Some(t.accent),
        EffortTier::Ultracode => Some(t.ask),
        EffortTier::Ultrathink => Some(t.attn),
    }
}

pub struct ModelPicker {
    name: SharedString,
    side: Side,
    catalog: HostModelCatalog,
    harnesses: Vec<HarnessId>,
    choice: Option<ModelChoice>,
    enabled: bool,
    settings_locked: bool,
    card: bool,
    browsing: bool,
    option: Option<String>,
    tab: Option<HarnessId>,
    active: usize,
    query: Entity<Field>,
    anchor: AnchorSlot,
    surface: AnchorSlot,
    beside: AnchorSlot,
    focus: FocusHandle,
    browser_focus: FocusHandle,
    _query: Subscription,
}

impl EventEmitter<ModelPickerEvent> for ModelPicker {}

impl Focusable for ModelPicker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ModelPicker {
    pub fn new(name: impl Into<SharedString>, side: Side, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("Search models");
            field.set_placeholder("Search models", cx);
            field
        });
        let typed = cx.subscribe(&query, |picker: &mut Self, _, event, cx| match event {
            FieldEvent::Changed => {
                picker.active = 0;
                cx.notify();
            }
            FieldEvent::Submit => picker.pick_active(cx),
            FieldEvent::SubmitSecondary => {}
        });
        Self {
            name: name.into(),
            side,
            catalog: HostModelCatalog::default(),
            harnesses: Vec::new(),
            choice: None,
            enabled: true,
            settings_locked: false,
            card: false,
            browsing: false,
            option: None,
            tab: None,
            active: 0,
            query,
            anchor: AnchorSlot::default(),
            surface: AnchorSlot::default(),
            beside: AnchorSlot::default(),
            focus: cx.focus_handle(),
            browser_focus: cx.focus_handle(),
            _query: typed,
        }
    }

    pub fn part(&self, part: &str) -> SharedString {
        format!("{}-{part}", self.name).into()
    }

    pub fn holds(&self, catalog: &HostModelCatalog, harnesses: &[HarnessId]) -> bool {
        self.catalog == *catalog && self.harnesses == harnesses
    }

    pub fn set_models(
        &mut self,
        catalog: &HostModelCatalog,
        harnesses: &[HarnessId],
        cx: &mut Context<Self>,
    ) {
        if !self.holds(catalog, harnesses) {
            self.catalog = catalog.clone();
            self.harnesses = harnesses.to_vec();
            cx.notify();
        }
    }

    pub fn set_choice(&mut self, choice: Option<ModelChoice>, cx: &mut Context<Self>) {
        if self.choice != choice {
            self.choice = choice;
            cx.notify();
        }
    }

    pub fn lock_settings(&mut self, locked: bool, cx: &mut Context<Self>) {
        if self.settings_locked != locked {
            self.settings_locked = locked;
            if locked {
                self.option = None;
            }
            cx.notify();
        }
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            if !enabled {
                self.close(cx);
            }
            cx.notify();
        }
    }

    pub fn anchor(&self) -> AnchorSlot {
        self.anchor.clone()
    }

    pub fn is_open(&self) -> bool {
        self.card || self.browsing
    }

    pub fn current(&self) -> Option<AgentModel> {
        let choice = self.choice.as_ref()?;
        let listed = self
            .catalog
            .models
            .get(&choice.harness)
            .and_then(|models| find_remote_model(models, &choice.model));
        let mut current = listed.cloned().unwrap_or_else(|| AgentModel {
            id: choice.model.clone(),
            harness: choice.harness,
            name: model_id_name(&choice.model).to_owned(),
            native_id: None,
            provider: None,
            settings: Vec::new(),
            context_window: None,
        });
        current.settings = remote_settings(
            listed,
            choice.harness.as_str(),
            &choice.model,
            &choice.values,
        );
        Some(current)
    }

    pub fn values(&self) -> BTreeMap<String, String> {
        self.choice
            .as_ref()
            .map(|choice| choice.values.clone())
            .unwrap_or_default()
    }

    pub fn face(&self) -> Option<Face> {
        let current = self.current()?;
        let values = self.values();
        let (effort, fast) = effort_and_fast(&current, &values);
        Some(Face {
            harness: current.harness,
            name: trigger_name(&current).to_owned(),
            label: model_choice_label(&current, &values),
            effort,
            fast,
        })
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_open() {
            self.close(cx);
            return;
        }
        if !self.enabled {
            return;
        }
        if self.choice.is_some() {
            self.card = true;
            window.focus(&self.focus, cx);
            cx.notify();
        } else {
            self.open_browser(window, cx);
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.is_open() || self.option.is_some() {
            self.card = false;
            self.browsing = false;
            self.option = None;
            cx.notify();
        }
    }

    fn opening_tab(&self) -> Option<HarnessId> {
        match self.picker_view(None, "").shown {
            ModelPickerTab::Harness(harness) => Some(harness),
            ModelPickerTab::Favorites(_) => None,
        }
    }

    pub(crate) fn shown_tab(&self) -> Option<HarnessId> {
        self.tab
            .filter(|tab| self.harnesses.contains(tab))
            .or_else(|| self.opening_tab())
    }

    fn picker_view(&self, tab: Option<HarnessId>, query: &str) -> ModelPickerView<'_> {
        let current = self
            .choice
            .as_ref()
            .filter(|choice| self.harnesses.contains(&choice.harness))
            .map(|choice| CurrentModel {
                id: &choice.model,
                harness: choice.harness.as_str(),
            });
        model_picker_view(
            tab.map(ModelPickerTab::Harness).as_ref(),
            query,
            Some(&self.catalog),
            &self.harnesses,
            &[],
            current.as_ref(),
        )
    }

    fn browser_view(&self, cx: &App) -> ModelPickerView<'_> {
        self.picker_view(self.shown_tab(), self.query.read(cx).text())
    }

    pub(crate) fn searchable(&self) -> bool {
        self.picker_view(self.shown_tab(), "").searchable
    }

    fn list<'a>(&'a self, cx: &App) -> PickerList<'a> {
        self.browser_view(cx).list
    }

    fn current_index(&self, cx: &App) -> usize {
        let Some(choice) = &self.choice else {
            return 0;
        };
        self.list(cx)
            .rows
            .iter()
            .position(|model| model.id == choice.model && model.harness == choice.harness)
            .unwrap_or(0)
    }

    pub fn open_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        self.option = None;
        self.browsing = true;
        self.tab = self.opening_tab();
        self.query.update(cx, |field, cx| field.set_text("", cx));
        self.active = self.current_index(cx);
        self.focus_browser(window, cx);
        cx.notify();
    }

    fn focus_browser(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.searchable() {
            window.focus(&self.query.focus_handle(cx), cx);
        } else {
            window.focus(&self.browser_focus, cx);
        }
    }

    fn toggle_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.browsing {
            self.browsing = false;
            window.focus(&self.focus, cx);
            cx.notify();
        } else {
            self.open_browser(window, cx);
        }
    }

    fn select_tab(&mut self, tab: HarnessId, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = Some(tab);
        self.query.update(cx, |field, cx| field.set_text("", cx));
        self.active = self.current_index(cx);
        self.focus_browser(window, cx);
        cx.notify();
    }

    fn pick(&mut self, model: AgentModel, cx: &mut Context<Self>) {
        if !self.harnesses.contains(&model.harness)
            || self.catalog.errors.contains_key(&model.harness)
            || self
                .catalog
                .models
                .get(&model.harness)
                .is_none_or(|models| !models.iter().any(|item| item.id == model.id))
        {
            return;
        }
        self.close(cx);
        cx.emit(ModelPickerEvent::Model(model));
    }

    fn pick_active(&mut self, cx: &mut Context<Self>) {
        let model = self.list(cx).rows.get(self.active).copied().cloned();
        if let Some(model) = model {
            self.pick(model, cx);
        }
    }

    fn set_setting(&mut self, id: &str, value: &str, cx: &mut Context<Self>) {
        if self.settings_locked {
            return;
        }
        let Some(choice) = &mut self.choice else {
            return;
        };
        choice.values = with_setting(&choice.values, id, value);
        let values = choice.values.clone();
        cx.emit(ModelPickerEvent::Settings(values));
        cx.notify();
    }

    fn toggle_option(&mut self, id: String, cx: &mut Context<Self>) {
        self.browsing = false;
        self.option = if self.option.as_deref() == Some(id.as_str()) {
            None
        } else {
            Some(id)
        };
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        match key {
            "escape" if self.browsing && self.card => self.toggle_browser(window, cx),
            "escape" if self.option.is_some() => {
                self.option = None;
                window.focus(&self.focus, cx);
            }
            "escape" => self.close(cx),
            "down" if self.browsing => {
                let last = self.list(cx).rows.len().saturating_sub(1);
                self.active = (self.active + 1).min(last);
            }
            "up" if self.browsing => self.active = self.active.saturating_sub(1),
            "enter" if self.browsing && !self.query.focus_handle(cx).is_focused(window) => {
                self.pick_active(cx)
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for ModelPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = minibot_tokens(cx).clone();
        let card = if self.card {
            self.render_card(&t, cx)
        } else {
            None
        };
        let beside = if self.browsing {
            Some(self.render_browser(&t, cx))
        } else {
            self.render_option_menu(&t, cx)
        };
        div().children(card).children(beside)
    }
}

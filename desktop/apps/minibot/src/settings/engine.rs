use std::collections::BTreeMap;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, IntoElement, Render, Role,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use minicode_app_client::rules::model_availability::{
    Decision, Input, Preference, VisibleFallback, fallback_room, new_model_selection,
    resolve_model_availability,
};
use minicode_app_client::rules::models as rules;
use minicode_app_client::rules::new_chat::HARNESS_ORDER;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::{AgentModel, HostModelCatalog};
use minicode_connection::minicode_protocol::settings::{
    FallbackModel, LastUsedModel, ModelDefaults,
};
use minicode_theme::MiniTokens;
use minicode_ui::a11y::Named;
use minicode_ui::controls::{Toggle, ToggleLook};
use minicode_ui::popover::Side;
use minicode_ui::type_scale::{PX_14, TypeScaled};
use minicode_ui::{Icon, LucideIcon, harness_mark};

use super::cells::{brand, cell, cell_text, end, group, note, pressed_cell};
use super::{DefaultModel, action, dialog, ui};
use crate::model_picker::{ModelChoice, ModelPicker, ModelPickerEvent, tier_ink};
use crate::pressable::Pressable;

const MARK: f32 = 30.;
const END_ICON: f32 = 17.;
const BOLT: f32 = 14.;
const MORE: f32 = 32.;
pub const USE_LAST_USED: &str = "Use last used";
pub const SHOW_PICKER: &str = "Model picker in chat";

#[derive(Clone, Debug)]
pub enum EngineEvent {
    RetryConfigure,
    SameAsMini(bool),
    UseLastUsed(bool),
    ShowPicker(bool),
    Model {
        side: bool,
        model: AgentModel,
    },
    Settings {
        side: bool,
        values: BTreeMap<String, String>,
    },
    Backups(Vec<FallbackModel>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineDialog {
    Backup(usize),
}

pub struct Engine {
    pub unavailable: Option<String>,
    pub catalog_loaded: bool,
    pub catalog_error: Option<String>,
    pub settings_loaded: bool,
    pub settings_error: Option<String>,
    pub name: String,
    pub machine_name: String,
    pub dialog: Option<EngineDialog>,
    pub model: Option<AgentModel>,
    pub pinned: Option<DefaultModel>,
    pub show_picker: bool,
    pub side_model: Option<AgentModel>,
    pub same_as_mini: bool,
    pub side_settings: BTreeMap<String, String>,
    pub backups: Vec<FallbackModel>,
    pub backups_saving: bool,
    pub backups_error: Option<String>,
    pub catalog: HostModelCatalog,
    pub harnesses: Vec<HarnessId>,
    pub last_used: LastUsedModel,
    pub error: Option<String>,
    pub busy: bool,
    pub configure_uncertain: bool,
    main: Entity<ModelPicker>,
    side: Entity<ModelPicker>,
    add: Entity<ModelPicker>,
    backup_pickers: Vec<(Entity<ModelPicker>, Subscription)>,
    _pickers: Vec<Subscription>,
}

impl EventEmitter<EngineEvent> for Engine {}

fn choice_of(harness: HarnessId, model: &str, values: &BTreeMap<String, String>) -> ModelChoice {
    ModelChoice {
        harness,
        model: model.to_owned(),
        values: values.clone(),
    }
}

impl Engine {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let main = cx.new(|cx| ModelPicker::new("engine-model", Side::Bottom, cx));
        let side = cx.new(|cx| ModelPicker::new("side-model", Side::Bottom, cx));
        let add = cx.new(|cx| ModelPicker::new("add-backup", Side::Bottom, cx));
        let pickers = vec![
            cx.subscribe(&main, |_, _, event: &ModelPickerEvent, cx| {
                cx.emit(match event.clone() {
                    ModelPickerEvent::Model(model) => EngineEvent::Model { side: false, model },
                    ModelPickerEvent::Settings(values) => EngineEvent::Settings {
                        side: false,
                        values,
                    },
                })
            }),
            cx.subscribe(&side, |engine, _, event: &ModelPickerEvent, cx| {
                cx.emit(match event.clone() {
                    ModelPickerEvent::Model(model) => EngineEvent::Model { side: true, model },
                    ModelPickerEvent::Settings(values) => {
                        engine.side_settings = values.clone();
                        EngineEvent::Settings { side: true, values }
                    }
                })
            }),
            cx.subscribe(&add, |engine, _, event: &ModelPickerEvent, cx| {
                let room = engine.backup_room();
                if let ModelPickerEvent::Model(model) = event
                    && !engine.backups_saving
                    && rules::can_add_fallback(&room)
                    && !engine
                        .backups
                        .iter()
                        .any(|entry| entry.harness == model.harness && entry.model == model.id)
                {
                    let entry = rules::picked_fallback(model.harness, &model.id, None);
                    cx.emit(EngineEvent::Backups(rules::add_fallback(&room, entry)));
                }
            }),
        ];
        Self {
            unavailable: None,
            catalog_loaded: false,
            catalog_error: None,
            settings_loaded: false,
            settings_error: None,
            name: "Mini".into(),
            machine_name: String::new(),
            dialog: None,
            model: None,
            pinned: None,
            show_picker: true,
            side_model: None,
            same_as_mini: true,
            side_settings: BTreeMap::new(),
            backups: Vec::new(),
            backups_saving: false,
            backups_error: None,
            catalog: HostModelCatalog::default(),
            harnesses: Vec::new(),
            last_used: LastUsedModel::default(),
            error: None,
            busy: false,
            configure_uncertain: false,
            main,
            side,
            add,
            backup_pickers: Vec::new(),
            _pickers: pickers,
        }
    }

    pub fn picker_open(&self, cx: &App) -> bool {
        std::iter::once(&self.main)
            .chain([&self.side, &self.add])
            .chain(self.backup_pickers.iter().map(|(picker, _)| picker))
            .any(|picker| picker.read(cx).is_open())
    }

    pub fn layer_open(&self, cx: &App) -> bool {
        self.dialog.is_some() || self.picker_open(cx)
    }

    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dialog.take().is_some() {
            cx.notify();
            return true;
        }
        let open: Vec<Entity<ModelPicker>> = std::iter::once(self.main.clone())
            .chain([self.side.clone(), self.add.clone()])
            .chain(self.backup_pickers.iter().map(|(picker, _)| picker.clone()))
            .filter(|picker| picker.read(cx).is_open())
            .collect();
        for picker in &open {
            picker.update(cx, |picker, cx| picker.close(cx));
        }
        !open.is_empty()
    }

    pub fn main_picker(&self) -> &Entity<ModelPicker> {
        &self.main
    }

    fn sync_pickers(&mut self, cx: &mut Context<Self>) {
        let main = self.pinned.as_ref().and_then(|pinned| {
            self.effective(pinned.harness, &pinned.model, &pinned.model_settings)
        });
        let side = self
            .side_model
            .as_ref()
            .filter(|_| !self.same_as_mini)
            .and_then(|model| self.effective(model.harness, &model.id, &self.side_settings));
        let main_substitute =
            self.pinned
                .as_ref()
                .zip(main.as_ref())
                .is_some_and(|(raw, effective)| {
                    raw.harness != effective.harness || raw.model != effective.model
                });
        let side_substitute =
            self.side_model
                .as_ref()
                .zip(side.as_ref())
                .is_some_and(|(raw, effective)| {
                    raw.harness != effective.harness || raw.id != effective.model
                });
        let visible = self.visible_backups();
        while self.backup_pickers.len() < visible.len() {
            let index = self.backup_pickers.len();
            let picker = cx.new(|cx| ModelPicker::new(format!("backup-{index}"), Side::Bottom, cx));
            let events = cx.subscribe(&picker, move |engine, _, event: &ModelPickerEvent, cx| {
                engine.backup_picked(index, event, cx)
            });
            self.backup_pickers.push((picker, events));
        }
        self.backup_pickers.truncate(visible.len());
        let (catalog, harnesses) = (&self.catalog, &self.harnesses);
        for (picker, choice, on, lock) in [
            (&self.main, main, true, main_substitute),
            (&self.side, side, true, side_substitute),
            (&self.add, None, !self.backups_saving, false),
        ] {
            picker.update(cx, |picker, cx| {
                picker.set_models(catalog, harnesses, cx);
                picker.set_choice(choice, cx);
                picker.set_enabled(on, cx);
                picker.lock_settings(lock, cx);
            });
        }
        for ((picker, _), row) in self.backup_pickers.iter().zip(&visible) {
            let backup = &row.entry;
            let choice = choice_of(backup.harness, &backup.model, &backup.model_settings);
            picker.update(cx, |picker, cx| {
                picker.set_models(catalog, harnesses, cx);
                picker.set_choice(Some(choice), cx);
            });
        }
    }

    fn effective(
        &self,
        harness: HarnessId,
        model: &str,
        values: &BTreeMap<String, String>,
    ) -> Option<ModelChoice> {
        let preference = Preference {
            harness,
            model: Some(model.to_owned()),
            model_settings: values.clone(),
            runtime_mode: None,
        };
        let selection =
            new_model_selection(&ModelDefaults::default(), &self.last_used, &[preference]);
        let result = resolve_model_availability(&Input {
            catalog: self.catalog.clone(),
            hidden: HARNESS_ORDER
                .into_iter()
                .filter(|id| !self.harnesses.contains(id))
                .collect(),
            selection,
            ..Default::default()
        });
        match result.selection {
            Decision::Chosen { effective, .. } => Some(choice_of(
                effective.harness,
                &effective.model,
                &effective.model_settings,
            )),
            _ => None,
        }
    }

    fn visible_backups(&self) -> Vec<VisibleFallback> {
        resolve_model_availability(&Input {
            catalog: self.catalog.clone(),
            fallbacks: self.backups.clone(),
            ..Default::default()
        })
        .fallbacks
    }

    fn backup_room(&self) -> Vec<FallbackModel> {
        fallback_room(&self.backups, &self.visible_backups())
    }

    fn backup_picked(&mut self, index: usize, event: &ModelPickerEvent, cx: &mut Context<Self>) {
        let Some(row) = self.visible_backups().get(index).map(|row| row.raw_index) else {
            return;
        };
        let index = row;
        let backups = match event {
            ModelPickerEvent::Model(model) => {
                let entry =
                    rules::picked_fallback(model.harness, &model.id, self.backups.get(index));
                rules::replace_fallback(&self.backups, index, entry)
            }
            ModelPickerEvent::Settings(values) => {
                let mut backups = self.backups.clone();
                backups[index].model_settings = values.clone();
                backups
            }
        };
        cx.emit(EngineEvent::Backups(backups));
    }

    fn model_row(
        &self,
        id: SharedString,
        picker: &Entity<ModelPicker>,
        label: &str,
        t: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let face = picker.read(cx).face();
        let anchor = picker.read(cx).anchor();
        let name = face
            .as_ref()
            .map_or_else(String::new, |face| face.name.clone());
        let spoken = face
            .as_ref()
            .map_or_else(String::new, |face| face.label.clone());
        let opener = picker.clone();
        pressed_cell(id, format!("{label}: {spoken}"), t)
            .child(anchor.probe())
            .children(
                face.as_ref()
                    .map(|face| brand(harness_mark(&face.harness, px(MARK), t.ink), t)),
            )
            .child(cell_text(name, None, t))
            .child(
                end(t)
                    .children(face.as_ref().and_then(|face| face.effort.clone()).map(
                        |(effort, tier)| {
                            div()
                                .text_step(PX_14)
                                .text_color(tier_ink(tier, t).unwrap_or(t.ink2))
                                .child(effort)
                        },
                    ))
                    .children(
                        face.as_ref()
                            .filter(|face| face.fast)
                            .map(|_| Icon::new(LucideIcon::Zap, px(BOLT), t.accent)),
                    )
                    .child(Icon::new(LucideIcon::ChevronsUpDown, px(END_ICON), t.ink3)),
            )
            .on_click(cx.listener(move |_, _, window, cx| {
                opener.update(cx, |picker, cx| picker.toggle(window, cx));
            }))
    }

    fn toggle_row(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        on: bool,
        disabled: bool,
        cx: &mut Context<Self>,
        event: fn(bool) -> EngineEvent,
    ) -> gpui::Stateful<gpui::Div> {
        let t = minicode_ui::minibot_tokens(cx).clone();
        let t = &t;
        let label = label.into();
        let entity = cx.entity();
        cell(format!("{id}-row"), t)
            .child(cell_text(label.clone(), None, t))
            .child(
                Toggle::new(id, label, on, ToggleLook::minibot(t))
                    .disabled(disabled)
                    .on_change(move |on, _, cx| entity.update(cx, |_, cx| cx.emit(event(on)))),
            )
    }

    fn backup_row(
        &self,
        index: usize,
        t: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let (picker, _) = self.backup_pickers.get(index)?;
        let more_id = SharedString::from(format!("backup-more-{index}"));
        let hover = t.sunk;
        let more = div()
            .id(more_id.clone())
            .debug_selector({
                let id = more_id.clone();
                move || id.to_string()
            })
            .named(Role::Button, format!("Backup {} actions", index + 1))
            .pressable(t)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(MORE))
            .rounded_full()
            .cursor_pointer()
            .hover(move |button| button.bg(hover))
            .on_click(cx.listener(move |engine, _, _, cx| {
                cx.stop_propagation();
                if !engine.backups_saving {
                    engine.dialog = Some(EngineDialog::Backup(index));
                    cx.notify();
                }
            }))
            .child(Icon::new(LucideIcon::Ellipsis, px(END_ICON), t.ink3));
        Some(
            self.model_row(
                format!("backup-{index}").into(),
                picker,
                &format!("Backup {}", index + 1),
                t,
                cx,
            )
            .when(self.backups_saving, |row| row.opacity(0.5))
            .child(more),
        )
    }

    fn dialog_view(
        &self,
        t: &MiniTokens,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let EngineDialog::Backup(index) = self.dialog?;
        let visible = self.visible_backups();
        if index >= visible.len() {
            return None;
        }
        let entity = cx.entity();
        let changes: Vec<rules::FallbackAction> = rules::fallback_actions(index, visible.len())
            .into_iter()
            .filter(|change| *change != rules::FallbackAction::Change)
            .collect();
        let picks = changes
            .iter()
            .map(|change| {
                let (key, label) = fallback_label(*change);
                dialog::Pick {
                    id: format!("backup-{key}-{index}").into(),
                    label: label.into(),
                    note: None,
                    selected: false,
                }
            })
            .collect();
        let card = dialog::choice(
            "backup-actions",
            format!("Backup {}", index + 1),
            picks,
            t,
            std::rc::Rc::new(move |picked, _, cx| {
                let change = changes[picked];
                entity.update(cx, |this, cx| {
                    this.dialog = None;
                    let visible = this
                        .visible_backups()
                        .into_iter()
                        .map(|row| row.raw_index)
                        .collect::<Vec<_>>();
                    let target = match change {
                        rules::FallbackAction::Remove => None,
                        rules::FallbackAction::Up => Some(index.wrapping_sub(1)),
                        rules::FallbackAction::Down => Some(index + 1),
                        rules::FallbackAction::Change => return,
                    };
                    let next =
                        minicode_app_client::rules::model_availability::edit_visible_fallback(
                            &this.backups,
                            &visible,
                            index,
                            target,
                        );
                    cx.emit(EngineEvent::Backups(next));
                    cx.notify();
                });
            }),
            cx.listener(|this, _, _, cx| {
                this.dismiss_dialog(cx);
            }),
        );
        let entity = cx.entity();
        Some(dialog::layer(card, t, window, cx, move |_, cx| {
            entity.update(cx, |this, cx| {
                this.dismiss_dialog(cx);
            })
        }))
    }
}

fn fallback_label(change: rules::FallbackAction) -> (&'static str, &'static str) {
    match change {
        rules::FallbackAction::Change => ("change", "Change model"),
        rules::FallbackAction::Up => ("up", "Move up"),
        rules::FallbackAction::Down => ("down", "Move down"),
        rules::FallbackAction::Remove => ("remove", "Remove"),
    }
}

impl Render for Engine {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = minicode_ui::minibot_tokens(cx).clone();
        if let Some(message) = self
            .unavailable
            .as_ref()
            .or(self.settings_error.as_ref())
            .or(self.catalog_error.as_ref())
        {
            return ui::state("engine-unavailable", message.clone(), None, &t);
        }
        if self.model.is_none() || !self.catalog_loaded || !self.settings_loaded {
            return ui::reading(
                "engine-reading",
                format!("Reading {}’s engine on {}", self.name, self.machine_name),
                &t,
            );
        }
        self.sync_pickers(cx);
        let reuse = self.pinned.is_none();
        let mut main = vec![self.toggle_row(
            "use-last-used",
            USE_LAST_USED,
            reuse,
            self.busy,
            cx,
            EngineEvent::UseLastUsed,
        )];
        if !reuse {
            let main_picker = self.main.clone();
            main.push(self.model_row("engine-model".into(), &main_picker, "Default model", &t, cx));
        }
        let chat = [self.toggle_row(
            "show-model-picker",
            SHOW_PICKER,
            self.show_picker,
            false,
            cx,
            EngineEvent::ShowPicker,
        )];
        let mut side = vec![self.toggle_row(
            "same-as-mini",
            format!("Same as {}", self.name),
            self.same_as_mini,
            self.busy,
            cx,
            EngineEvent::SameAsMini,
        )];
        if !self.same_as_mini && self.side_model.is_some() {
            let side_picker = self.side.clone();
            side.push(self.model_row("side-model".into(), &side_picker, "Side chat model", &t, cx));
        }
        let mut backups: Vec<_> = (0..self.backup_pickers.len())
            .filter_map(|index| self.backup_row(index, &t, cx))
            .collect();
        let room = self.backup_room();
        let can_add = !self.backups_saving && rules::can_add_fallback(&room);
        let add = self.add.clone();
        backups.push(
            pressed_cell("add-backup", "Add backup model", &t)
                .when(!can_add, |row| row.opacity(0.6))
                .child(self.add.read(cx).anchor().probe())
                .child(brand(
                    Icon::new(LucideIcon::Plus, px(END_ICON), t.ink).into_any_element(),
                    &t,
                ))
                .child(cell_text(
                    "Add backup model",
                    rules::fallback_limit_text(&room).map(Into::into),
                    &t,
                ))
                .on_click(cx.listener(move |engine, _, window, cx| {
                    if !engine.backups_saving && rules::can_add_fallback(&engine.backup_room()) {
                        add.update(cx, |picker, cx| picker.open_browser(window, cx));
                    }
                })),
        );
        let overlay = self.dialog_view(&t, window, cx);
        let pickers: Vec<AnyElement> = [self.main.clone(), self.side.clone(), self.add.clone()]
            .into_iter()
            .chain(self.backup_pickers.iter().map(|(picker, _)| picker.clone()))
            .map(IntoElement::into_any_element)
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(group(Some("Default model".into()), main, &t))
            .child(group(None, chat, &t))
            .child(group(Some("Side chats".into()), side, &t))
            .child(group(Some("Backup models".into()), backups, &t))
            .children(
                self.backups_error
                    .iter()
                    .chain(self.error.iter())
                    .map(|error| note(error.clone(), &t)),
            )
            .when(self.configure_uncertain, |view| {
                view.child(
                    action("retry-engine-model", "Retry", &t)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(EngineEvent::RetryConfigure))),
                )
            })
            .children(pickers)
            .children(overlay)
            .into_any_element()
    }
}

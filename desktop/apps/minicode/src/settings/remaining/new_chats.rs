#[cfg(test)]
#[path = "new_chats_tests.rs"]
mod tests;

use minicode_app_core::machine_settings::Data;
use crate::fallback_chain::{FallbackChain, FallbackChanged};
use crate::model_picker::{ModelPicker, ModelPickerEvent};
use gpui::{
    App, AppContext, Context, Entity, IntoElement, Render, Subscription, Window, div, prelude::*,
    px,
};
use minicode_app_client::rules::{
    catalog::HARNESSES,
    models,
    settings::{auto_archive_choices, auto_archive_label},
};
use minicode_connection::minicode_protocol::{
    HarnessId,
    sessions::{AgentModel, HostModelCatalog, RuntimeMode},
    settings::{FallbackModel, ModelDefaults, SettingChange},
};
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_ui::Button;
use minicode_ui::controls::{Select, SelectLook, SettingsGroup, SettingsRow};
use minicode_ui::popover::Side;
use std::collections::BTreeMap;

const SESSION_KEYS: [&str; 3] = [
    "sessions.idleCompaction",
    "sessions.autoResumeAtReset",
    "sessions.autoArchiveDays.minicode",
];

fn with_refusal(row: SettingsRow, key: &str, data: &Entity<Data>, cx: &App) -> SettingsRow {
    let data = data.read(cx);
    match &data.error {
        Some(error) if data.error_key == Some(key) => {
            row.below(super::error(error.clone(), cx).debug_selector(|| format!("{key}-refusal")))
        }
        _ => row,
    }
}

pub struct NewChats {
    pub(in crate::settings) reveal: crate::settings::search::Reveal,
    data: Entity<Data>,
    catalogs: Entity<ModelCatalogs>,
    catalog: Option<HostModelCatalog>,
    reading: bool,
    access: Entity<crate::access_picker::AccessPicker>,
    _access: Subscription,
    primary: Entity<ModelPicker>,
    chain: Entity<FallbackChain>,
    _pickers: Vec<Subscription>,
    _catalog: Subscription,
    _data: Subscription,
}

impl NewChats {
    pub fn new(data: Entity<Data>, cx: &mut Context<Self>) -> Self {
        let watched = cx.observe(&data, |page: &mut Self, _, cx| {
            page.sync_access(cx);
            page.sync_pickers(cx);
            cx.notify();
        });
        let access =
            cx.new(|cx| crate::access_picker::AccessPicker::new(RuntimeMode::Supervised, None, cx));
        let access_changed = cx.subscribe(
            &access,
            |page: &mut Self, _, picked: &crate::access_picker::AccessPicked, cx| {
                if page.data.read(cx).disabled("models.defaults", cx) {
                    return;
                }
                let mut defaults = page.data.read(cx).values().daemon.models_defaults;
                if defaults.default_harness.is_none()
                    || page
                        .choice(cx)
                        .is_some_and(|start| page.editing_preference(&start, cx))
                {
                    defaults.runtime_mode = Some(picked.0);
                    page.set(SettingChange::ModelsDefaults(defaults), cx);
                }
            },
        );
        let catalogs = ModelCatalogs::shared(cx);
        let catalog_watch = cx.observe(&catalogs, |page: &mut Self, _, cx| {
            page.sync_catalog(cx);
        });
        let machine = data.read(cx).machine.clone();
        let primary = Self::picker(&machine, "new-chat", cx);
        let primary_events = cx.subscribe(&primary, |page, _, event: &ModelPickerEvent, cx| {
            page.picked(event, cx)
        });
        let chain = cx.new(|_| FallbackChain::new(machine.clone(), "fallback"));
        let chain_events = cx.subscribe(&chain, |page, _, changed: &FallbackChanged, cx| {
            page.set(SettingChange::ModelsFallbacks(changed.0.clone()), cx)
        });
        let mut page = Self {
            reveal: Default::default(),
            data,
            catalogs,
            catalog: None,
            reading: false,
            access,
            _access: access_changed,
            primary,
            chain,
            _pickers: vec![primary_events, chain_events],
            _catalog: catalog_watch,
            _data: watched,
        };
        let machine = page.data.read(cx).machine.clone();
        page.catalogs.update(cx, |catalogs, cx| {
            catalogs.ensure(&machine.machines, &machine.id, cx);
        });
        page.sync_catalog(cx);
        page.sync_pickers(cx);
        page
    }

    fn picker(
        machine: &crate::machine::Machine,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Entity<ModelPicker> {
        let (machine, name) = (machine.clone(), name.to_owned());
        cx.new(|cx| {
            let mut picker =
                ModelPicker::new(machine, None, HarnessId::new("claude"), String::new(), cx);
            picker.name_card(name, Side::Bottom);
            picker
        })
    }

    fn sync_pickers(&mut self, cx: &mut Context<Self>) {
        let data = self.data.read(cx);
        let list = data.values().daemon.models_fallbacks;
        let (primary_off, backup_off) = (
            data.disabled("models.defaults", cx) || self.reading,
            data.disabled("models.fallbacks", cx) || self.reading,
        );
        if let Some(start) = self.choice(cx) {
            let substitute = !self.editing_preference(&start, cx);
            let choice = start.choice;
            self.primary.update(cx, |picker, cx| {
                picker.set_choice(choice.harness, choice.model, choice.model_settings, cx);
                picker.set_enabled(!primary_off, cx);
                picker.lock_settings(substitute, cx);
            });
        }
        let offered = self.offered();
        self.chain
            .update(cx, |chain, cx| chain.sync(list, offered, backup_off, cx));
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let machine = self.data.read(cx).machine.clone();
        self.catalogs.update(cx, |catalogs, cx| {
            catalogs.load(&machine.machines, &machine.id, None, &HARNESSES, true, cx);
        });
        self.sync_catalog(cx);
    }

    fn sync_catalog(&mut self, cx: &mut Context<Self>) {
        let machine = &self.data.read(cx).machine.id;
        let catalogs = self.catalogs.read(cx);
        if let Some(state) = catalogs.state(machine, None) {
            use minicode_app_client::rules::model_availability::{
                Input, Selection, resolve_model_availability,
            };
            self.reading = !state.settled(&HARNESSES);
            self.catalog = (HARNESSES
                .iter()
                .any(|harness| state.phase(harness) == models::CatalogPhase::Ready)
                || !state.catalog.models.is_empty())
            .then(|| {
                let mut catalog = state.catalog.clone();
                catalog.models =
                    resolve_model_availability(&Input::from_state(state, Selection::Offers)).models;
                catalog
            });
        }
        self.sync_access(cx);
        self.sync_pickers(cx);
        cx.notify();
    }

    fn sync_access(&mut self, cx: &mut Context<Self>) {
        if let Some(start) = self.choice(cx) {
            self.access
                .update(cx, |access, cx| access.set(start.access, false, cx));
        }
    }

    fn set(&self, change: SettingChange, cx: &mut Context<Self>) {
        self.data.update(cx, |data, cx| data.set(change, cx));
    }

    fn fix(
        &self,
        harness: HarnessId,
        model: String,
        settings: BTreeMap<String, String>,
        mode: RuntimeMode,
        cx: &mut Context<Self>,
    ) {
        self.set(
            SettingChange::ModelsDefaults(ModelDefaults {
                default_harness: Some(harness),
                default_models: BTreeMap::from([(harness, model)]),
                default_model_settings: BTreeMap::from([(harness, settings)]),
                runtime_mode: Some(mode),
            }),
            cx,
        );
    }

    fn offered(&self) -> Vec<AgentModel> {
        self.catalog
            .as_ref()
            .map(|catalog| {
                minicode_app_client::rules::new_chat::HARNESS_ORDER
                    .iter()
                    .filter(|&harness| !catalog.errors.contains_key(harness))
                    .flat_map(|harness| catalog.models.get(harness).into_iter().flatten().cloned())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn editing_preference(&self, start: &crate::new_session::Start, cx: &gpui::App) -> bool {
        let defaults = self.data.read(cx).values().daemon.models_defaults;
        defaults.default_harness == Some(start.choice.harness)
            && defaults
                .default_models
                .get(&start.choice.harness)
                .is_none_or(|model| model == &start.choice.model)
    }

    fn choice(&self, cx: &gpui::App) -> Option<crate::new_session::Start> {
        let settings = self.data.read(cx).values().daemon;
        let machine = &self.data.read(cx).machine.id;
        let pending = self.catalogs.read(cx).state(machine, None).map_or_else(
            || HARNESSES.to_vec(),
            |state| {
                HARNESSES
                    .into_iter()
                    .filter(|harness| !state.settled(&[*harness]))
                    .collect()
            },
        );
        self.catalog.as_ref().and_then(|catalog| {
            crate::new_session::start_from(
                &settings.models_defaults,
                &settings.models_last_used,
                &settings.models_picker_hidden,
                catalog,
                pending,
            )
        })
    }

    fn picked(&mut self, event: &ModelPickerEvent, cx: &mut Context<Self>) {
        let Some(start) = self.choice(cx) else {
            return;
        };
        let editing_preference = self.editing_preference(&start, cx);
        let settings = self.data.read(cx).values().daemon;
        let defaults = settings.models_defaults;
        let stored_access = minicode_app_client::rules::new_chat::new_chat_access(
            &defaults,
            &settings.models_last_used,
        );
        let current = FallbackModel {
            harness: start.choice.harness,
            model: start.choice.model,
            model_settings: start.choice.model_settings,
        };
        let next = match event {
            ModelPickerEvent::Model { harness, model } => FallbackModel {
                harness: *harness,
                model: model.clone(),
                model_settings: self
                    .offered()
                    .into_iter()
                    .find(|offered| offered.harness == *harness && offered.id == *model)
                    .map(|offered| {
                        let stored = defaults
                            .default_model_settings
                            .get(harness)
                            .cloned()
                            .unwrap_or_default();
                        models::project_model_settings(&offered.settings, &stored)
                    })
                    .unwrap_or_default(),
            },
            ModelPickerEvent::Settings(values) => {
                if !editing_preference {
                    return;
                }
                FallbackModel {
                    model_settings: values.clone(),
                    ..current
                }
            }
        };
        self.fix(
            next.harness,
            next.model,
            next.model_settings,
            stored_access,
            cx,
        );
    }
}

impl Render for NewChats {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = self.data.read(cx);
        let settings = data.values().daemon;
        let loaded = data.loaded;
        let machine = data.machine.clone();
        let disabled =
            data.disabled("models.defaults", cx) || self.reading || self.catalog.is_none();
        let backup_disabled = data.disabled("models.fallbacks", cx) || self.reading;
        let idle_disabled = data.disabled("sessions.idleCompaction", cx);
        let auto_resume_disabled = data.disabled("sessions.autoResumeAtReset", cx);
        let archive_disabled = data.disabled("sessions.autoArchiveDays.minicode", cx);
        let mut page = div()
            .flex()
            .flex_col()
            .gap(px(32.))
            .children(super::state_text(&machine, loaded, cx).map(|state| div().child(state)));
        let mut group = SettingsGroup::new(super::look(cx)).title("New chats");
        if !loaded {
            return page.child(group).child(if super::online(&machine, cx) {
                "Loading settings…"
            } else {
                ""
            });
        }
        if self.catalog.is_none() {
            page = page
                .child(if self.reading {
                    "Loading models…"
                } else {
                    "Could not read models"
                })
                .child(
                    Button::secondary("retry-models", "Retry")
                        .disabled(self.reading || !super::online(&machine, cx))
                        .on_click(cx.listener(|page, _, _, cx| page.load(cx))),
                );
        }
        let reuse =
            minicode_app_client::rules::new_chat::reuses_last_used(&settings.models_defaults);
        let choice = self.choice(cx);
        group = group.row(super::toggle(
            &self.reveal,
            "reuse-last-used",
            "Reuse last used",
            reuse,
            data.disabled("models.defaults", cx),
            cx,
            |page, on, cx| {
                if on {
                    page.set(SettingChange::ModelsDefaults(ModelDefaults::default()), cx);
                } else {
                    let last = page.data.read(cx).values().daemon.models_last_used;
                    let mode = minicode_app_client::rules::new_chat::new_chat_access(
                        &ModelDefaults::default(),
                        &last,
                    );
                    if let Some((harness, model)) = last.harness.zip(last.model) {
                        page.fix(
                            harness,
                            model,
                            last.settings_by_harness
                                .get(&harness)
                                .cloned()
                                .unwrap_or_default(),
                            mode,
                            cx,
                        );
                    } else {
                        page.set(
                            SettingChange::ModelsDefaults(ModelDefaults {
                                runtime_mode: Some(mode),
                                ..Default::default()
                            }),
                            cx,
                        );
                    }
                }
            },
        ));
        if !reuse {
            let theme = *minicode_ui::theme(cx);
            let (button, card) = self.primary.update(cx, |picker, cx| {
                (
                    picker.render_model_button(&theme, window, cx),
                    picker.render_model_card(&theme, window, cx),
                )
            });
            let mut controls = div()
                .flex()
                .items_center()
                .gap_2()
                .children(button)
                .child(self.primary.clone())
                .children(card);
            if let Some(start) = choice.clone() {
                controls = if disabled
                    || settings.models_defaults.default_harness.is_some()
                        && !self.editing_preference(&start, cx)
                {
                    controls.child(
                        Button::secondary(
                            "new-chat-access",
                            minicode_app_client::rules::labels::runtime_mode_label(start.access),
                        )
                        .icon(crate::access_picker::mode_icon(start.access))
                        .disabled(true),
                    )
                } else {
                    controls.child(self.access.clone())
                };
            }
            group = group.row(self.reveal.row(
                "new-chat-model",
                SettingsRow::new("Model"),
                controls,
                cx,
            ));
        }
        let backups = settings.models_fallbacks;
        let primary = choice.map(|start| FallbackModel {
            harness: start.choice.harness,
            model: start.choice.model,
            model_settings: start.choice.model_settings,
        });
        let candidates: Vec<_> = self
            .offered()
            .into_iter()
            .map(|model| FallbackModel {
                harness: model.harness,
                model: model.id,
                model_settings: BTreeMap::new(),
            })
            .collect();
        let page_entity = cx.weak_entity();
        let add = crate::fallback_chain::add_fallback_control(
            "add-fallback",
            &backups,
            &candidates,
            primary.as_ref(),
            backup_disabled,
            move |list, _, cx| {
                let _ = page_entity.update(cx, |page, cx| {
                    page.set(SettingChange::ModelsFallbacks(list), cx)
                });
            },
        );
        let mut fallback = SettingsGroup::new(super::look(cx))
            .title("Fallback models")
            .action(add);
        fallback = if backups.is_empty() {
            fallback.empty("No fallback models")
        } else {
            fallback.child(self.chain.clone())
        };
        let days = settings.sessions_auto_archive_days_minicode;
        let weak = cx.weak_entity();
        let [idle_key, resume_key, archive_key] = SESSION_KEYS;
        let sessions = SettingsGroup::new(super::look(cx))
            .title("Sessions")
            .row(with_refusal(
                super::toggle(
                    &self.reveal,
                    "idle-compaction",
                    "Idle compaction",
                    settings.sessions_idle_compaction,
                    idle_disabled,
                    cx,
                    |page, on, cx| page.set(SettingChange::SessionsIdleCompaction(on), cx),
                )
                .description(
                    "Compact sessions on this machine after 50 minutes of inactivity, when safe.",
                ),
                idle_key,
                &self.data,
                cx,
            ))
            .row(with_refusal(
                super::toggle(
                    &self.reveal,
                    "auto-resume-at-reset",
                    "Resume automatically at reset",
                    settings.sessions_auto_resume_at_reset,
                    auto_resume_disabled,
                    cx,
                    |page, on, cx| page.set(SettingChange::SessionsAutoResumeAtReset(on), cx),
                ),
                resume_key,
                &self.data,
                cx,
            ))
            .row(with_refusal(
                self.reveal.row(
                    "auto-archive",
                    SettingsRow::new("Auto-archive after"),
                    Select::new(
                        "auto-archive",
                        "Auto-archive after",
                        auto_archive_choices(days)
                            .into_iter()
                            .map(|days| (days, auto_archive_label(days).into()))
                            .collect(),
                        days,
                        SelectLook::minicode(minicode_ui::theme(cx)),
                    )
                    .disabled(archive_disabled)
                    .on_change(move |days, _, cx| {
                        let _ = weak.update(cx, |page, cx| {
                            page.set(SettingChange::SessionsAutoArchiveDaysMinicode(*days), cx)
                        });
                    }),
                    cx,
                ),
                archive_key,
                &self.data,
                cx,
            ));
        page = page
            .child(group)
            .child(self.reveal.control("fallback-models", fallback, cx))
            .child(sessions);
        page
    }
}

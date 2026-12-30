use std::collections::BTreeMap;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Role, StatefulInteractiveElement, Styled, Subscription, div, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::labels::harness_title;
use minicode_app_client::rules::model_availability::{
    Action, BoundFacts, Decision, Input, Preference, Selection, failed_first_start,
    model_auth_required, resolve_model_availability,
};
use minicode_app_client::rules::models::{
    CatalogPhase, ModelPick, last_model_pick, preferred_model_settings,
};
use minicode_app_client::rules::new_chat::NewChatChoice;
use minicode_app_client::rules::requests::running_turn_harness;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::{
    HostSession, RuntimeMode, SessionConfigureParams, SessionStatus, SessionsConfigure,
};
use minicode_connection::minicode_protocol::settings::{
    FavoriteModel, LastUsedModel, SettingChange, SettingKey, SettingsGet, SettingsGetParams,
    SettingsSet, SettingsSetParams,
};
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_theme::Theme;

use super::{Composer, ComposerEvent};
use crate::access_picker::{AccessPicked, AccessPicker, PlainLabels};
use crate::model_picker::{ModelPicker, ModelPickerEvent, resolve_model};
use minicode_app_core::problem::problem;
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};

pub const LOADING_MODELS: &str = "Loading models…";
pub const RETRY: &str = "Retry";

pub fn models_unavailable(harness: &HarnessId) -> String {
    format!(
        "{} models unavailable",
        harness_title(harness).unwrap_or(harness.as_str())
    )
}

const STATUS_GAP: f32 = 8.;
const STATUS_PAD_X: f32 = 8.;
const STATUS_TEXT: TextStep = PX_12;
const HARNESS_SWITCH_GAP: f32 = 8.;
const HARNESS_SWITCH_TEXT: TextStep = PX_12;

struct Followed {
    project_id: Option<String>,
    session_id: Option<String>,
    harness: HarnessId,
    model: String,
    values: BTreeMap<String, String>,
    runtime_mode: RuntimeMode,
    busy: bool,
}

pub(super) struct ModelBar {
    picker: Entity<ModelPicker>,
    access: Entity<AccessPicker>,
    _access: Subscription,
    project_id: Option<String>,
    session_id: Option<String>,
    harness: HarnessId,
    model: String,
    values: BTreeMap<String, String>,
    runtime_mode: RuntimeMode,
    phase: Option<CatalogPhase>,
    auth_required: bool,
    first_refusal: Option<String>,
    substitute: bool,
    harness_switch: Option<String>,
    _events: Subscription,
    _picker: Subscription,
    _catalog: Subscription,
}

pub(super) type FollowedModel = (
    Option<String>,
    Option<String>,
    HarnessId,
    String,
    BTreeMap<String, String>,
    RuntimeMode,
);

impl Composer {
    pub(super) fn followed_model(&self) -> Option<FollowedModel> {
        self.model_bar.as_ref().map(|bar| {
            (
                bar.project_id.clone(),
                bar.session_id.clone(),
                bar.harness,
                bar.model.clone(),
                bar.values.clone(),
                bar.runtime_mode,
            )
        })
    }

    pub(super) fn follow_model(&mut self, host: &HostSession, cx: &mut Context<Self>) {
        let session = &host.session;
        self.follow_bar(
            Followed {
                project_id: Some(host.project_id.clone()),
                session_id: Some(session.id.clone()),
                harness: session.harness,
                model: session.model.clone(),
                values: session.model_settings.clone(),
                runtime_mode: session.runtime_mode,
                busy: host.status == SessionStatus::Running,
            },
            cx,
        );
        if let Some(bar) = &mut self.model_bar
            && let Some(id) = failed_first_start(&session.blocks)
            && bar.first_refusal.as_deref() != Some(id)
        {
            bar.first_refusal = Some(id.to_owned());
            self.retry_models(cx);
        }
        let switch = running_turn_harness(host)
            .filter(|running| **running != session.harness)
            .map(|_| harness_switch_label(&session.harness));
        if let Some(bar) = &mut self.model_bar
            && bar.harness_switch != switch
        {
            bar.harness_switch = switch;
            cx.notify();
        }
        if let Some(bar) = &mut self.model_bar {
            bar.auth_required = model_auth_required(&session.blocks, session.harness);
        }
    }

    pub fn follow_start(
        &mut self,
        project_id: Option<String>,
        choice: &NewChatChoice,
        access: RuntimeMode,
        cx: &mut Context<Self>,
    ) {
        self.follow_bar(
            Followed {
                project_id,
                session_id: None,
                harness: choice.harness,
                model: choice.model.clone(),
                values: choice.model_settings.clone(),
                runtime_mode: access,
                busy: false,
            },
            cx,
        );
    }

    fn follow_bar(&mut self, followed: Followed, cx: &mut Context<Self>) {
        let Followed {
            project_id,
            session_id,
            harness,
            model,
            values,
            runtime_mode,
            busy,
        } = followed;
        self.follow_command_harness(&harness, cx);
        if self
            .model_bar
            .as_ref()
            .is_some_and(|bar| bar.project_id != project_id)
        {
            self.model_bar = None;
        }
        let bar = match &mut self.model_bar {
            Some(bar) => bar,
            None => {
                let (machine, project) = (self.machine.clone(), project_id.clone());
                let picker = cx.new(|cx| {
                    let mut picker = ModelPicker::new(machine, project, harness, model.clone(), cx);
                    picker.name_card("composer", minicode_ui::popover::Side::Top);
                    picker
                });
                let events = cx.subscribe(&picker, |composer, _, event, cx| {
                    composer.model_event(event, cx)
                });
                let observed_picker = cx.observe(&picker, |_, _, cx| cx.notify());
                let catalogs = ModelCatalogs::shared(cx);
                let catalog = cx.observe(&catalogs, |composer, _, cx| {
                    let phase = composer.models_phase(cx);
                    if let Some(bar) = composer.model_bar.as_mut()
                        && bar.phase != phase
                    {
                        bar.phase = phase;
                        cx.emit(ComposerEvent::ModelsPhaseChanged);
                        cx.notify();
                    }
                });
                let prompt = gpui::Focusable::focus_handle(&self.field, cx);
                let access = cx.new(|cx| {
                    let mut access = AccessPicker::new(runtime_mode, Some(prompt), cx);
                    access.set_plain(PlainLabels::All);
                    access
                });
                let picked = cx.subscribe(&access, |composer, _, AccessPicked(mode), cx| {
                    composer.access_picked(*mode, cx)
                });
                self.model_bar.insert(ModelBar {
                    picker,
                    access,
                    _access: picked,
                    project_id: project_id.clone(),
                    session_id: session_id.clone(),
                    harness,
                    model: model.clone(),
                    values: values.clone(),
                    runtime_mode,
                    phase: None,
                    auth_required: false,
                    first_refusal: None,
                    substitute: false,
                    harness_switch: None,
                    _events: events,
                    _picker: observed_picker,
                    _catalog: catalog,
                })
            }
        };
        bar.session_id = session_id;
        bar.harness = harness;
        bar.model = model.clone();
        bar.values = values.clone();
        bar.runtime_mode = runtime_mode;
        bar.access
            .update(cx, |access, cx| access.set(runtime_mode, busy, cx));
        let recents = self.model_recents.clone();
        bar.picker.update(cx, |picker, cx| {
            picker.set_choice(harness, model, values, cx);
            picker.set_recents(recents, cx);
        });
    }

    pub fn set_model_recents(&mut self, recents: Vec<FavoriteModel>, cx: &mut Context<Self>) {
        if let Some(input) = self.queued_input(cx) {
            input.update(cx, |input, cx| input.set_model_recents(recents.clone(), cx));
        }
        self.model_recents = recents.clone();
        if let Some(bar) = &self.model_bar {
            bar.picker
                .update(cx, |picker, cx| picker.set_recents(recents, cx));
        }
    }

    pub fn set_substitute(&mut self, substitute: bool, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.model_bar else {
            return;
        };
        if bar.substitute == substitute || bar.session_id.is_some() {
            return;
        }
        bar.substitute = substitute;
        bar.access
            .update(cx, |access, cx| access.set_locked(substitute, cx));
        bar.picker
            .update(cx, |picker, cx| picker.lock_settings(substitute, cx));
    }

    pub fn model_picker(&self) -> Option<&Entity<ModelPicker>> {
        self.model_bar.as_ref().map(|bar| &bar.picker)
    }

    pub(crate) fn followed_project_id(&self) -> Option<&str> {
        self.model_bar
            .as_ref()
            .and_then(|bar| bar.project_id.as_deref())
    }

    pub(crate) fn clear_draft_model(&mut self, cx: &mut Context<Self>) {
        self.model_bar = None;
        cx.notify();
    }

    pub(super) fn model_card_open(&self, cx: &gpui::App) -> bool {
        self.model_bar
            .as_ref()
            .is_some_and(|bar| bar.picker.read(cx).card_open())
    }

    pub(super) fn model_menu_open(&self, cx: &gpui::App) -> bool {
        self.model_bar
            .as_ref()
            .is_some_and(|bar| bar.picker.read(cx).is_open())
    }

    fn model_event(&mut self, event: &ModelPickerEvent, cx: &mut Context<Self>) {
        let Some(bar) = &self.model_bar else {
            return;
        };
        let picker = bar.picker.read(cx);
        let last_used = picker.last_used().cloned();
        match event {
            ModelPickerEvent::Model { harness, model } => {
                let state = picker.state(cx);
                let picked = resolve_model(state, *harness, model);
                let listed = state.is_some_and(|state| !state.models(harness).is_empty());
                let settings = preferred_model_settings(
                    &last_used.clone().unwrap_or_default(),
                    &picked,
                    &bar.values,
                    listed,
                );
                let draft = if bar.session_id.is_none() {
                    let Some(state) = state else { return };
                    let Decision::Chosen { effective, .. } =
                        resolve_model_availability(&Input::from_state(
                            state,
                            Selection::Pick {
                                preference: Preference {
                                    harness: *harness,
                                    model: Some(picked.id.clone()),
                                    model_settings: settings.clone(),
                                    runtime_mode: None,
                                },
                                access: bar.runtime_mode,
                            },
                        ))
                        .selection
                    else {
                        return;
                    };
                    Some(effective)
                } else {
                    None
                };
                let same = bar.harness == *harness;
                let kept = bar.values.clone();
                if let Some(previous) = last_used {
                    self.save_last_used(
                        last_model_pick(
                            &previous,
                            ModelPick {
                                harness: *harness,
                                model: Some(&picked.id),
                                settings: same.then_some(&kept),
                                fill: same,
                            },
                        ),
                        cx,
                    );
                }
                if let Some(effective) = draft {
                    cx.emit(ComposerEvent::DraftStart(
                        NewChatChoice {
                            harness: effective.harness,
                            model: effective.model,
                            model_settings: effective.model_settings,
                        },
                        effective.runtime_mode,
                    ));
                } else {
                    self.configure(*harness, picked.id.clone(), settings, cx);
                }
                cx.emit(ComposerEvent::ModelPicked(FavoriteModel {
                    harness: *harness,
                    model: picked.id,
                }));
            }
            ModelPickerEvent::Settings(values) => {
                if bar.substitute {
                    return;
                }
                let (harness, model) = (bar.harness, bar.model.clone());
                if let Some(previous) = last_used {
                    self.save_last_used(
                        last_model_pick(
                            &previous,
                            ModelPick {
                                harness,
                                model: Some(&model),
                                settings: Some(values),
                                fill: false,
                            },
                        ),
                        cx,
                    );
                }
                self.configure(harness, model, values.clone(), cx);
            }
        }
    }

    fn access_picked(&mut self, mode: RuntimeMode, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.model_bar else {
            return;
        };
        if bar.substitute {
            return;
        }
        bar.runtime_mode = mode;
        let (harness, model, values) = (bar.harness, bar.model.clone(), bar.values.clone());
        self.configure(harness, model, values, cx);
        self.save_last_access(mode, cx);
    }

    fn save_last_access(&self, mode: RuntimeMode, cx: &mut Context<Self>) {
        save_last_access(&self.machine, mode, cx);
    }

    pub(super) fn access_menu_open(&self, cx: &gpui::App) -> bool {
        self.model_bar
            .as_ref()
            .is_some_and(|bar| bar.access.read(cx).is_open())
    }

    fn save_last_used(&self, last_used: LastUsedModel, cx: &mut Context<Self>) {
        let Ok(value) = serde_json::to_value(&last_used) else {
            return;
        };
        self.machine
            .request::<SettingsSet>(
                SettingsSetParams {
                    key: SettingKey::ModelsLastUsed,
                    value,
                },
                cx,
            )
            .detach();
    }

    fn configure(
        &mut self,
        harness: HarnessId,
        model: String,
        model_settings: BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(bar) = &self.model_bar else {
            return;
        };
        let Some(session_id) = bar.session_id.clone() else {
            let choice = NewChatChoice {
                harness,
                model,
                model_settings,
            };
            cx.emit(ComposerEvent::DraftStart(choice, bar.runtime_mode));
            return;
        };
        let request = self.machine.request::<SessionsConfigure>(
            SessionConfigureParams {
                session_id,
                model,
                model_settings,
                runtime_mode: bar.runtime_mode,
                harness: Some(harness),
                app: None,
            },
            cx,
        );
        cx.spawn(async move |composer, cx| {
            if let Err(error) = request.await {
                let _ = composer.update(cx, |composer, cx| {
                    composer.file_notice = Some(problem(error));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn models_phase(&self, cx: &App) -> Option<CatalogPhase> {
        let bar = self.model_bar.as_ref()?;
        Some(match self.model_decision(cx, bar) {
            Some(Decision::Blocked { .. }) => CatalogPhase::Failed,
            Some(Decision::Bound) => CatalogPhase::Ready,
            _ => CatalogPhase::Loading,
        })
    }

    fn model_decision(&self, cx: &App, bar: &ModelBar) -> Option<Decision> {
        let state =
            ModelCatalogs::read_shared(cx)?.state(&self.machine.id, bar.project_id.as_deref())?;
        gpui::frame_stats::count("model decisions");
        let auth_required = bar.auth_required
            && (state.catalog.errors.contains_key(&bar.harness)
                || !state.catalog.models.contains_key(&bar.harness));
        let facts = BoundFacts {
            auth_required,
            can_sign_in: ["claude", "codex", "antigravity"].contains(&bar.harness.as_str()),
            ..BoundFacts::of_state(state, bar.harness)
        };
        Some(facts.decide())
    }

    pub fn models_pending(&self, cx: &App) -> bool {
        self.models_phase(cx)
            .is_some_and(|phase| phase != CatalogPhase::Ready)
    }

    pub fn retry_models(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = &self.model_bar else {
            return;
        };
        let (machines, id, project, harness) = (
            self.machine.machines.clone(),
            self.machine.id.clone(),
            bar.project_id.clone(),
            bar.harness,
        );
        if matches!(
            machines.read(cx).status(&id),
            Some(
                minicode_connection::link::MachineStatus::Failed { .. }
                    | minicode_connection::link::MachineStatus::Reconnecting { .. }
            )
        ) {
            machines.read(cx).reconnect(&id);
            return;
        }
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            catalogs.load(&machines, &id, project, &[harness], true, cx)
        });
    }

    pub(super) fn render_model_controls(
        &self,
        compact: bool,
        theme: &Theme,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (Some(bar), Some(phase)) = (self.model_bar.as_ref(), self.models_phase(cx)) else {
            return Vec::new();
        };
        let switch = bar.harness_switch.clone().map(|label| {
            div()
                .id("composer-harness-switch")
                .debug_selector(|| "composer-harness-switch".to_owned())
                .ml(px(HARNESS_SWITCH_GAP))
                .flex_shrink(super::footer::SHRINKS_FIRST)
                .min_w_0()
                .truncate()
                .text_step(HARNESS_SWITCH_TEXT)
                .text_color(theme.text_tertiary)
                .child(label)
                .into_any_element()
        });
        let (picker, access) = (bar.picker.clone(), bar.access.clone());
        access.update(cx, |access, _| {
            access.set_plain(PlainLabels::composer(compact));
        });
        let access_control = access.into_any_element();
        if phase == CatalogPhase::Ready {
            let (button, card) = picker.update(cx, |picker, cx| {
                (
                    picker.render_footer_button(compact, theme, window, cx),
                    picker.render_model_card(theme, window, cx),
                )
            });
            return [
                div()
                    .relative()
                    .flex()
                    .flex_shrink_1()
                    .min_w_0()
                    .children(button)
                    .children(card)
                    .child(div().absolute().child(picker))
                    .into_any_element(),
                access_control,
            ]
            .into_iter()
            .chain(switch)
            .collect();
        }
        let failed = phase == CatalogPhase::Failed;
        let (text, sign_in) = match self.model_decision(cx, bar) {
            Some(Decision::Blocked { failure }) => (
                format!("{}: {}", models_unavailable(&bar.harness), failure.message),
                failure.action == Action::SignIn,
            ),
            _ => (LOADING_MODELS.to_owned(), false),
        };
        let link = theme.text;
        vec![
            div()
                .id("composer-models-status")
                .debug_selector(|| "composer-models-status".to_owned())
                .role(Role::Status)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(STATUS_GAP))
                .px(px(STATUS_PAD_X))
                .text_step(STATUS_TEXT)
                .text_color(theme.text_faint)
                .child(text)
                .when(failed, |status| {
                    status.child(
                        div()
                            .id("composer-models-retry")
                            .debug_selector(|| "composer-models-retry".to_owned())
                            .role(Role::Button)
                            .cursor_pointer()
                            .text_color(link)
                            .underline()
                            .on_click(cx.listener(move |composer, _, _, cx| {
                                if sign_in {
                                    cx.emit(ComposerEvent::OpenModelAccounts);
                                } else {
                                    composer.retry_models(cx);
                                }
                            }))
                            .child(if sign_in { "Sign in" } else { RETRY }),
                    )
                })
                .into_any_element(),
            access_control,
        ]
        .into_iter()
        .chain(switch)
        .collect()
    }

    pub fn access_picker(&self) -> Option<&Entity<AccessPicker>> {
        self.model_bar.as_ref().map(|bar| &bar.access)
    }
}

pub(crate) fn save_last_access(machine: &crate::machine::Machine, mode: RuntimeMode, cx: &mut App) {
    let read = machine.request::<SettingsGet>(
        SettingsGetParams {
            keys: vec![SettingKey::ModelsLastUsed],
        },
        cx,
    );
    let machine = machine.clone();
    cx.spawn(async move |cx| {
        let Ok(read) = read.await else {
            return;
        };
        let previous = read
            .values
            .into_iter()
            .find_map(|value| match value {
                SettingChange::ModelsLastUsed(last) => Some(last),
                _ => None,
            })
            .unwrap_or_default();
        let next = LastUsedModel {
            runtime_mode: Some(mode),
            ..previous
        };
        let Ok(value) = serde_json::to_value(&next) else {
            return;
        };
        let write = cx.update(|cx| {
            machine.request::<SettingsSet>(
                SettingsSetParams {
                    key: SettingKey::ModelsLastUsed,
                    value,
                },
                cx,
            )
        });
        let _ = write.await;
    })
    .detach();
}

pub fn harness_switch_label(harness: &HarnessId) -> String {
    let title = harness_title(harness).unwrap_or(harness.as_str());
    format!("Switches to {title} after this turn")
}

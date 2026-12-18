mod view;

use crate::pressable::Pressable;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, Hsla, IntoElement, Render, Role, SharedString,
    Subscription, Task, Window, div, linear_color_stop, linear_gradient, prelude::*, px,
};
use minicode_app_client::rules::accounts::harness_title_text;
use minicode_app_client::rules::catalog::HARNESSES;
use minicode_app_client::rules::model_availability::{
    Decision, Input, Preference, Selection, new_model_selection, resolve_model_availability,
};
use minicode_connection::link::CommandError;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::minibot::{
    MinibotHome, MinibotHomeEnsure, MinibotHomeEnsureParams, MinibotProfile, MinibotProfileUpdate,
    MinibotProfileUpdateParams, MinibotTone,
};
use minicode_connection::minicode_protocol::sessions::{
    HostModelCatalog, HostSession, RuntimeMode, SessionConfigureParams, SessionsConfigure,
};
use minicode_connection::minicode_protocol::settings::{
    Settings, SettingsTopic, SettingsTopicParams,
};
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_kernel::js_trim;
use minicode_minibot_logic::rules::agent_options::{AgentChoice, AgentOptions, agent_options};
use minicode_minibot_logic::rules::home::minibot_name_problem;
use minicode_minibot_logic::rules::look::{FACE_COLOR_NAMES, TONES, chosen_tone};
use minicode_theme::{FACE_COLORS, MiniTokens};
use minicode_ui::a11y::Named;
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::{Icon, LucideIcon};

use crate::mascot;
use crate::states::{
    Mood, PanelShape, StateAction, StatePanel, ring, rows_skeleton, shaped_state_panel,
};

pub const STEPS: [&str; 3] = ["Agent", "Name", "Look"];
pub const ENSURE_UNCERTAIN: &str =
    "Setting up the home session may not have reached the machine. Retry to confirm.";
pub const PROFILE_UNCERTAIN: &str =
    "Your choices may not have reached the machine. Press Done again to confirm.";
pub const CONFIGURE_UNCERTAIN: &str =
    "The agent change may not have reached the machine. Press Done again to confirm.";
pub const CONFIGURE_PENDING: &str = "The agent change is still being sent.";
const DEFAULT_SHAPE: &str = "squircle";

#[derive(Default)]
struct ConfiguresSending(std::collections::HashSet<String>);

impl gpui::Global for ConfiguresSending {}

fn configure_sending(session_id: &str, cx: &gpui::App) -> bool {
    cx.try_global::<ConfiguresSending>()
        .is_some_and(|sending| sending.0.contains(session_id))
}

fn set_configure_sending(session_id: &str, sending: bool, cx: &mut gpui::App) {
    let set = &mut cx.default_global::<ConfiguresSending>().0;
    if sending {
        set.insert(session_id.to_owned());
    } else {
        set.remove(session_id);
    }
}
const SKELETON_ROWS: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub enum Agents {
    Loading,
    Error(String),
    Ready(Box<AgentOptions>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ensure {
    Pending,
    Done(MinibotHome),
    Error(String),
}

fn catalog_failure_notes(
    failures: Vec<minicode_app_client::rules::model_availability::Failure>,
) -> Option<String> {
    let detail = failures
        .into_iter()
        .map(|failure| {
            format!(
                "{}: {}",
                harness_title_text(failure.harness.as_str()),
                failure.message
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    (!detail.is_empty()).then_some(detail)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer<T> {
    Done(T),
    Refused(String),
    Uncertain { command_id: String },
}

impl<T> Answer<T> {
    fn of(result: Result<T, CommandError>) -> Self {
        match result {
            Ok(value) => Answer::Done(value),
            Err(CommandError::Uncertain { command_id }) => Answer::Uncertain { command_id },
            Err(error) => Answer::Refused(error.to_string()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum HomeCall {
    Ensure(MinibotHomeEnsureParams),
    RetryEnsure { command_id: String },
}

pub struct HomeOpen {
    machine_name: String,
    open: bool,
    attempt: u64,
    settings: Option<Settings>,
    catalog: Option<HostModelCatalog>,
    options: Option<AgentOptions>,
    failure: Option<String>,
    catalog_failure: Option<String>,
    ensure: Option<Ensure>,
    uncertain: Option<String>,
    sink: Option<(Entity<Machines>, MachineId)>,
    reads: Vec<Task<()>>,
}

impl EventEmitter<HomeCall> for HomeOpen {}

impl HomeOpen {
    pub fn new(machine_name: impl Into<String>, open: bool) -> Self {
        Self {
            machine_name: machine_name.into(),
            open,
            attempt: 0,
            settings: None,
            catalog: None,
            options: None,
            failure: None,
            catalog_failure: None,
            ensure: None,
            uncertain: None,
            sink: None,
            reads: Vec::new(),
        }
    }

    pub fn connected(
        machines: Entity<Machines>,
        machine: MachineId,
        machine_name: String,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut home = Self::new(machine_name, open);
        home.sink = Some((machines, machine));
        let catalogs = ModelCatalogs::shared(cx);
        cx.observe(&catalogs, |home, catalogs, cx| {
            home.sync_catalog(&catalogs, cx)
        })
        .detach();
        home.read(cx);
        home
    }

    pub fn machine(&mut self, open: bool, cx: &mut Context<Self>) {
        if open == self.open {
            return;
        }
        self.open = open;
        self.read(cx);
        cx.notify();
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        if !self.open || !self.reads.is_empty() || self.options.is_some() {
            return;
        }
        let Some((machines, machine)) = self.sink.clone() else {
            return;
        };
        let attempt = self.attempt;
        let name = self.machine_name.clone();
        match machines
            .read(cx)
            .subscribe::<SettingsTopic>(&machine, SettingsTopicParams {})
        {
            Ok(mut subscription) => self.reads.push(cx.spawn(async move |this, cx| {
                while let Some(step) = subscription.next().await {
                    let gone = this.update(cx, |this, cx| {
                        if this.attempt != attempt {
                            return;
                        }
                        match step {
                            Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                                this.settings(data.settings, cx)
                            }
                            Ok(Step::End { reason, .. }) if this.settings.is_none() => {
                                this.failed(format!("{name} settings unavailable ({reason:?})"), cx)
                            }
                            Err(error) => this.failed(error.to_string(), cx),
                            _ => {}
                        }
                    });
                    if gone.is_err() {
                        break;
                    }
                }
            })),
            Err(error) => self.failure = Some(error.to_string()),
        }
        let catalogs = ModelCatalogs::shared(cx);
        catalogs.update(cx, |catalogs, cx| catalogs.ensure(&machines, &machine, cx));
        self.sync_catalog(&catalogs, cx);
    }

    fn sync_catalog(&mut self, catalogs: &Entity<ModelCatalogs>, cx: &mut Context<Self>) {
        let Some((_, machine)) = &self.sink else {
            return;
        };
        let Some(state) = catalogs.read(cx).state(machine, None) else {
            return;
        };
        let input = Input::from_state(state, Selection::Offers);
        self.apply_catalog_read(input, cx);
    }

    fn apply_catalog_read(&mut self, mut input: Input, cx: &mut Context<Self>) {
        if let Some(settings) = &self.settings {
            input.hidden = settings.models_picker_hidden.clone();
            input.default_ids = settings.models_defaults.default_models.clone();
            input.selection =
                new_model_selection(&settings.models_defaults, &settings.models_last_used, &[]);
        }
        let resolved = resolve_model_availability(&input);
        if !input.pending.is_empty() && !matches!(resolved.selection, Decision::Chosen { .. }) {
            if self.catalog.take().is_some() {
                self.options = None;
                cx.notify();
            }
            return;
        }
        let mut catalog = input.catalog;
        catalog.models = resolved.models;
        let failure = if let Decision::ReadFailed { message } = resolved.selection {
            Some(message)
        } else {
            None
        };
        let changed = self.catalog_failure != failure;
        self.catalog_failure = failure;
        if self.catalog_failure.is_some() {
            self.options = None;
            self.catalog = None;
            if changed {
                cx.notify();
            }
        } else if changed || self.catalog.as_ref() != Some(&catalog) {
            self.catalog(Ok(catalog), cx);
        }
    }

    pub fn settings(&mut self, settings: Settings, cx: &mut Context<Self>) {
        self.settings = Some(settings);
        if self.sink.is_some() {
            let catalogs = ModelCatalogs::shared(cx);
            self.sync_catalog(&catalogs, cx);
        }
        self.combine(cx);
    }

    pub fn catalog(&mut self, catalog: Result<HostModelCatalog, String>, cx: &mut Context<Self>) {
        match catalog {
            Ok(catalog) => self.catalog = Some(catalog),
            Err(error) => self.failure = Some(error),
        }
        self.combine(cx);
    }

    fn combine(&mut self, cx: &mut Context<Self>) {
        if let (Some(settings), Some(catalog)) = (&self.settings, &self.catalog) {
            self.options = Some(agent_options(settings, catalog));
        }
        self.ensure_once(cx);
        cx.notify();
    }

    pub fn failed(&mut self, message: String, cx: &mut Context<Self>) {
        if self.options.is_none() {
            self.failure = Some(message);
            cx.notify();
        }
    }

    pub fn agents(&self) -> Agents {
        match (
            self.catalog_failure.as_ref().or(self.failure.as_ref()),
            &self.options,
        ) {
            (Some(message), None) => Agents::Error(message.clone()),
            (_, Some(options)) => Agents::Ready(Box::new(options.clone())),
            (None, None) => Agents::Loading,
        }
    }

    pub fn ensure(&self) -> Ensure {
        if let Some(ensure) = &self.ensure {
            return ensure.clone();
        }
        match (
            self.catalog_failure.as_ref().or(self.failure.as_ref()),
            &self.options,
        ) {
            (Some(message), None) => Ensure::Error(message.clone()),
            (_, Some(options)) if options.choice.is_none() => {
                match minicode_minibot_logic::rules::agent_options::agent_draft(options, &[]) {
                    Decision::Empty { failures } => {
                        let detail = catalog_failure_notes(failures);
                        Ensure::Error(detail.map_or_else(
                            || "No models available".into(),
                            |detail| format!("No models available\n{detail}"),
                        ))
                    }
                    _ => Ensure::Pending,
                }
            }
            _ => Ensure::Pending,
        }
    }

    pub fn home(&self) -> Option<&MinibotHome> {
        match &self.ensure {
            Some(Ensure::Done(home)) => Some(home),
            _ => None,
        }
    }

    pub fn machine_name(&self) -> &str {
        &self.machine_name
    }

    fn ensure_once(&mut self, cx: &mut Context<Self>) {
        let Some(choice) = self
            .options
            .as_ref()
            .and_then(|options| options.choice.clone())
        else {
            return;
        };
        if self.ensure.is_some() {
            return;
        }
        self.ensure = Some(Ensure::Pending);
        self.send(
            HomeCall::Ensure(MinibotHomeEnsureParams {
                app: None,
                harness: choice.harness,
                model: choice.model,
                model_settings: Some(choice.model_settings),
                runtime_mode: choice.runtime_mode,
            }),
            cx,
        );
    }

    fn send(&mut self, call: HomeCall, cx: &mut Context<Self>) {
        cx.emit(call.clone());
        let Some((machines, machine)) = self.sink.clone() else {
            return;
        };
        let task = match call {
            HomeCall::Ensure(params) => machines
                .read(cx)
                .request::<MinibotHomeEnsure>(&machine, params, cx),
            HomeCall::RetryEnsure { command_id } => machines
                .read(cx)
                .retry::<MinibotHomeEnsure>(&machine, command_id, cx),
        };
        let attempt = self.attempt;
        self.reads.push(cx.spawn(async move |this, cx| {
            let answer = Answer::of(task.await);
            let _gone = this.update(cx, |this, cx| {
                if this.attempt == attempt {
                    this.answer(answer, cx);
                }
            });
        }));
    }

    pub fn answer(&mut self, answer: Answer<MinibotHome>, cx: &mut Context<Self>) {
        if self.ensure != Some(Ensure::Pending) {
            return;
        }
        self.ensure = Some(match answer {
            Answer::Done(home) => Ensure::Done(home),
            Answer::Refused(message) => Ensure::Error(message),
            Answer::Uncertain { command_id } => {
                self.uncertain = Some(command_id);
                Ensure::Error(ENSURE_UNCERTAIN.to_owned())
            }
        });
        cx.notify();
    }

    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if let Some(command_id) = self.uncertain.take() {
            self.ensure = Some(Ensure::Pending);
            self.send(HomeCall::RetryEnsure { command_id }, cx);
            cx.notify();
            return;
        }
        self.attempt += 1;
        self.settings = None;
        self.catalog = None;
        self.options = None;
        self.failure = None;
        self.catalog_failure = None;
        self.ensure = None;
        self.reads.clear();
        if let Some((machines, machine)) = &self.sink {
            ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
                catalogs.load(machines, machine, None, &HARNESSES, true, cx)
            });
        }
        self.read(cx);
        cx.notify();
    }
}

pub fn home_open(
    connection: Option<(Entity<Machines>, MachineId)>,
    machine_name: &str,
    machine_open: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<HomeOpen>> {
    let (machines, machine) = connection?;
    let key = SharedString::from(format!("home-open-{}", machine.0));
    let name = machine_name.to_owned();
    let open = window.use_keyed_state(key, cx, move |_, cx| {
        HomeOpen::connected(machines, machine, name, machine_open, cx)
    });
    open.update(cx, |open, cx| open.machine(machine_open, cx));
    Some(open)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeRow {
    pub session_id: String,
    pub harness: HarnessId,
    pub model: String,
    pub runtime_mode: RuntimeMode,
}

impl HomeRow {
    pub fn of(session: &HostSession) -> Self {
        let session = &session.session;
        Self {
            session_id: session.id.clone(),
            harness: session.harness,
            model: session.model.clone(),
            runtime_mode: session.runtime_mode,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum OnboardingCall {
    Configure(SessionConfigureParams),
    RetryConfigure { command_id: String },
    Profile(MinibotProfileUpdateParams),
}

pub struct Onboarding {
    pub actions_covered: bool,
    open: Entity<HomeOpen>,
    profile: MinibotProfile,
    row: Option<HomeRow>,
    step: usize,
    picks: Vec<minicode_app_client::rules::model_availability::Preference>,
    name: Entity<Field>,
    shape: &'static str,
    color: String,
    tone: MinibotTone,
    busy: bool,
    error: Option<String>,
    configure_uncertain: Option<String>,
    configuring: Option<String>,
    sink: Option<(Entity<Machines>, MachineId)>,
    _subscriptions: Vec<Subscription>,
    scroll: gpui::ScrollHandle,
    scrollbar_drag: minicode_ui::scrollbar::ScrollbarState,
}

impl EventEmitter<OnboardingCall> for Onboarding {}

impl Onboarding {
    pub fn new(open: Entity<HomeOpen>, profile: MinibotProfile, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("Name");
            field.set_text(profile.name.clone(), cx);
            field
        });
        let typed = cx.subscribe(&name, |_, _, event: &FieldEvent, cx| {
            if *event == FieldEvent::Changed {
                cx.notify();
            }
        });
        let observed = cx.observe(&open, |_, _, cx| cx.notify());
        Self {
            open,
            actions_covered: false,
            shape: mascot::SHAPES
                .iter()
                .find(|shape| shape.id == profile.shape)
                .map_or(DEFAULT_SHAPE, |shape| shape.id),
            color: profile.color.clone(),
            tone: chosen_tone(profile.tone),
            profile,
            row: None,
            step: 0,
            picks: Vec::new(),
            name,
            busy: false,
            error: None,
            configure_uncertain: None,
            configuring: None,
            sink: None,
            _subscriptions: vec![typed, observed],
            scroll: gpui::ScrollHandle::new(),
            scrollbar_drag: minicode_ui::scrollbar::ScrollbarState::default(),
        }
    }

    pub fn connected(
        machines: Entity<Machines>,
        machine: MachineId,
        open: Entity<HomeOpen>,
        profile: MinibotProfile,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut onboarding = Self::new(open, profile, cx);
        onboarding.sink = Some((machines, machine));
        onboarding
    }

    pub fn set_profile(&mut self, profile: &MinibotProfile) {
        if self.profile != *profile {
            self.profile = profile.clone();
        }
    }

    pub fn set_row(&mut self, row: Option<HomeRow>) {
        self.row = row;
    }

    pub fn step(&self) -> usize {
        self.step
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn options(&self, cx: &App) -> Option<AgentOptions> {
        match self.open.read(cx).agents() {
            Agents::Ready(options) => Some(*options),
            _ => None,
        }
    }

    fn agent(&self, cx: &App) -> Option<AgentChoice> {
        if self.picks.is_empty()
            && let Some(row) = self.row_for_home(cx)
        {
            return Some(AgentChoice {
                harness: row.harness,
                model: row.model,
                model_settings: Default::default(),
                runtime_mode: row.runtime_mode,
            });
        }
        let options = self.options(cx)?;
        use minicode_app_client::rules::model_availability::Decision;
        match minicode_minibot_logic::rules::agent_options::agent_draft(&options, &self.picks) {
            Decision::Chosen { effective, .. } => Some(AgentChoice {
                harness: effective.harness,
                model: effective.model,
                model_settings: effective.model_settings,
                runtime_mode: effective.runtime_mode,
            }),
            _ => None,
        }
    }

    fn row_for_home(&self, cx: &App) -> Option<HomeRow> {
        let home = self.open.read(cx).home()?;
        self.row
            .clone()
            .filter(|row| row.session_id == home.session_id)
    }

    fn named(&self, cx: &App) -> bool {
        !js_trim(self.name.read(cx).text()).is_empty() && self.name_problem(cx).is_none()
    }

    fn name_problem(&self, cx: &App) -> Option<String> {
        minibot_name_problem(self.name.read(cx).text())
    }

    fn ready(&self, cx: &App) -> bool {
        self.row_for_home(cx).is_some() && self.agent(cx).is_some()
    }

    fn pick(&mut self, harness: HarnessId, model: Option<String>, cx: &mut Context<Self>) {
        let Some(options) = self.options(cx) else {
            return;
        };
        let Some(agent) = self.agent(cx) else {
            return;
        };
        let Decision::Chosen {
            effective: picked, ..
        } = resolve_model_availability(&Input {
            catalog: options.catalog,
            hidden: options.hidden,
            default_ids: options.defaults.default_models,
            selection: Selection::Pick {
                preference: Preference {
                    harness,
                    model,
                    model_settings: Default::default(),
                    runtime_mode: None,
                },
                access: agent.runtime_mode,
            },
            ..Default::default()
        })
        .selection
        else {
            return;
        };
        self.picks.retain(|other| {
            other.harness != picked.harness || other.model.as_deref() != Some(&picked.model)
        });
        self.picks.insert(
            0,
            minicode_app_client::rules::model_availability::Preference {
                harness: picked.harness,
                model: Some(picked.model),
                model_settings: picked.model_settings,
                runtime_mode: Some(picked.runtime_mode),
            },
        );
        cx.notify();
    }

    pub fn next(&mut self, cx: &mut Context<Self>) {
        let allowed = match self.step {
            0 => self.agent(cx).is_some(),
            _ => self.named(cx),
        };
        if allowed && self.step + 1 < STEPS.len() {
            self.step += 1;
            cx.notify();
        }
    }

    pub fn back(&mut self, cx: &mut Context<Self>) {
        if self.step > 0 {
            self.step -= 1;
            cx.notify();
        }
    }

    pub fn done(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.named(cx) {
            return;
        }
        let (Some(home), Some(row), Some(agent)) = (
            self.open.read(cx).home().cloned(),
            self.row_for_home(cx),
            self.agent(cx),
        ) else {
            return;
        };
        let changed = self.picks.first().is_some_and(|pick| {
            pick.harness == agent.harness && pick.model.as_deref() == Some(&agent.model)
        }) && (row.harness != agent.harness || row.model != agent.model);
        if configure_sending(&home.session_id, cx) {
            self.error = Some(CONFIGURE_PENDING.to_owned());
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        if changed || self.configure_uncertain.is_some() {
            set_configure_sending(&home.session_id, true, cx);
            self.configuring = Some(home.session_id.clone());
            let call = match self.configure_uncertain.take() {
                Some(command_id) => OnboardingCall::RetryConfigure { command_id },
                None => OnboardingCall::Configure(SessionConfigureParams {
                    session_id: home.session_id,
                    model: agent.model,
                    model_settings: agent.model_settings,
                    runtime_mode: agent.runtime_mode,
                    harness: Some(agent.harness),
                    app: None,
                }),
            };
            self.send(call, cx);
        } else {
            self.save_profile(cx);
        }
        cx.notify();
    }

    fn save_profile(&mut self, cx: &mut Context<Self>) {
        let name = js_trim(self.name.read(cx).text()).to_owned();
        self.send(
            OnboardingCall::Profile(MinibotProfileUpdateParams {
                name: Some(name),
                shape: Some(self.shape.to_owned()),
                color: Some(self.color.clone()),
                tone: Some(self.tone),
                onboarded: Some(true),
                ..Default::default()
            }),
            cx,
        );
    }

    fn send(&mut self, call: OnboardingCall, cx: &mut Context<Self>) {
        cx.emit(call.clone());
        let Some((machines, machine)) = self.sink.clone() else {
            return;
        };
        match call {
            OnboardingCall::Profile(params) => {
                let task = machines
                    .read(cx)
                    .request::<MinibotProfileUpdate>(&machine, params, cx);
                cx.spawn(async move |this, cx| {
                    let answer = Answer::of(task.await.map(|_| ()));
                    let _gone = this.update(cx, |this, cx| this.profiled(answer, cx));
                })
                .detach();
            }
            OnboardingCall::Configure(params) => {
                let session_id = params.session_id.clone();
                let task = machines
                    .read(cx)
                    .request::<SessionsConfigure>(&machine, params, cx);
                cx.spawn(async move |this, cx| {
                    let answer = Answer::of(task.await.map(|_| ()));
                    cx.update(|cx| set_configure_sending(&session_id, false, cx));
                    let _gone = this.update(cx, |this, cx| this.configured(answer, cx));
                })
                .detach();
            }
            OnboardingCall::RetryConfigure { command_id } => {
                let session_id = self.configuring.clone().unwrap_or_default();
                let task = machines
                    .read(cx)
                    .retry::<SessionsConfigure>(&machine, command_id, cx);
                cx.spawn(async move |this, cx| {
                    let answer = Answer::of(task.await.map(|_| ()));
                    cx.update(|cx| set_configure_sending(&session_id, false, cx));
                    let _gone = this.update(cx, |this, cx| this.configured(answer, cx));
                })
                .detach();
            }
        }
    }

    pub fn configured(&mut self, answer: Answer<()>, cx: &mut Context<Self>) {
        if let Some(session_id) = self.configuring.take() {
            set_configure_sending(&session_id, false, cx);
        }
        if !self.busy {
            return;
        }
        match answer {
            Answer::Done(()) => self.save_profile(cx),
            Answer::Refused(message) => {
                self.error = Some(message);
                self.busy = false;
            }
            Answer::Uncertain { command_id } => {
                self.configure_uncertain = Some(command_id);
                self.error = Some(CONFIGURE_UNCERTAIN.to_owned());
                self.busy = false;
            }
        }
        cx.notify();
    }

    pub fn profiled(&mut self, answer: Answer<()>, cx: &mut Context<Self>) {
        if !self.busy {
            return;
        }
        self.busy = false;
        match answer {
            Answer::Done(()) => {}
            Answer::Refused(message) => self.error = Some(message),
            Answer::Uncertain { .. } => self.error = Some(PROFILE_UNCERTAIN.to_owned()),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod name_tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use minicode_app_client::rules::models::ModelCatalogState;
    use std::{cell::RefCell, rc::Rc};

    #[gpui::test]
    fn home_offers_do_not_reuse_a_failed_catalog_and_recover_with_its_models(
        cx: &mut TestAppContext,
    ) {
        let open = cx.new(|_| HomeOpen::new("Synthetic", false));
        let harness = HarnessId::new("claude");
        let catalog: HostModelCatalog = serde_json::from_value(serde_json::json!({
            "models": { "claude": [{ "id": "claude:opus", "harness": "claude", "name": "Opus" }] },
            "errors": {}
        }))
        .expect("synthetic catalog");
        let state = HARNESSES
            .iter()
            .fold(ModelCatalogState::default(), |prior, harness| {
                prior
                    .read(*harness, &catalog)
                    .expect("first catalog response")
            });
        let failed = state
            .failed(harness, "Read refused")
            .expect("failed response");
        assert_eq!(failed.catalog.models, state.catalog.models);
        open.update(cx, |open, cx| {
            open.settings(Settings::default(), cx);
            open.apply_catalog_read(Input::from_state(&state, Selection::Offers), cx);
            assert!(matches!(open.agents(), Agents::Ready(options) if options.choice.is_some()));
            open.apply_catalog_read(Input::from_state(&failed, Selection::Offers), cx);
            assert_eq!(open.agents(), Agents::Error("Read refused".to_owned()));
            open.apply_catalog_read(Input::from_state(&state, Selection::Offers), cx);
            assert!(matches!(open.agents(), Agents::Ready(options) if options.choice.is_some()));
        });
    }

    #[gpui::test]
    fn onboarding_keeps_an_over_limit_name_and_blocks_continue_and_save(cx: &mut TestAppContext) {
        let open = cx.new(|_| HomeOpen::new("Synthetic", false));
        open.update(cx, |open, cx| {
            open.settings(Settings::default(), cx);
            open.catalog(Ok(serde_json::from_value(serde_json::json!({
                "models": { "claude": [{ "id": "claude:opus", "harness": "claude", "name": "Opus" }] },
                "errors": {}
            })).expect("a synthetic catalog")), cx);
            open.answer(Answer::Done(MinibotHome {
                session_id: "home".into(), project_id: "p".into(), cwd: "/synthetic".into(),
            }), cx);
        });
        let mint = format!("#{:06X}", minicode_theme::FACE_COLORS[0]);
        let profile = serde_json::from_value(serde_json::json!({
            "name": "Mini", "shape": "squircle", "color": mint, "tone": "warm",
            "keepInMind": "", "onboarded": false, "updatedAt": 0
        }))
        .expect("a synthetic profile");
        let page = cx.new(|cx| Onboarding::new(open, profile, cx));
        let captured = Rc::new(RefCell::new(Vec::new()));
        let output = captured.clone();
        cx.update(|cx| {
            cx.subscribe(&page, move |_, event: &OnboardingCall, _| {
                output.borrow_mut().push(event.clone());
            })
            .detach()
        });
        page.update(cx, |page, cx| {
            page.step = 1;
            page.set_row(Some(HomeRow {
                session_id: "home".into(),
                harness: HarnessId::new("claude"),
                model: "claude:opus".into(),
                runtime_mode: RuntimeMode::Supervised,
            }));
            page.name
                .update(cx, |field, cx| field.set_text("😀".repeat(65), cx));
            assert_eq!(page.name.read(cx).text(), "😀".repeat(65));
            assert_eq!(
                page.name_problem(cx).as_deref(),
                Some("The MiniBot name is too long: minibot_name_chars=64, asked for 65")
            );
            page.next(cx);
            page.done(cx);
            assert_eq!(page.step(), 1);
            assert!(!page.busy);
            assert!(captured.borrow().is_empty());
            page.name
                .update(cx, |field, cx| field.set_text("😀".repeat(64), cx));
            assert!(page.name_problem(cx).is_none());
            page.next(cx);
            assert_eq!(page.step(), 2);
            page.done(cx);
        });
        assert!(
            matches!(captured.borrow().as_slice(), [OnboardingCall::Profile(params)] if params.name == Some("😀".repeat(64)))
        );
    }
}

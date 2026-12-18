pub mod attachments;
mod git;
pub mod git_popup;
pub mod launch;
mod motion;
pub mod panel;
pub mod screenshot;
mod view;
pub mod workspace;

use std::collections::VecDeque;
use std::rc::Rc;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Subscription, Task,
    Window, px,
};
use minicode_app_client::rules::catalog::HARNESSES;
use minicode_app_client::rules::file_ranking::fuzzy_match;
use minicode_app_client::rules::labels::{RUNTIME_MODES, harness_title};
use minicode_app_client::rules::models::{
    ModelCatalogState, ModelPick, last_model_pick, model_id_name,
};
use minicode_app_client::rules::paths::{pretty_parent, project_name};
use minicode_app_client::rules::skills::{Token, slash_token_at};
use minicode_app_client::rules::workspace_tabs::same_project_path;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::git::GitBranches;
use minicode_connection::minicode_protocol::sessions::{HostModelCatalog, RuntimeMode};
use minicode_connection::minicode_protocol::settings::{
    FavoriteModel, SettingChange, SettingKey, SettingsGet, SettingsGetParams, SettingsSet,
    SettingsSetParams,
};
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_ui::AnchorSlot;
use minicode_ui::draft_files::DraftFile;
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::viewer::Viewing;

use crate::composer_files::remote_folder;
use crate::machine::Machine;
use crate::model_picker::{ModelPicker, ModelPickerEvent};
use crate::new_session::{Start, load_start_with_picks};
use crate::rail::ProjectMark;
use crate::scope::unscoped;
use crate::workspace::held_creates::HeldCreate;
use attachments::CaptureScreen;
use launch::{QuickLaunch, RefusedLaunch};
use workspace::{GitKind, QuickWorkspace};

pub const LAST_PROJECT_KEY: &str = "monocode.quickComposerProject";
pub const DRAFT_MODE: &str = "draft";
pub const DRAFT_DESCRIPTION: &str = "Save this message without starting the agent.";
const PROMPT_LINE: f32 = 24.;
const PROMPT_MAX: f32 = 220.;

#[derive(Clone, Debug, PartialEq)]
pub struct QuickProject {
    pub env: Option<String>,
    pub id: String,
    pub cwd: String,
    pub label: String,
    pub mark: ProjectMark,
}

pub type ListProjects = Rc<dyn Fn(&App) -> Vec<QuickProject>>;
pub type MachineOf = Rc<dyn Fn(Option<&str>, &App) -> Option<Machine>>;
pub type RevealSession = Rc<dyn Fn(String, &mut App)>;
pub type RememberProject = Rc<dyn Fn(&str, &mut App)>;
pub type LastProject = Rc<dyn Fn(&App) -> Option<String>>;
pub type RememberModel = Rc<dyn Fn(FavoriteModel, &mut App)>;
pub type UndoWindow = Rc<dyn Fn(&App) -> Option<u32>>;
pub type HoldCreated = Rc<dyn Fn(HeldCreate, &mut App)>;
pub type RestoreRefused = Rc<dyn Fn(RefusedLaunch, &mut App)>;
pub type ShowSendNotice = Rc<dyn Fn(crate::composer_files::SendNotice, &mut App)>;

#[derive(Clone)]
pub struct QuickHost {
    pub worktree_check: workspace::WorktreeCheck,
    pub projects: ListProjects,
    pub machine: MachineOf,
    pub reveal: RevealSession,
    pub remember: RememberProject,
    pub last_project: LastProject,
    pub capture: CaptureScreen,
    pub remember_model: RememberModel,
    pub undo_window: UndoWindow,
    pub hold_created: HoldCreated,
    pub refused: RestoreRefused,
    pub send_notice: ShowSendNotice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picker {
    Project,
    Permissions,
    Commands,
    Attachments,
    Model,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuickEvent {
    Dismiss,
}

pub fn quick_prompt_mode(text: &str) -> (String, bool) {
    let Some(rest) = text.strip_prefix('/') else {
        return (text.to_owned(), false);
    };
    let name_end = rest
        .find(|c: char| !c.is_ascii_lowercase())
        .unwrap_or(rest.len());
    let (name, after) = rest.split_at(name_end);
    let boundary = after.is_empty() || after.starts_with(char::is_whitespace);
    if name != DRAFT_MODE || !boundary {
        return (text.to_owned(), false);
    }
    (after.trim_start().to_owned(), true)
}

pub fn leading_slash_token(text: &str, caret: usize) -> Option<Token> {
    let token = slash_token_at(text, caret, false)?;
    let before =
        String::from_utf16_lossy(&text.encode_utf16().take(token.start).collect::<Vec<_>>());
    before.trim().is_empty().then_some(token)
}

pub fn draft_command_matches(query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    fuzzy_match(&needle, DRAFT_MODE).is_some()
        || fuzzy_match(&needle, &DRAFT_DESCRIPTION.to_lowercase()).is_some()
}

pub fn quick_placeholder(harness: Option<&HarnessId>, cwd: Option<&str>) -> String {
    match cwd {
        Some(cwd) => format!(
            "Start a {} session in {}…",
            harness.map_or("", |harness| harness_title(harness)
                .unwrap_or(harness.as_str())),
            project_name(cwd)
        ),
        None => "Open a project in Minicode first".to_owned(),
    }
}

pub fn filter_quick_projects<'a>(
    projects: &'a [QuickProject],
    query: &str,
) -> Vec<&'a QuickProject> {
    let needle = query.trim().to_lowercase();
    projects
        .iter()
        .filter(|project| {
            needle.is_empty()
                || project_name(&project.cwd).to_lowercase().contains(&needle)
                || pretty_parent(&project.cwd).to_lowercase().contains(&needle)
        })
        .collect()
}

pub fn initial_quick_project(projects: &[QuickProject], last: Option<&str>) -> Option<String> {
    last.and_then(|last| {
        projects
            .iter()
            .find(|project| same_project_path(&project.cwd, last))
    })
    .or_else(|| projects.first())
    .map(|project| project.cwd.clone())
}

pub fn submit_problem(text: &str, has_files: bool, cwd: Option<&str>) -> Option<&'static str> {
    if text.trim().is_empty() && !has_files {
        return Some("Write a prompt first.");
    }
    if cwd.is_none_or(|cwd| cwd.trim().is_empty()) {
        return Some("Pick a project first.");
    }
    None
}

fn save_last_pick(
    machine: &Machine,
    picked: minicode_app_client::rules::new_chat::NewChatChoice,
    cx: &mut App,
) {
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
        let Some(previous) = read.values.into_iter().find_map(|value| match value {
            SettingChange::ModelsLastUsed(last) => Some(last),
            _ => None,
        }) else {
            return;
        };
        let next = last_model_pick(
            &previous,
            ModelPick {
                harness: picked.harness,
                model: Some(&picked.model),
                settings: Some(&picked.model_settings),
                fill: false,
            },
        );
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
        let _saved = write.await;
    })
    .detach();
}

pub struct QuickComposer {
    host: QuickHost,
    projects: Vec<QuickProject>,
    cwd: Option<String>,
    start: Option<(Start, HostModelCatalog)>,
    picks: Vec<Start>,
    observed_catalog: Option<ModelCatalogState>,
    start_error: Option<String>,
    waiting_for_models: bool,
    substitute: bool,
    runtime_mode: RuntimeMode,
    picked_access: Option<RuntimeMode>,
    prompt: Entity<Field>,
    query: Entity<Field>,
    picker: Option<Picker>,
    highlight: usize,
    error: Option<String>,
    launches: VecDeque<QuickLaunch>,
    _launching: Option<Task<()>>,
    files: Vec<DraftFile>,
    adding: bool,
    queued_paste: Option<Vec<DraftFile>>,
    project_scroll: gpui::ScrollHandle,
    plus_anchor: AnchorSlot,
    viewing: Option<Viewing>,
    viewer_focus: minicode_ui::modal::ModalFocus,
    focus: FocusHandle,
    card: AnchorSlot,
    motion: motion::PickerMotion,
    workspace: QuickWorkspace,
    workspace_cwd: Option<String>,
    branches: Option<GitBranches>,
    branches_settled: bool,
    git: Option<git::GitPopup>,
    git_blurred: Option<(GitKind, std::time::Instant)>,
    mode_anchor: AnchorSlot,
    git_anchor: AnchorSlot,
    catalogs: Entity<ModelCatalogs>,
    model_picker: Option<(Entity<ModelPicker>, Subscription)>,
    _catalogs: Subscription,
    _branches: Option<Task<()>>,
    _start: Option<Task<()>>,
    _prompt: Subscription,
    _prompt_changes: Subscription,
    _query: Subscription,
}

impl EventEmitter<QuickEvent> for QuickComposer {}

impl Focusable for QuickComposer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl QuickComposer {
    pub fn new(host: QuickHost, cx: &mut Context<Self>) -> Self {
        let prompt = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_label("Prompt");
            field.set_height_range(px(PROMPT_LINE * 2.), px(PROMPT_MAX), cx);
            field
        });
        let prompt_events = cx.subscribe(&prompt, |quick, _, event: &FieldEvent, cx| match event {
            FieldEvent::Changed => {}
            FieldEvent::Submit => {
                if quick.picker == Some(Picker::Commands) && quick.option_count(cx) > 0 {
                    quick.choose(quick.highlight, cx);
                } else {
                    quick.submit(false, cx);
                }
            }
            FieldEvent::SubmitSecondary => quick.submit(true, cx),
        });
        let prompt_changes =
            cx.observe(&prompt, |quick: &mut Self, _, cx| quick.prompt_changed(cx));
        let query = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder("Find a project", cx);
            field.set_label("Find a project");
            field
        });
        let query_events = cx.subscribe(&query, |quick, _, event: &FieldEvent, cx| match event {
            FieldEvent::Changed => {
                quick.highlight = 0;
                cx.notify();
            }
            FieldEvent::Submit => quick.choose(quick.highlight, cx),
            FieldEvent::SubmitSecondary => {}
        });
        let catalogs = ModelCatalogs::shared(cx);
        let named = cx.observe(&catalogs, |quick: &mut Self, _, cx| {
            quick.catalog_changed(cx)
        });
        let mut quick = Self {
            host,
            projects: Vec::new(),
            cwd: None,
            start: None,
            picks: Vec::new(),
            observed_catalog: None,
            start_error: None,
            waiting_for_models: false,
            substitute: false,
            runtime_mode: RuntimeMode::Supervised,
            picked_access: None,
            prompt,
            query,
            picker: None,
            highlight: 0,
            error: None,
            launches: VecDeque::new(),
            _launching: None,
            files: Vec::new(),
            adding: false,
            queued_paste: None,
            project_scroll: gpui::ScrollHandle::new(),
            plus_anchor: AnchorSlot::default(),
            viewing: None,
            viewer_focus: minicode_ui::modal::ModalFocus::new(cx),
            focus: cx.focus_handle(),
            card: AnchorSlot::default(),
            motion: motion::PickerMotion::default(),
            workspace: QuickWorkspace::default(),
            workspace_cwd: None,
            branches: None,
            branches_settled: false,
            git: None,
            git_blurred: None,
            mode_anchor: AnchorSlot::default(),
            git_anchor: AnchorSlot::default(),
            catalogs,
            model_picker: None,
            _catalogs: named,
            _branches: None,
            _start: None,
            _prompt: prompt_events,
            _prompt_changes: prompt_changes,
            _query: query_events,
        };
        quick.shown(cx);
        quick
    }

    pub fn cwd(&self) -> Option<&str> {
        self.cwd.as_deref()
    }

    pub fn picker(&self) -> Option<Picker> {
        self.picker
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_ready(&self) -> bool {
        self.start.is_some()
    }

    pub fn runtime_mode(&self) -> RuntimeMode {
        self.runtime_mode
    }

    pub fn prompt(&self) -> &Entity<Field> {
        &self.prompt
    }

    pub fn shown(&mut self, cx: &mut Context<Self>) {
        self.projects = (self.host.projects)(cx);
        let keep = self
            .cwd
            .clone()
            .filter(|cwd| self.projects.iter().any(|project| &project.cwd == cwd));
        let last = (self.host.last_project)(cx);
        let next = keep.or_else(|| initial_quick_project(&self.projects, last.as_deref()));
        self.picker = None;
        self.error = None;
        if self.cwd != next {
            self.picks.clear();
            self.picked_access = None;
        }
        self.cwd = next;
        self.load_start(cx);
    }

    pub fn focus_prompt(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.prompt.focus_handle(cx), cx);
    }

    fn project(&self) -> Option<&QuickProject> {
        let cwd = self.cwd.as_deref()?;
        self.projects.iter().find(|project| project.cwd == cwd)
    }

    fn refresh_prompt(&mut self, cx: &mut Context<Self>) {
        let cwd = self.cwd.clone();
        let harness = self.start.as_ref().map(|(start, _)| start.choice.harness);
        self.prompt.update(cx, |field, cx| {
            field.set_disabled(cwd.is_none(), cx);
            if cwd.is_none() || harness.is_some() {
                field.set_placeholder(quick_placeholder(harness.as_ref(), cwd.as_deref()), cx);
            }
        });
    }

    fn load_start(&mut self, cx: &mut Context<Self>) {
        self.start_error = None;
        self.waiting_for_models = false;
        self.refresh_prompt(cx);
        self.sync_workspace(cx);
        let Some(project) = self.project().cloned() else {
            self._start = None;
            self.start = None;
            self.model_picker = None;
            cx.notify();
            return;
        };
        let Some(machine) = (self.host.machine)(project.env.as_deref(), cx) else {
            self._start = None;
            self.start = None;
            self.model_picker = None;
            self.start_error = Some("This project's machine is not connected".to_owned());
            cx.notify();
            return;
        };
        self.observed_catalog = self.catalog_state(cx).cloned();
        let start =
            load_start_with_picks(&machine, unscoped(&project.id).1, self.picks.clone(), cx);
        self._start = Some(cx.spawn(async move |quick, cx| {
            let result = start.await;
            let _gone = quick.update(cx, |quick, cx| {
                quick._start = None;
                quick.observed_catalog = quick.catalog_state(cx).cloned();
                match result {
                    Ok(crate::new_session::StartResolution {
                        start: Some(mut start),
                        catalog,
                        substitute,
                    }) => {
                        quick.substitute = substitute;
                        if !substitute && let Some(mode) = quick.picked_access {
                            start.access = mode;
                        }
                        quick.runtime_mode = start.access;
                        if let Some(picker) = quick.model_picker() {
                            picker.update(cx, |picker, cx| {
                                picker.set_choice(
                                    start.choice.harness,
                                    start.choice.model.clone(),
                                    start.choice.model_settings.clone(),
                                    cx,
                                );
                                picker.lock_settings(substitute, cx);
                            });
                        } else {
                            quick.mount_model_picker(&machine, &project.id, Some(&start), cx);
                        }
                        quick.start = Some((start, catalog));
                    }
                    Ok(_) => {
                        quick.start = None;
                        quick.waiting_for_models = true;
                        quick.start_error = Some("No models available".to_owned());
                    }
                    Err(error) => {
                        quick.start = None;
                        quick.waiting_for_models = quick
                            .catalog_state(cx)
                            .is_some_and(|state| !state.catalog.errors.is_empty());
                        quick.start_error = Some(error);
                    }
                }
                if quick.model_picker().is_none() {
                    quick.mount_model_picker(&machine, &project.id, None, cx);
                }
                quick.refresh_prompt(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn catalog_state<'a>(&self, cx: &'a App) -> Option<&'a ModelCatalogState> {
        let project = self.project()?;
        let machine = (self.host.machine)(project.env.as_deref(), cx)?;
        self.catalogs
            .read(cx)
            .state(&machine.id, Some(&unscoped(&project.id).1))
    }

    fn catalog_changed(&mut self, cx: &mut Context<Self>) {
        let next = self.catalog_state(cx).cloned();
        if self.start.as_ref().is_some_and(|(start, _)| {
            next.as_ref().is_some_and(|state| {
                state.error(&start.choice.harness).is_some()
                    || !state
                        .models(&start.choice.harness)
                        .iter()
                        .any(|model| model.id == start.choice.model)
            })
        }) {
            self.start = None;
        }
        if next != self.observed_catalog && self._start.is_none() {
            self.load_start(cx);
        }
        cx.notify();
    }

    fn retry_models(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project() else {
            return;
        };
        let Some(machine) = (self.host.machine)(project.env.as_deref(), cx) else {
            return;
        };
        let project_id = unscoped(&project.id).1;
        let failed = self.catalog_state(cx).map_or_else(Vec::new, |state| {
            state.catalog.errors.keys().copied().collect()
        });
        self.catalogs.update(cx, |catalogs, cx| {
            catalogs.load(
                &machine.machines,
                &machine.id,
                Some(project_id),
                if failed.is_empty() {
                    &HARNESSES
                } else {
                    &failed
                },
                true,
                cx,
            )
        });
        self.load_start(cx);
    }

    pub fn model_picker(&self) -> Option<&Entity<ModelPicker>> {
        self.model_picker.as_ref().map(|(picker, _)| picker)
    }

    fn mount_model_picker(
        &mut self,
        machine: &Machine,
        project_id: &str,
        start: Option<&Start>,
        cx: &mut Context<Self>,
    ) {
        let (machine, project) = (machine.clone(), Some(unscoped(project_id).1));
        let (harness, model, values) = start.map_or_else(
            || (HarnessId::new("claude"), String::new(), Default::default()),
            |start| {
                (
                    start.choice.harness,
                    start.choice.model.clone(),
                    start.choice.model_settings.clone(),
                )
            },
        );
        let picker = cx.new(|cx| {
            let mut picker = ModelPicker::new(machine, project, harness, model.clone(), cx);
            picker.set_choice(harness, model, values, cx);
            picker.lock_settings(self.substitute, cx);
            picker
        });
        let events = cx.subscribe(&picker, |quick, picker, event, cx| {
            quick.model_picked(&picker, event, cx);
        });
        self.model_picker = Some((picker, events));
    }

    fn model_picked(
        &mut self,
        picker: &Entity<ModelPicker>,
        event: &ModelPickerEvent,
        cx: &mut Context<Self>,
    ) {
        let Some((start, _)) = &mut self.start else {
            return;
        };
        let choice = &mut start.choice;
        match event {
            ModelPickerEvent::Model { harness, model } => {
                use minicode_app_client::rules::model_availability::{
                    Decision, Input, Preference, Selection, resolve_model_availability,
                };
                let Some(state) = picker.read(cx).state(cx) else {
                    return;
                };
                let Decision::Chosen { effective, .. } =
                    resolve_model_availability(&Input::from_state(
                        state,
                        Selection::Pick {
                            preference: Preference {
                                harness: *harness,
                                model: Some(model.clone()),
                                model_settings: choice.model_settings.clone(),
                                runtime_mode: None,
                            },
                            access: self.runtime_mode,
                        },
                    ))
                    .selection
                else {
                    return;
                };
                *start = effective.into();
                self.runtime_mode = start.access;
                self.picked_access = Some(start.access);
                self.substitute = false;
            }
            ModelPickerEvent::Settings(_) if self.substitute => return,
            ModelPickerEvent::Settings(values) => choice.model_settings = values.clone(),
        }
        let picked = start.clone();
        self.picks.retain(|other| {
            other.choice.harness != picked.choice.harness
                || other.choice.model != picked.choice.model
        });
        self.picks.insert(0, picked.clone());
        if let Some(project) = self.project()
            && let Some(machine) = (self.host.machine)(project.env.as_deref(), cx)
        {
            save_last_pick(&machine, picked.choice.clone(), cx);
        }
        let choice = &picked.choice;
        let (harness, model, values) = (
            choice.harness,
            choice.model.clone(),
            choice.model_settings.clone(),
        );
        picker.update(cx, |picker, cx| {
            picker.set_choice(harness, model, values, cx);
            picker.lock_settings(false, cx);
        });
        self.refresh_prompt(cx);
        if self._start.is_some() {
            self.load_start(cx);
        }
        cx.notify();
    }

    pub fn model_label(&self, cx: &App) -> String {
        let Some((start, _)) = &self.start else {
            return if self.start_error.is_some() {
                "Choose model".to_owned()
            } else {
                "Loading model…".to_owned()
            };
        };
        let model = start.choice.model.as_str();
        self.project()
            .and_then(|project| {
                let machine = (self.host.machine)(project.env.as_deref(), cx)?;
                let project_id = unscoped(&project.id).1;
                let catalogs = self.catalogs.read(cx);
                let state = catalogs.state(&machine.id, Some(&project_id))?;
                Some(state.display_name(model).to_owned())
            })
            .unwrap_or_else(|| model_id_name(model).to_owned())
    }

    fn prompt_changed(&mut self, cx: &mut Context<Self>) {
        let commands = self.prompt_slash(cx).is_some() && !self.adding && self.git.is_none();
        if commands {
            self.picker = Some(Picker::Commands);
            self.highlight = 0;
        } else if self.picker == Some(Picker::Commands) {
            self.picker = None;
        }
        cx.notify();
    }

    fn prompt_slash(&self, cx: &App) -> Option<Token> {
        let field = self.prompt.read(cx);
        let selection = &field.selection().range;
        (selection.is_empty() && !field.is_composing())
            .then(|| leading_slash_token(field.text(), selection.start))
            .flatten()
    }

    pub fn open_picker(&mut self, picker: Picker, window: &mut Window, cx: &mut Context<Self>) {
        if picker == Picker::Model && self.model_picker.is_none()
            || picker == Picker::Permissions && self.substitute
        {
            return;
        }
        if self.picker == Some(picker) {
            self.close_picker(window, cx);
            return;
        }
        self.picker = Some(picker);
        self.query.update(cx, |field, cx| field.set_text("", cx));
        self.highlight = match picker {
            Picker::Project => self
                .cwd
                .as_deref()
                .and_then(|cwd| self.projects.iter().position(|project| project.cwd == cwd))
                .unwrap_or(0),
            Picker::Permissions => RUNTIME_MODES
                .iter()
                .position(|mode| *mode == self.runtime_mode)
                .unwrap_or(0),
            Picker::Commands | Picker::Attachments | Picker::Model => 0,
        };
        self.reveal_project();
        if picker == Picker::Project {
            window.focus(&self.query.focus_handle(cx), cx);
        } else if picker == Picker::Model {
            if let Some((model_picker, _)) = &self.model_picker {
                model_picker.update(cx, |model_picker, cx| model_picker.open_inline(window, cx));
            }
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    pub fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.query.update(cx, |field, cx| field.set_text("", cx));
        self.focus_prompt(window, cx);
        cx.notify();
    }

    fn option_count(&self, cx: &App) -> usize {
        match self.picker {
            Some(Picker::Project) => {
                filter_quick_projects(&self.projects, self.query.read(cx).text()).len()
            }
            Some(Picker::Permissions) => RUNTIME_MODES.len(),
            Some(Picker::Commands) => usize::from(
                self.prompt_slash(cx)
                    .is_some_and(|token| draft_command_matches(&token.query)),
            ),
            Some(Picker::Attachments | Picker::Model) | None => 0,
        }
    }

    pub fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.option_count(cx);
        if count == 0 {
            return;
        }
        let count = count as isize;
        self.highlight = (self.highlight as isize + delta).rem_euclid(count) as usize;
        self.reveal_project();
        cx.notify();
    }

    fn reveal_project(&self) {
        if self.picker == Some(Picker::Project) {
            self.project_scroll.scroll_to_item(self.highlight);
        }
    }

    pub fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        match self.picker {
            Some(Picker::Project) => {
                let path = filter_quick_projects(&self.projects, self.query.read(cx).text())
                    .get(index)
                    .map(|project| project.cwd.clone());
                let Some(path) = path else { return };
                self.workspace = QuickWorkspace::default();
                if Some(&path) != self.cwd.as_ref() {
                    let same_machine = self
                        .project()
                        .zip(self.projects.iter().find(|project| project.cwd == path))
                        .filter(|(before, next)| before.env == next.env)
                        .is_some();
                    if !same_machine {
                        self.picks.clear();
                        self.picked_access = None;
                    }
                    self.cwd = Some(path);
                    self.start = None;
                    self.model_picker = None;
                    self.load_start(cx);
                } else {
                    self.load_branches(cx);
                }
            }
            Some(Picker::Permissions) => {
                if !self.substitute
                    && let Some(mode) = RUNTIME_MODES.get(index)
                {
                    self.runtime_mode = *mode;
                    self.picked_access = Some(*mode);
                    if let Some((start, _)) = &mut self.start {
                        start.access = *mode;
                        if let Some(preferred) = self
                            .picks
                            .first_mut()
                            .filter(|preferred| preferred.choice.model == start.choice.model)
                        {
                            preferred.access = *mode;
                        }
                    }
                    if let Some(project) = self.project()
                        && let Some(machine) = (self.host.machine)(project.env.as_deref(), cx)
                    {
                        crate::composer::save_last_access(&machine, *mode, cx);
                    }
                }
            }
            Some(Picker::Commands) => {
                let text = self.prompt.read(cx).text().to_owned();
                let Some(token) = self.prompt_slash(cx) else {
                    return;
                };
                let (next, caret) =
                    crate::composer_menus::slash_insertion(&text, &token, DRAFT_MODE);
                self.prompt.update(cx, |field, cx| {
                    field.set_text(next.clone(), cx);
                    field.select_range(caret..caret, cx);
                });
            }
            Some(Picker::Attachments | Picker::Model) | None => return,
        }
        self.picker = None;
        self.query.update(cx, |field, cx| field.set_text("", cx));
        cx.notify();
    }

    pub fn can_submit(&self, cx: &App) -> bool {
        let (text, _) = quick_prompt_mode(self.prompt.read(cx).text().trim());
        (!text.trim().is_empty() || !self.files.is_empty())
            && self.cwd.is_some()
            && !self.adding
            && self.start.is_some()
            && self.git.is_none()
    }

    pub fn submit(&mut self, reveal: bool, cx: &mut Context<Self>) {
        if self.adding {
            return;
        }
        let (text, draft) = quick_prompt_mode(self.prompt.read(cx).text().trim());
        let text = text.trim().to_owned();
        if let Some(problem) = submit_problem(&text, !self.files.is_empty(), self.cwd.as_deref()) {
            self.error = Some(problem.to_owned());
            cx.notify();
            return;
        }
        let (Some(project), Some((start, _))) = (self.project().cloned(), self.start.clone())
        else {
            return;
        };
        let Some(machine) = (self.host.machine)(project.env.as_deref(), cx) else {
            self.error = Some("This project's machine is not connected".to_owned());
            cx.notify();
            return;
        };
        if let Some(problem) = remote_folder(&machine, &self.files) {
            self.error = Some(problem);
            cx.notify();
            return;
        }
        let Some(raw_cwd) = self.raw_cwd() else {
            return;
        };
        if let Err(error) = workspace::check_worktree(
            &machine,
            Some(&self.host.worktree_check),
            self.workspace.checkout(&raw_cwd),
            cx,
        ) {
            self.error = Some(error);
            cx.notify();
            return;
        }
        let launch = QuickLaunch {
            machine,
            project,
            start,
            picks: std::mem::take(&mut self.picks),
            typed: self.prompt.read(cx).text().to_owned(),
            text,
            draft,
            files: std::mem::take(&mut self.files),
            raw_cwd,
            workspace: self.workspace.clone(),
            runtime_mode: self.runtime_mode,
            undo_ms: (!draft).then(|| (self.host.undo_window)(cx)).flatten(),
            reveal,
            worktree_check: self.host.worktree_check.clone(),
        };
        self.picked_access = None;
        self._start = None;
        self.start = None;
        self.model_picker = None;
        self.substitute = false;
        self.runtime_mode = RuntimeMode::Supervised;
        self.error = None;
        self.picker = None;
        self.prompt.update(cx, |field, cx| field.set_text("", cx));
        cx.emit(QuickEvent::Dismiss);
        self.queue_launch(launch, cx);
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        cx.emit(QuickEvent::Dismiss);
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewing.is_some() {
            self.close_photo(window, cx);
        } else if self.picker.is_some() {
            self.close_picker(window, cx);
        } else {
            self.dismiss(cx);
        }
    }
}

#[cfg(test)]
mod tests;

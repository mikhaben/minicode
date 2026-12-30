use std::rc::Rc;

use gpui::{App, AppContext, Context, Entity, Focusable, Subscription, Window};
use minicode_app_client::rules::automation_drafts::{
    DraftIds, MAX_AUTOMATION_TRIGGERS, TRIGGER_CATEGORIES, create_trigger, draft_from_template,
    draft_valid, new_automation_draft, without_target,
};
use minicode_app_client::rules::automation_templates::{AutomationTemplate, TemplateCategory};
use minicode_app_client::rules::automations::apply_triggers;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::automations::{
    Automation, AutomationIdParams, AutomationTrigger, AutomationTriggerKind, AutomationUpsert,
    AutomationsRunNow, AutomationsRunsList, AutomationsUpsert, AutomationsUpsertParams,
};
use minicode_connection::minicode_protocol::inbox::{InboxForgeParams, InboxStatus};
use minicode_connection::minicode_protocol::{ForgeId, HarnessId};
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::popover::AnchorSlot;

use super::{AutomationsView, RememberedAutomation};
use crate::access_picker::{AccessPicked, AccessPicker};
use crate::fallback_chain::{FallbackChain, FallbackChanged};
use crate::machine::Machine;
use crate::model_picker::{ModelPicker, ModelPickerEvent};
use crate::project_picker::{PickerProject, ProjectPicker, ProjectPickerEvent};
use minicode_app_client::rules::new_chat::HARNESS_ORDER;
use minicode_app_core::problem::problem;
use minicode_connection::minicode_protocol::sessions::AgentModel;
use minicode_connection::minicode_protocol::settings::{
    FallbackModel, SettingChange, SettingKey, SettingsGet, SettingsGetParams,
};

pub fn needs_chat(editor: &Editor) -> bool {
    editor.select_chat && editor.draft.target_session_id.is_none()
}

pub const MAY_HAVE_STARTED: &str =
    "The automation may have started. Check the refreshed runs before starting it again.";
const FALLBACK_HARNESS: HarnessId = HarnessId::new("claude");
const HOME: &str = "~";
const PROMPT_MIN_HEIGHT: f32 = 96.;
const PROMPT_MAX_HEIGHT: f32 = 320.;
const PROMPT_EXPANDED_MIN_HEIGHT: f32 = 220.;
const PROMPT_EXPANDED_MAX_HEIGHT: f32 = 380.;
pub(super) const PROMPT_PREVIEW_LINES: usize = 5;
const PROMPT_PREVIEW_COLS: usize = 96;
const PROMPT_PREVIEW_CHARS: usize = 1000;

pub fn prompt_is_long(text: &str) -> bool {
    let mut visual_lines = 0usize;
    for line in text.split('\n') {
        visual_lines += line.chars().count().max(1).div_ceil(PROMPT_PREVIEW_COLS);
        if visual_lines > PROMPT_PREVIEW_LINES {
            return true;
        }
    }
    false
}

pub(super) fn prompt_preview(text: &str) -> String {
    let mut out = String::new();
    let mut chars = 0usize;
    for (index, line) in text.split('\n').take(PROMPT_PREVIEW_LINES + 2).enumerate() {
        if index > 0 {
            if chars >= PROMPT_PREVIEW_CHARS {
                break;
            }
            out.push('\n');
            chars += 1;
        }
        for ch in line.chars() {
            if chars >= PROMPT_PREVIEW_CHARS {
                return out;
            }
            out.push(ch);
            chars += 1;
        }
    }
    out
}

pub type ProjectList = Rc<dyn Fn(&App) -> Vec<PickerProject>>;
pub type CurrentProject = Rc<dyn Fn(&App) -> Option<String>>;
pub type FoldersFor = Rc<dyn Fn(&str, &App) -> Vec<(String, String)>>;
pub type ChatsFor = Rc<dyn Fn(&str, &App) -> Vec<(String, String)>>;

#[derive(Clone)]
pub struct DraftSources {
    pub projects: ProjectList,
    pub current: CurrentProject,
    pub folders: FoldersFor,
    pub chats: ChatsFor,
}

impl Default for DraftSources {
    fn default() -> Self {
        Self {
            projects: Rc::new(|_| Vec::new()),
            current: Rc::new(|_| None),
            folders: Rc::new(|_, _| Vec::new()),
            chats: Rc::new(|_, _| Vec::new()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorTab {
    #[default]
    Settings,
    History,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Forges {
    pub github: bool,
    pub gitlab: bool,
}

impl Forges {
    pub fn ready(&self, kind: AutomationTriggerKind) -> bool {
        match kind {
            AutomationTriggerKind::Time => true,
            AutomationTriggerKind::Github => self.github,
            AutomationTriggerKind::Gitlab => self.gitlab,
            AutomationTriggerKind::Unknown => false,
        }
    }
}

pub struct Editor {
    pub original: Option<AutomationUpsert>,
    pub draft: AutomationUpsert,
    pub dirty: bool,
    pub tab: EditorTab,
    pub prompt_expanded: bool,
    pub name: Entity<Field>,
    pub prompt: Entity<Field>,
    pub models: Entity<ModelPicker>,
    models_on: minicode_connection::machines::MachineId,
    pub access: Entity<AccessPicker>,
    pub project: Entity<ProjectPicker>,
    pub select_chat: bool,
    pub fallbacks: Entity<FallbackChain>,
    pub trigger_open: bool,
    pub trigger_query: Entity<Field>,
    pub trigger_anchor: AnchorSlot,
    _models: Subscription,
    _fields: [Subscription; 6],
}

impl Editor {
    pub fn is_new(&self) -> bool {
        self.original.is_none()
    }

    pub fn trigger_categories(&self, cx: &App) -> Vec<(AutomationTriggerKind, &'static str)> {
        let query = self.trigger_query.read(cx).text().trim().to_lowercase();
        TRIGGER_CATEGORIES
            .into_iter()
            .filter(|(_, label)| label.to_lowercase().contains(&query))
            .collect()
    }

    pub fn at_trigger_limit(&self) -> bool {
        self.draft.triggers.len() >= MAX_AUTOMATION_TRIGGERS
    }
}

fn field(
    kind: FieldKind,
    label: &str,
    placeholder: &str,
    text: &str,
    cx: &mut App,
) -> Entity<Field> {
    cx.new(|cx| {
        let mut field = Field::new(kind, cx);
        field.set_label(label.to_owned());
        field.set_placeholder(placeholder.to_owned(), cx);
        field.set_text(text, cx);
        field
    })
}

impl AutomationsView {
    pub fn set_draft_sources(&mut self, sources: DraftSources) {
        self.sources = sources;
    }

    pub fn picker_open(&self) -> bool {
        self.picker_open
    }

    pub fn category(&self) -> TemplateCategory {
        self.category
    }

    pub fn editor(&self) -> Option<&Editor> {
        self.editor.as_ref()
    }

    pub fn saving(&self) -> bool {
        self.saving
    }

    pub fn forges(&self) -> Forges {
        self.forges
    }

    pub fn set_category(&mut self, category: TemplateCategory, cx: &mut Context<Self>) {
        self.category = category;
        cx.notify();
    }

    pub(super) fn machine_of(&self, cwd: &str, cx: &App) -> Machine {
        (self.machine_for)(cwd, cx).unwrap_or_else(|| self.machine.clone())
    }

    fn models_for(
        &self,
        draft: &AutomationUpsert,
        cx: &mut Context<Self>,
    ) -> (
        Entity<ModelPicker>,
        minicode_connection::machines::MachineId,
        Subscription,
    ) {
        let machine = self.machine_of(&draft.cwd, cx);
        let on = machine.id.clone();
        let (harness, model, values) = (
            draft.harness,
            draft.model.clone(),
            draft.model_settings.clone(),
        );
        let picker = cx.new(|cx| {
            let mut picker = ModelPicker::new(machine, None, harness, model.clone(), cx);
            picker.name_card("automation-model", minicode_ui::popover::Side::Bottom);
            picker.set_choice(harness, model, values, cx);
            picker
        });
        let picked = cx.subscribe(&picker, |view, _, event: &ModelPickerEvent, cx| {
            let event = event.clone();
            view.edit(
                move |draft| match event {
                    ModelPickerEvent::Model { harness, model } => {
                        draft.harness = harness;
                        draft.model = model;
                    }
                    ModelPickerEvent::Settings(values) => draft.model_settings = values,
                },
                cx,
            );
        });
        (picker, on, picked)
    }

    fn editor_for(
        &mut self,
        original: Option<AutomationUpsert>,
        draft: AutomationUpsert,
        cx: &mut Context<Self>,
    ) -> Editor {
        let name = field(
            FieldKind::SingleLine,
            "Automation name",
            "Name",
            &draft.name,
            cx,
        );
        let prompt_expanded = original.is_none();
        let (prompt_min, prompt_max) = if prompt_expanded && prompt_is_long(&draft.prompt) {
            (PROMPT_EXPANDED_MIN_HEIGHT, PROMPT_EXPANDED_MAX_HEIGHT)
        } else {
            (PROMPT_MIN_HEIGHT, PROMPT_MAX_HEIGHT)
        };
        let prompt = field(
            FieldKind::MultiLine,
            "Instructions",
            "What should the agent do on each run?",
            &draft.prompt,
            cx,
        );
        prompt.update(cx, |field, cx| {
            field.set_height_range(gpui::px(prompt_min), gpui::px(prompt_max), cx)
        });
        let trigger_query = field(
            FieldKind::SingleLine,
            "Search triggers",
            "Search triggers",
            "",
            cx,
        );
        let projects = self.sources.projects.clone();
        let cwd = draft.cwd.clone();
        let project = cx.new(|cx| {
            let mut picker = ProjectPicker::new(cwd, cx);
            picker.projects_with(projects, cx);
            picker
        });
        let (models, models_on, picked) = self.models_for(&draft, cx);
        let access = cx.new(|cx| {
            let mut access = AccessPicker::new(draft.runtime_mode, None, cx);
            access.set_plain(crate::access_picker::PlainLabels::FullAccessOnly);
            access
        });
        let machine = self.machine_of(&draft.cwd, cx);
        let fallbacks = cx.new(|_| FallbackChain::new(machine, "automation-fallback"));
        let typed = |field: &Entity<Field>,
                     apply: fn(&mut AutomationUpsert, String),
                     cx: &mut Context<Self>| {
            cx.subscribe(field, move |view, field, event: &FieldEvent, cx| {
                if *event == FieldEvent::Changed {
                    let text = field.read(cx).text().to_owned();
                    view.edit(|draft| apply(draft, text), cx);
                }
            })
        };
        let fields = [
            typed(&name, |draft, text| draft.name = text, cx),
            cx.subscribe(&prompt, |view, field, event: &FieldEvent, cx| {
                if *event == FieldEvent::Changed {
                    let text = field.read(cx).text().to_owned();
                    let long = prompt_is_long(&text);
                    if let Some(editor) = view.editor.as_mut() {
                        if long && !editor.prompt_expanded {
                            editor.prompt_expanded = true;
                            field.update(cx, |field, cx| {
                                field.set_height_range(
                                    gpui::px(PROMPT_EXPANDED_MIN_HEIGHT),
                                    gpui::px(PROMPT_EXPANDED_MAX_HEIGHT),
                                    cx,
                                )
                            });
                        } else if !long && editor.prompt_expanded && !editor.is_new() {
                            editor.prompt_expanded = false;
                            field.update(cx, |field, cx| {
                                field.set_height_range(
                                    gpui::px(PROMPT_MIN_HEIGHT),
                                    gpui::px(PROMPT_MAX_HEIGHT),
                                    cx,
                                )
                            });
                        }
                    }
                    view.edit(|draft| draft.prompt = text, cx);
                }
            }),
            cx.subscribe(&trigger_query, |_, _, _: &FieldEvent, cx| cx.notify()),
            cx.subscribe(
                &access,
                |view, access, AccessPicked(mode): &AccessPicked, cx| {
                    let mode = *mode;
                    access.update(cx, |access, cx| access.set(mode, false, cx));
                    view.edit(|draft| draft.runtime_mode = mode, cx);
                },
            ),
            cx.subscribe(&project, |view, _, event: &ProjectPickerEvent, cx| {
                if let ProjectPickerEvent::Selected(path) = event {
                    view.move_draft(path.clone(), cx);
                }
            }),
            cx.subscribe(&fallbacks, |view, _, changed: &FallbackChanged, cx| {
                let list = changed.0.clone();
                view.edit(|draft| draft.fallback_models = Some(list), cx);
            }),
        ];
        let select_chat = draft.target_session_id.is_some();
        Editor {
            original,
            draft,
            dirty: false,
            tab: EditorTab::default(),
            prompt_expanded,
            name,
            prompt,
            models,
            models_on,
            access,
            project,
            select_chat,
            fallbacks,
            trigger_open: false,
            trigger_query,
            trigger_anchor: AnchorSlot::default(),
            _models: picked,
            _fields: fields,
        }
    }

    pub(super) fn sync_editor(&mut self, cx: &mut Context<Self>) {
        if self.picker_open
            || self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.dirty || editor.is_new())
        {
            return;
        }
        let current = self.selected().map(|row| row.definition.clone());
        let kept = match (&current, &self.editor) {
            (Some(definition), Some(editor)) => editor.original.as_ref() == Some(definition),
            _ => false,
        };
        if !kept {
            let preserved = self
                .editor
                .as_ref()
                .filter(|editor| {
                    editor.original.as_ref().map(|row| &row.id)
                        == current.as_ref().map(|row| &row.id)
                })
                .map(|editor| (editor.tab, editor.prompt_expanded));
            self.editor = current.map(|definition| {
                let mut editor = self.editor_for(Some(definition.clone()), definition, cx);
                if let Some((tab, prompt_expanded)) = preserved {
                    editor.tab = tab;
                    if prompt_expanded && prompt_is_long(&editor.draft.prompt) {
                        editor.prompt_expanded = true;
                        editor.prompt.update(cx, |field, cx| {
                            field.set_height_range(
                                gpui::px(PROMPT_EXPANDED_MIN_HEIGHT),
                                gpui::px(PROMPT_EXPANDED_MAX_HEIGHT),
                                cx,
                            )
                        });
                    }
                }
                editor
            });
            if self.editor.is_some() {
                self.load_forges(cx);
                self.sync_fallbacks(cx);
            }
        }
    }

    fn offered_models(&self, cwd: &str, cx: &App) -> Vec<AgentModel> {
        let machine = self.machine_of(cwd, cx);
        self.catalogs
            .read(cx)
            .state(&machine.id, None)
            .map(|state| {
                use minicode_app_client::rules::model_availability::{
                    Input, Selection, resolve_model_availability,
                };
                let offered =
                    resolve_model_availability(&Input::from_state(state, Selection::Offers)).models;
                HARNESS_ORDER
                    .iter()
                    .flat_map(|harness| offered.get(harness).into_iter().flatten().cloned())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn fallback_candidates(&self, cx: &App) -> Vec<FallbackModel> {
        let Some(editor) = &self.editor else {
            return Vec::new();
        };
        self.offered_models(&editor.draft.cwd, cx)
            .into_iter()
            .map(|model| FallbackModel {
                harness: model.harness,
                model: model.id,
                model_settings: Default::default(),
            })
            .collect()
    }

    pub(super) fn sync_fallbacks(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        let list = editor.draft.fallback_models.clone().unwrap_or_default();
        let offered = self.offered_models(&editor.draft.cwd, cx);
        editor
            .fallbacks
            .update(cx, |chain, cx| chain.sync(list, offered, false, cx));
    }

    pub(super) fn edit(
        &mut self,
        change: impl FnOnce(&mut AutomationUpsert),
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        change(&mut editor.draft);
        editor.dirty = true;
        self.error = None;
        self.sync_fallbacks(cx);
        cx.notify();
    }

    fn move_draft(&mut self, cwd: String, cx: &mut Context<Self>) {
        self.edit(
            |draft| {
                draft.cwd = cwd.clone();
                draft.session_folder_id.clear();
            },
            cx,
        );
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let mark = (self.project_for)(&cwd, cx).map(|project| project.mark);
        editor
            .project
            .update(cx, |picker, cx| picker.set_cwd(cwd.clone(), mark, cx));
        if self.machine_of(&cwd, cx).id != editor.models_on {
            let draft = editor.draft.clone();
            let (models, on, picked) = self.models_for(&draft, cx);
            if let Some(editor) = self.editor.as_mut() {
                editor.models = models;
                editor.models_on = on;
                editor._models = picked;
            }
        }
    }

    fn default_cwd(&self, cx: &App) -> String {
        (self.sources.current)(cx)
            .filter(|cwd| minicode_display::paths::looks_like_project(cwd))
            .or_else(|| {
                (self.sources.projects)(cx)
                    .into_iter()
                    .map(|project| project.path)
                    .next()
            })
            .unwrap_or_else(|| HOME.to_owned())
    }

    fn draft_ids() -> DraftIds {
        DraftIds {
            automation: uuid::Uuid::new_v4().to_string(),
            trigger: uuid::Uuid::new_v4().to_string(),
        }
    }

    fn draft_target(&self, cx: &App) -> (String, HarnessId, String) {
        let cwd = self.default_cwd(cx);
        match self.selected() {
            Some(row) => (cwd, row.definition.harness, row.definition.model.clone()),
            None => (cwd, FALLBACK_HARNESS, String::new()),
        }
    }

    pub fn begin_blank(&mut self, cx: &mut Context<Self>) {
        let (cwd, harness, model) = self.draft_target(cx);
        let draft = new_automation_draft(Self::draft_ids().automation, cwd, harness, model);
        self.open_new(draft, cx);
    }

    pub fn begin_from_template(&mut self, template: &AutomationTemplate, cx: &mut Context<Self>) {
        let (cwd, harness, model) = self.draft_target(cx);
        let draft = draft_from_template(Self::draft_ids(), cwd, harness, model, template);
        self.open_new(draft, cx);
    }

    fn open_new(&mut self, draft: AutomationUpsert, cx: &mut Context<Self>) {
        self.error = None;
        self.picker_open = false;
        let needs_choice = draft.model.is_empty();
        let editor = self.editor_for(None, draft, cx);
        self.editor = Some(editor);
        if needs_choice {
            self.load_choice(cx);
        }
        self.load_forges(cx);
        self.load_machine_fallbacks(cx);
        self.sync_fallbacks(cx);
        cx.notify();
    }

    fn load_choice(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        let machine = self.machine_of(&editor.draft.cwd, cx);
        let id = editor.draft.id.clone();
        let start = crate::new_session::load_start(&machine, None, cx);
        self._start = Some(cx.spawn(async move |view, cx| {
            let Ok((Some(start), _)) = start.await else {
                return;
            };
            let _gone = view.update(cx, |view, cx| {
                let Some(editor) = view
                    .editor
                    .as_mut()
                    .filter(|editor| editor.draft.id == id && editor.draft.model.is_empty())
                else {
                    return;
                };
                let choice = start.choice;
                editor.draft.harness = choice.harness;
                editor.draft.model = choice.model.clone();
                editor.draft.model_settings = choice.model_settings.clone();
                editor.models.update(cx, |picker, cx| {
                    picker.set_choice(choice.harness, choice.model, choice.model_settings, cx)
                });
                cx.notify();
            });
        }));
    }

    fn load_machine_fallbacks(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self
            .editor
            .as_ref()
            .filter(|editor| editor.draft.fallback_models.is_none())
        else {
            return;
        };
        let id = editor.draft.id.clone();
        let request = self
            .machine_of(&editor.draft.cwd, cx)
            .request::<SettingsGet>(
                SettingsGetParams {
                    keys: vec![SettingKey::ModelsFallbacks],
                },
                cx,
            );
        self._fallbacks = Some(cx.spawn(async move |view, cx| {
            let Ok(settings) = request.await else {
                return;
            };
            let Some(list) = settings.values.into_iter().find_map(|value| match value {
                SettingChange::ModelsFallbacks(list) => Some(list),
                _ => None,
            }) else {
                return;
            };
            let _gone = view.update(cx, |view, cx| {
                let Some(editor) = view.editor.as_mut().filter(|editor| {
                    editor.draft.id == id && editor.draft.fallback_models.is_none()
                }) else {
                    return;
                };
                editor.draft.fallback_models = Some(list);
                view.sync_fallbacks(cx);
                cx.notify();
            });
        }));
    }

    fn load_forges(&mut self, cx: &mut Context<Self>) {
        if self._forges.is_some() {
            return;
        }
        let status = |provider: &str, cx: &App| {
            self.machine.request::<InboxStatus>(
                InboxForgeParams {
                    provider: ForgeId::new(provider),
                },
                cx,
            )
        };
        let (github, gitlab) = (status("github", cx), status("gitlab", cx));
        self._forges = Some(cx.spawn(async move |view, cx| {
            let github = github.await.is_ok_and(|status| status.connected);
            let gitlab = gitlab.await.is_ok_and(|status| status.connected);
            let _gone = view.update(cx, |view, cx| {
                view.forges = Forges { github, gitlab };
                cx.notify();
            });
        }));
    }

    pub fn can_save(&self) -> bool {
        self.editor.as_ref().is_some_and(|editor| {
            draft_valid(&editor.draft)
                && !needs_chat(editor)
                && !self.saving
                && (editor.is_new() || editor.dirty)
        })
    }

    pub fn save_editor(&mut self, cx: &mut Context<Self>) {
        if !self.can_save() {
            return;
        }
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let mut automation = editor.draft.clone();
        let triggers = automation.triggers.clone();
        apply_triggers(&mut automation, triggers);
        let must_exist = !editor.is_new();
        self.saving = true;
        let request = self.machine.request::<AutomationsUpsert>(
            AutomationsUpsertParams {
                automation,
                must_exist,
                app: None,
            },
            cx,
        );
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = request.await;
            let _gone = view.update(cx, |view, cx| {
                view.saving = false;
                match result {
                    Ok(saved) => view.saved(saved, cx),
                    Err(error) => {
                        if matches!(&error, CommandError::Server(wire) if wire.reason.as_deref() == Some("automation_not_found"))
                        {
                            view._feed = Self::follow(view.machine.clone(), cx);
                        }
                        view.error = Some(problem(error));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn saved(&mut self, saved: Automation, cx: &mut Context<Self>) {
        let id = saved.definition.id.clone();
        if let Some(rows) = self.rows.as_mut() {
            match rows.iter_mut().find(|row| row.definition.id == id) {
                Some(row) => *row = saved,
                None => rows.insert(0, saved),
            }
        }
        self.picker_open = false;
        self.editor = None;
        self.error = None;
        self.forget_copied_unless(&id);
        self.selected = Some(id);
        cx.set_global(RememberedAutomation(self.selected.clone()));
        self.load_runs(cx);
        self.sync_editor(cx);
    }

    pub fn close_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.take() else {
            return;
        };
        if editor.is_new() {
            self.picker_open = true;
        } else {
            self.sync_editor(cx);
        }
        cx.notify();
    }

    pub fn set_tab(&mut self, tab: EditorTab, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.tab = tab;
            cx.notify();
        }
    }

    pub fn set_prompt_expanded(&mut self, expanded: bool, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if editor.prompt_expanded == expanded {
            return;
        }
        editor.prompt_expanded = expanded;
        let (min, max) = if expanded {
            (PROMPT_EXPANDED_MIN_HEIGHT, PROMPT_EXPANDED_MAX_HEIGHT)
        } else {
            (PROMPT_MIN_HEIGHT, PROMPT_MAX_HEIGHT)
        };
        editor.prompt.update(cx, |field, cx| {
            field.set_height_range(gpui::px(min), gpui::px(max), cx)
        });
        cx.notify();
    }

    pub fn edit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_prompt_expanded(true, cx);
        if let Some(editor) = self.editor.as_ref() {
            let focus = editor.prompt.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    pub fn toggle_trigger_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if editor.at_trigger_limit() {
            return;
        }
        editor.trigger_open = !editor.trigger_open;
        editor
            .trigger_query
            .update(cx, |field, cx| field.set_text("", cx));
        if editor.trigger_open {
            let focus = editor.trigger_query.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub fn close_trigger_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut() {
            editor.trigger_open = false;
            cx.notify();
        }
    }

    pub fn add_trigger(
        &mut self,
        kind: AutomationTriggerKind,
        event: &str,
        cx: &mut Context<Self>,
    ) {
        let ready = self.forges.ready(kind);
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        editor.trigger_open = false;
        if editor.at_trigger_limit() || !ready {
            cx.notify();
            return;
        }
        let trigger = create_trigger(uuid::Uuid::new_v4().to_string(), kind, event);
        self.edit(
            |draft| {
                let mut triggers = draft.triggers.clone();
                triggers.push(trigger);
                apply_triggers(draft, triggers);
            },
            cx,
        );
    }

    pub fn update_trigger(
        &mut self,
        id: &str,
        change: impl FnOnce(&mut AutomationTrigger),
        cx: &mut Context<Self>,
    ) {
        self.edit(
            |draft| {
                let mut triggers = draft.triggers.clone();
                if let Some(trigger) = triggers.iter_mut().find(|trigger| trigger.id == id) {
                    change(trigger);
                }
                apply_triggers(draft, triggers);
            },
            cx,
        );
    }

    pub fn remove_trigger(&mut self, id: &str, cx: &mut Context<Self>) {
        self.edit(
            |draft| {
                let triggers = draft
                    .triggers
                    .iter()
                    .filter(|trigger| trigger.id != id)
                    .cloned()
                    .collect();
                apply_triggers(draft, triggers);
            },
            cx,
        );
    }

    pub fn set_delivery(&mut self, select_chat: bool, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if editor.select_chat == select_chat {
            return;
        }
        editor.select_chat = select_chat;
        if select_chat {
            editor.dirty = true;
            cx.notify();
        } else {
            self.edit(without_target, cx);
        }
    }

    pub fn choose_chat(&mut self, session_id: String, cx: &mut Context<Self>) {
        self.edit(
            |draft| {
                draft.target_session_id = Some(session_id);
                draft.reuse_session = false;
            },
            cx,
        );
    }

    pub fn running(&self) -> bool {
        self.editor
            .as_ref()
            .and_then(|editor| editor.original.as_ref())
            .is_some_and(|original| {
                self.running.as_deref() == Some(original.id.as_str())
                    || self.uncertain.contains(&original.id)
            })
    }

    pub fn run_now(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self
            .editor
            .as_ref()
            .and_then(|editor| editor.original.as_ref())
            .map(|original| original.id.clone())
        else {
            return;
        };
        if self.running.is_some() || self.uncertain.contains(&id) {
            return;
        }
        self.running = Some(id.clone());
        let machine = self.machine.clone();
        let request = machine.request_as::<AutomationsRunNow>(
            AutomationIdParams {
                id: id.clone(),
                app: None,
            },
            uuid::Uuid::new_v4().to_string(),
            cx,
        );
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = request.await;
            let refresh = view.update(cx, |view, cx| {
                view.running = None;
                let refresh = match result {
                    Ok(_) => {
                        view.load_runs(cx);
                        None
                    }
                    Err(CommandError::Uncertain { command_id }) => {
                        view.machine.discard(&command_id, cx);
                        view.uncertain.push(id.clone());
                        Some(view.machine.request::<AutomationsRunsList>(
                            AutomationIdParams {
                                id: id.clone(),
                                app: None,
                            },
                            cx,
                        ))
                    }
                    Err(error) => {
                        view.error = Some(problem(error));
                        None
                    }
                };
                cx.notify();
                refresh
            });
            let Ok(Some(refresh)) = refresh else {
                return;
            };
            let runs = refresh.await;
            let _gone = view.update(cx, |view, cx| {
                match runs {
                    Ok(runs) => {
                        if view.selected.as_deref() == Some(id.as_str()) {
                            view.runs = runs;
                        }
                        view.uncertain.retain(|uncertain| *uncertain != id);
                        view.error = Some(MAY_HAVE_STARTED.to_owned());
                    }
                    Err(error) => {
                        view.error = Some(format!(
                            "The automation may have started. Could not refresh runs: {}. Check them before starting it again.",
                            problem(error)
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

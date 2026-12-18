mod automations;
mod folders;
mod mcp;
mod picker;
mod view;

pub use folders::{FOLDER_PICKER, FOLDER_PLACEHOLDER};
pub use mcp::{MANAGE_MCP, MCP_PICKER, MCP_PLACEHOLDER};
pub use picker::PickerSource;
pub use view::{AUTOMATION_PICKER, MENTION_PICKER, SKILL_PICKER};

use std::collections::{HashMap, HashSet};

use gpui::{App, Context, EventEmitter, FocusHandle, Subscription, Task};
use minicode_app_client::rules::app_commands::{
    MCP_COMMAND, OBJECTIVE_COMMAND, OPERATOR_COMMAND, SESSION_FOLDER_COMMAND, is_mcp_command,
};
use minicode_app_client::rules::catalog::{
    PickerKind, PickerSkill, SKILL_PICKER_LIMIT, SkillCatalog, commands_as_skills, merge_catalog,
    rank_skills, slash_kinds,
};
use minicode_app_client::rules::file_mentions::{
    MENTION_PICKER_LIMIT, Trigger, rank_mention_files, replace_mention_token,
};
use minicode_app_client::rules::file_ranking::RankedFile;
use minicode_app_client::rules::mcp::McpTag;
use minicode_app_client::rules::note_mentions::{
    NOTE_PICKER_LIMIT, is_note_mention_path, note_as_project_file, rank_note_files,
};
use minicode_app_client::rules::skills::{SlashKind, Token, replace_slash_token};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::context::{
    CommandsList, CommandsListParams, Note, NotesList, NotesListParams, SkillsTopic,
    SkillsTopicParams,
};
use minicode_connection::minicode_protocol::history::SessionFolder;
use minicode_connection::minicode_protocol::workspace::{
    FilesListProjectFiles, ProjectFilesParams,
};
use minicode_display::mentions::{MentionIndex, ProjectFile};
use minicode_display::paths::looks_like_project;

use crate::machine::Machine;

pub fn token_highlights(
    text: &str,
    slash_kinds: &HashMap<String, SlashKind>,
    mention_labels: &HashSet<String>,
    theme: &minicode_theme::Theme,
) -> Vec<minicode_ui::field::Highlight> {
    use minicode_app_client::rules::file_mentions::mention_spans;
    use minicode_app_client::rules::skills::slash_spans;
    use minicode_ui::field::Highlight;
    let mut highlights = slash_spans(text, slash_kinds)
        .into_iter()
        .map(|(range, kind)| Highlight {
            range,
            color: match kind {
                SlashKind::Command => theme.command,
                SlashKind::Skill => theme.skill,
            },
        })
        .chain(
            mention_spans(text, mention_labels)
                .into_iter()
                .map(|range| Highlight {
                    range,
                    color: theme.link,
                }),
        )
        .collect::<Vec<_>>();
    highlights.sort_by_key(|highlight| highlight.range.start);
    highlights
}
use crate::palette::{recent_files, recents_key};
use crate::settings::remaining::local::Local;
use crate::workspace::folders::FolderTarget;
use minicode_connection::minicode_client::Step;

pub const FILES_TRUNCATED: &str = "Showing the first 20,000 files.";
const HOME: &str = "~";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenusEvent {
    Insert { text: String, caret: usize },
    Command { skill: PickerSkill, token: Token },
    PlaceInFolder(FolderTarget),
    ManageMcp,
    TurnOnOperator,
    AddObjective,
    Vocabulary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuContext {
    pub session_id: Option<String>,
    pub project_id: Option<String>,
    pub harness: String,
    pub project_cwd: String,
    pub execution_cwd: String,
}

pub struct ComposerMenus {
    machine: Machine,
    native: bool,
    context: Option<MenuContext>,
    commands: Vec<PickerSkill>,
    reserved: &'static [&'static str],
    catalog: SkillCatalog,
    files: Vec<ProjectFile>,
    files_listed: bool,
    files_truncated: bool,
    notes: Vec<Note>,
    index: MentionIndex,
    text: String,
    trigger: Option<Trigger>,
    dismissed: Option<Trigger>,
    list: picker::PickerList,
    automations: automations::AutomationSource,
    folders: Option<Vec<SessionFolder>>,
    folder_picker: Option<folders::FolderPicker>,
    folder_placed: bool,
    mcp_picker: Option<mcp::McpPicker>,
    mcp_tags: Vec<McpTag>,
    return_focus: FocusHandle,
    focus_request: Option<FocusHandle>,
    _skills: Option<Task<()>>,
    _files: Option<Task<()>>,
    _notes: Option<Task<()>>,
    _rescan: Option<Subscription>,
}

impl EventEmitter<MenusEvent> for ComposerMenus {}

fn notes_enabled(cx: &App) -> bool {
    cx.try_global::<Local>().is_none_or(|local| local.notes)
}

impl ComposerMenus {
    pub fn new(
        machine: Machine,
        native: bool,
        reserved: &'static [&'static str],
        return_focus: FocusHandle,
    ) -> Self {
        Self {
            machine,
            native,
            context: None,
            commands: Vec::new(),
            reserved,
            catalog: SkillCatalog::default(),
            files: Vec::new(),
            files_listed: false,
            files_truncated: false,
            notes: Vec::new(),
            index: MentionIndex::default(),
            text: String::new(),
            trigger: None,
            dismissed: None,
            list: picker::PickerList::default(),
            automations: automations::AutomationSource::default(),
            folders: None,
            folder_picker: None,
            folder_placed: false,
            mcp_picker: None,
            mcp_tags: Vec::new(),
            return_focus,
            focus_request: None,
            _skills: None,
            _files: None,
            _notes: None,
            _rescan: None,
        }
    }

    fn env(&self) -> Option<&str> {
        (self.machine.id != MachineId::local()).then_some(self.machine.id.0.as_str())
    }

    pub fn set_commands(&mut self, commands: Vec<PickerSkill>, cx: &mut Context<Self>) {
        if self.commands != commands {
            self.commands = commands;
            cx.emit(MenusEvent::Vocabulary);
            cx.notify();
        }
    }

    pub fn set_context(&mut self, context: MenuContext, cx: &mut Context<Self>) {
        if self._rescan.is_none()
            && let Some(source) = crate::settings::remaining::skills_changes::source(cx)
        {
            self._rescan = Some(cx.subscribe(&source, |menus: &mut Self, _, changed, cx| {
                if menus.machine.id == changed.machine
                    && menus.context.as_ref().is_some_and(|context| {
                        changed.project_id.is_none() || context.project_id == changed.project_id
                    })
                {
                    menus.load_skills(cx);
                }
            }));
        }
        if self.context.as_ref() == Some(&context) {
            return;
        }
        let cwd_changed = self
            .context
            .as_ref()
            .is_none_or(|known| known.execution_cwd != context.execution_cwd);
        let session_changed = self.context.as_ref().is_none_or(|known| {
            known.session_id != context.session_id || known.project_id != context.project_id
        });
        let harness_changed = self
            .context
            .as_ref()
            .is_none_or(|known| known.harness != context.harness);
        self.context = Some(context);
        if session_changed || cwd_changed || harness_changed {
            self.show_catalog(SkillCatalog::default(), cx);
        }
        if session_changed || cwd_changed || harness_changed {
            self.close_mcp(false, cx);
        }
        if session_changed || cwd_changed || harness_changed {
            self.load_skills(cx);
        }
        if cwd_changed {
            self.load_files(cx);
        }
    }

    pub fn set_native_commands(&mut self, native: bool, cx: &mut Context<Self>) {
        self.native = native;
        self.clamp_active(cx);
        cx.notify();
    }

    pub fn items(&self) -> Vec<PickerSkill> {
        self.commands
            .iter()
            .cloned()
            .chain(
                self.catalog
                    .skills
                    .iter()
                    .filter(|skill| {
                        matches!(skill.kind, PickerKind::Native { .. })
                            || !self.reserved.contains(&skill.name.as_str())
                    })
                    .cloned(),
            )
            .collect()
    }

    pub fn slash_kinds(&self) -> HashMap<String, SlashKind> {
        slash_kinds(&self.items())
    }

    pub fn mention_labels(&self) -> HashSet<String> {
        self.index.label_set()
    }

    pub(crate) fn mention_file(&self, label: &str) -> Option<&ProjectFile> {
        self.index.file(label)
    }

    fn load_skills(&mut self, cx: &mut Context<Self>) {
        let (session_id, project_id) = self.context.as_ref().map_or((None, None), |context| {
            (context.session_id.clone(), context.project_id.clone())
        });
        if let Some(session_id) = session_id {
            let listed = self.machine.request::<CommandsList>(
                CommandsListParams {
                    session_id,
                    app: None,
                },
                cx,
            );
            self._skills = Some(cx.spawn(async move |menus, cx| {
                let Ok(commands) = listed.await else {
                    return;
                };
                let _gone = menus.update(cx, |menus, cx| {
                    menus.show_catalog(
                        SkillCatalog {
                            skills: commands_as_skills(&commands),
                            truncated: false,
                            max_skills: None,
                        },
                        cx,
                    )
                });
            }));
            return;
        }
        let Some(project_id) = project_id else {
            self._skills = None;
            if self.catalog != SkillCatalog::default() {
                self.show_catalog(SkillCatalog::default(), cx);
            }
            return;
        };
        let Ok(mut feed) = self.machine.subscribe::<SkillsTopic>(
            SkillsTopicParams {
                project_id: Some(project_id),
            },
            cx,
        ) else {
            return;
        };
        self._skills = Some(cx.spawn(async move |menus, cx| {
            while let Some(step) = feed.next().await {
                if let Ok(Step::Snapshot { data, .. }) = step {
                    let _gone =
                        menus.update(cx, |menus, cx| menus.show_catalog(merge_catalog(&data), cx));
                    return;
                }
            }
        }));
    }

    fn show_catalog(&mut self, catalog: SkillCatalog, cx: &mut Context<Self>) {
        self.catalog = catalog;
        self.clamp_active(cx);
        cx.emit(MenusEvent::Vocabulary);
        cx.notify();
    }

    fn load_files(&mut self, cx: &mut Context<Self>) {
        self.files.clear();
        self.files_listed = false;
        self.files_truncated = false;
        let had_labels = !std::mem::take(&mut self.index).label_set().is_empty();
        let cwd = self
            .context
            .as_ref()
            .map(|context| context.execution_cwd.clone())
            .filter(|cwd| !cwd.is_empty() && cwd != HOME);
        let Some(cwd) = cwd else {
            self._files = None;
            self.files_listed = true;
            if had_labels {
                cx.emit(MenusEvent::Vocabulary);
            }
            return;
        };
        let listed = self
            .machine
            .request::<FilesListProjectFiles>(ProjectFilesParams { cwd }, cx);
        self._files = Some(cx.spawn(async move |menus, cx| {
            let listed = listed.await;
            let _gone = menus.update(cx, |menus, cx| {
                menus.files_listed = true;
                if let Ok(listed) = listed {
                    let root = listed.root.trim_end_matches('/').to_owned();
                    menus.files = listed
                        .files
                        .iter()
                        .map(|relative| ProjectFile {
                            name: relative.rsplit('/').next().unwrap_or(relative).to_owned(),
                            path: format!("{root}/{relative}"),
                            relative: relative.clone(),
                            is_dir: false,
                        })
                        .collect();
                    menus.files_truncated = listed.truncated;
                    menus.reindex(cx);
                }
                cx.notify();
            });
        }));
    }

    fn load_notes(&mut self, cx: &mut Context<Self>) {
        let listed = self.machine.request::<NotesList>(
            NotesListParams {
                source_session_id: None,
                project_id: None,
            },
            cx,
        );
        self._notes = Some(cx.spawn(async move |menus, cx| {
            let Ok(notes) = listed.await else {
                return;
            };
            let _gone = menus.update(cx, |menus, cx| {
                menus.notes = notes;
                menus.reindex(cx);
                cx.notify();
            });
        }));
    }

    fn reindex(&mut self, cx: &mut Context<Self>) {
        let mut files = self.files.clone();
        if notes_enabled(cx) {
            files.extend(self.notes.iter().map(note_as_project_file));
        }
        self.index = MentionIndex::new(&files);
        self.clamp_active(cx);
        cx.emit(MenusEvent::Vocabulary);
    }

    pub fn follow_field(&mut self, text: &str, trigger: Option<Trigger>, cx: &mut Context<Self>) {
        let opened_mention = matches!(trigger, Some(Trigger::Mention(_)))
            && !matches!(self.trigger, Some(Trigger::Mention(_)));
        let opened_slash = matches!(trigger, Some(Trigger::Slash(_)))
            && !matches!(self.trigger, Some(Trigger::Slash(_)));
        let opened_automation = matches!(trigger, Some(Trigger::Automation(_)))
            && !matches!(self.trigger, Some(Trigger::Automation(_)));
        let query_changed = query(self.trigger.as_ref()) != query(trigger.as_ref());
        if self.dismissed.is_some() && self.dismissed != trigger {
            self.dismissed = None;
        }
        self.text = text.to_owned();
        self.follow_folder_command();
        self.drop_absent_mcp_tags();
        self.drop_absent_automation_picks();
        self.trigger = trigger;
        if query_changed {
            self.list.reset();
        }
        if opened_automation {
            self.follow_automations(cx);
        }
        if opened_slash {
            self.load_skills(cx);
        }
        if opened_mention && notes_enabled(cx) {
            self.load_notes(cx);
        }
        cx.notify();
    }

    fn shown(&self) -> Option<&Trigger> {
        self.trigger.as_ref().filter(|_| self.dismissed.is_none())
    }

    fn slash(&self) -> Option<&Token> {
        match self.shown() {
            Some(Trigger::Slash(token)) => Some(token),
            _ => None,
        }
    }

    fn mention(&self, cx: &App) -> Option<&Token> {
        let project = self
            .context
            .as_ref()
            .is_some_and(|context| looks_like_project(&context.project_cwd));
        match self.shown() {
            Some(Trigger::Mention(token)) if project || notes_enabled(cx) => Some(token),
            _ => None,
        }
    }

    pub fn files_listed(&self) -> bool {
        self.files_listed
    }

    pub fn is_open(&self, cx: &App) -> bool {
        self.mcp_open() || self.folders_open() || self.source(cx).is_some()
    }

    pub fn source(&self, cx: &App) -> Option<PickerSource> {
        if self.slash().is_some() {
            Some(PickerSource::Skills)
        } else if self.mention(cx).is_some() {
            Some(PickerSource::Files)
        } else if self.automation_token(cx).is_some() {
            Some(PickerSource::Automations)
        } else {
            None
        }
    }

    fn count(&self, source: PickerSource, cx: &App) -> usize {
        match source {
            PickerSource::Skills => self.ranked_skills().len(),
            PickerSource::Files => self.ranked_files(cx).len(),
            PickerSource::Automations => self.ranked_automations(cx).len(),
        }
    }

    fn pick_at(&mut self, source: PickerSource, index: usize, cx: &mut Context<Self>) -> bool {
        match source {
            PickerSource::Skills => {
                let Some(skill) = self.ranked_skills().get(index).cloned() else {
                    return false;
                };
                self.pick_skill(&skill, cx);
            }
            PickerSource::Files => {
                let Some(file) = self.ranked_files(cx).get(index).cloned() else {
                    return false;
                };
                self.pick_file(&file.file, cx);
            }
            PickerSource::Automations => {
                let Some(automation) = self.ranked_automations(cx).get(index).cloned() else {
                    return false;
                };
                self.pick_automation(automation, cx);
            }
        }
        true
    }

    pub fn ranked_skills(&self) -> Vec<PickerSkill> {
        let Some(token) = self.slash() else {
            return Vec::new();
        };
        let limit = if self.native {
            usize::MAX
        } else {
            SKILL_PICKER_LIMIT
        };
        let items = self.items();
        rank_skills(&items, &token.query, limit)
            .into_iter()
            .cloned()
            .collect()
    }

    pub fn ranked_files(&self, cx: &App) -> Vec<RankedFile> {
        let Some(token) = self.mention(cx) else {
            return Vec::new();
        };
        let project = self
            .context
            .as_ref()
            .is_some_and(|context| looks_like_project(&context.execution_cwd));
        let files = if project {
            let recents = self.context.as_ref().map_or_else(Vec::new, |context| {
                recent_files(&recents_key(self.env(), &context.execution_cwd), cx)
            });
            rank_mention_files(&self.files, &token.query, &recents, MENTION_PICKER_LIMIT)
        } else {
            Vec::new()
        };
        let notes = if notes_enabled(cx) {
            rank_note_files(&self.notes, &token.query, NOTE_PICKER_LIMIT)
        } else {
            Vec::new()
        };
        let seen: HashSet<String> = notes.iter().map(|note| note.file.path.clone()).collect();
        notes
            .into_iter()
            .chain(
                files
                    .into_iter()
                    .filter(|file| !seen.contains(&file.file.path)),
            )
            .collect()
    }

    fn clamp_active(&mut self, cx: &App) {
        let count = self.source(cx).map_or(0, |source| self.count(source, cx));
        self.list.clamp(count);
    }

    pub fn step(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        if self.mcp_open() {
            self.step_mcp(forward, cx);
            return true;
        }
        if self.folders_open() {
            self.step_folders(forward, cx);
            return true;
        }
        let Some(source) = self.source(cx) else {
            return false;
        };
        let count = self.count(source, cx);
        self.list.step(count, forward);
        cx.notify();
        true
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        if self.mcp_open() {
            self.close_mcp(true, cx);
            return true;
        }
        if self.folders_open() {
            self.close_folders(cx);
            return true;
        }
        if !self.is_open(cx) {
            return false;
        }
        self.dismissed = self.trigger.clone();
        cx.notify();
        true
    }

    pub fn complete(&mut self, cx: &mut Context<Self>) -> bool {
        if self.mcp_open() || self.folders_open() {
            return false;
        }
        let Some(source) = self.source(cx) else {
            return false;
        };
        self.pick_at(source, self.list.active, cx);
        true
    }

    pub fn enter(&mut self, cx: &mut Context<Self>) -> bool {
        if self.mcp_open() {
            self.pick_active_mcp(cx);
            return true;
        }
        if self.folders_open() {
            self.pick_active_folder(cx);
            return true;
        }
        if is_mcp_command(&self.text) {
            cx.emit(MenusEvent::Insert {
                text: String::new(),
                caret: 0,
            });
            self.open_mcp(0, cx);
            return true;
        }
        if self.folder_command_waits() {
            self.open_folders(cx);
            return true;
        }
        let Some(source) = self.source(cx) else {
            return false;
        };
        if self.pick_at(source, self.list.active, cx) {
            return true;
        }
        if source == PickerSource::Skills
            && self.slash().is_some_and(|token| token.query.is_empty())
        {
            return true;
        }
        self.dismiss(cx);
        false
    }

    fn pick_skill(&mut self, skill: &PickerSkill, cx: &mut Context<Self>) {
        let Some(token) = self.slash().cloned() else {
            return;
        };
        self.dismissed = self.trigger.clone();
        if skill.kind == PickerKind::App
            && skill.name == SESSION_FOLDER_COMMAND.name
            && self.can_place()
        {
            let (text, caret) = slash_insertion(&self.text, &token, &skill.invocation);
            cx.emit(MenusEvent::Insert { text, caret });
            self.open_folders(cx);
            return;
        }
        if skill.kind == PickerKind::App
            && [OPERATOR_COMMAND.name, OBJECTIVE_COMMAND.name].contains(&skill.name.as_str())
        {
            let text = mcp::without_token(&self.text, &(token.start..token.end));
            cx.emit(MenusEvent::Insert {
                text,
                caret: token.start,
            });
            cx.emit(if skill.name == OPERATOR_COMMAND.name {
                MenusEvent::TurnOnOperator
            } else {
                MenusEvent::AddObjective
            });
            return;
        }
        if skill.kind == PickerKind::App && skill.name == MCP_COMMAND.name {
            let text = mcp::without_token(&self.text, &(token.start..token.end));
            cx.emit(MenusEvent::Insert {
                text,
                caret: token.start,
            });
            self.open_mcp(token.start, cx);
            return;
        }
        if skill.kind == PickerKind::App {
            cx.emit(MenusEvent::Command {
                skill: skill.clone(),
                token,
            });
            cx.notify();
            return;
        }
        let (text, caret) = slash_insertion(&self.text, &token, &skill.invocation);
        cx.emit(MenusEvent::Insert { text, caret });
        cx.notify();
    }

    fn pick_file(&mut self, file: &ProjectFile, cx: &mut Context<Self>) {
        let Some(token) = self.mention(cx).cloned() else {
            return;
        };
        self.dismissed = self.trigger.clone();
        let label = if is_note_mention_path(&file.path) {
            file.relative.clone()
        } else {
            self.index.label(file).to_owned()
        };
        let text = replace_mention_token(&self.text, &token, &label);
        let caret = caret_after(&text, token.start, &label);
        cx.emit(MenusEvent::Insert { text, caret });
        cx.notify();
    }
}

fn query(trigger: Option<&Trigger>) -> Option<&str> {
    match trigger? {
        Trigger::Slash(token) | Trigger::Mention(token) | Trigger::Automation(token) => {
            Some(&token.query)
        }
    }
}

pub fn slash_insertion(text: &str, token: &Token, invocation: &str) -> (String, usize) {
    let text = replace_slash_token(text, token, invocation);
    let caret = caret_after(&text, token.start, invocation);
    (text, caret)
}

fn caret_after(text: &str, start: usize, inserted: &str) -> usize {
    let caret = start + 1 + inserted.encode_utf16().count();
    let next = text.encode_utf16().nth(caret);
    if next == Some(u16::from(b' ')) {
        caret + 1
    } else {
        caret
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;
    use minicode_connection::machines::Machines;

    #[gpui::test]
    fn a_settings_rescan_refreshes_the_held_mention_catalog_only_after_its_answer(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::settings::flow_tests::{Fixture, until};
        use crate::settings::remaining::tools::{Kind, Tools};
        use minicode_connection::minicode_protocol::sessions::{ProjectsList, ProjectsListParams};
        let fixture = Fixture::new(cx);
        let faults = fixture.faults();
        let project = faults
            .call::<ProjectsList>(ProjectsListParams { app: None })
            .remove(0);
        let menus =
            cx.new(|cx| ComposerMenus::new(fixture.machine.clone(), false, &[], cx.focus_handle()));
        menus.update(cx, |menus, cx| {
            menus.set_context(
                MenuContext {
                    session_id: None,
                    project_id: Some(project.id.clone()),
                    harness: "claude".into(),
                    project_cwd: project.cwd.clone(),
                    execution_cwd: project.cwd.clone(),
                },
                cx,
            )
        });
        until(cx, "initial catalog", |cx| {
            !menus.read(cx).catalog.skills.is_empty()
        });
        let (_, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            Tools::new(
                fixture.machine.clone(),
                Kind::Skills,
                Some(project.cwd),
                Some(project.id),
                cx,
            )
        });
        cx.simulate_a11y_activation();
        cx.run_until_parked();
        menus.update(cx, |menus, _| menus.catalog = SkillCatalog::default());
        faults.send(serde_json::json!({"action":"hold","topic":"skills"}));
        crate::settings::view::control_tests::click(cx, "Rescan skills");
        assert!(menus.read_with(cx, |menus, _| menus.catalog.skills.is_empty()));
        faults.send(serde_json::json!({"action":"release","topic":"skills"}));
        until(cx, "rescan replaces held mention catalog", |cx| {
            !menus.read(cx).catalog.skills.is_empty()
        });
    }

    #[gpui::test]
    fn changing_harness_discards_the_previous_catalog_and_pending_load(
        cx: &mut gpui::TestAppContext,
    ) {
        let runtime = minicode_connection::runtime().expect("connection runtime");
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let menus = cx.new(|cx| {
            ComposerMenus::new(
                Machine {
                    machines,
                    id: MachineId::local(),
                },
                false,
                &[],
                cx.focus_handle(),
            )
        });
        menus.update(cx, |menus, cx| {
            let mut context = MenuContext {
                session_id: None,
                project_id: None,
                harness: "claude".to_owned(),
                project_cwd: "~".to_owned(),
                execution_cwd: "~".to_owned(),
            };
            menus.set_context(context.clone(), cx);
            menus.catalog.skills.push(PickerSkill {
                name: "old".to_owned(),
                description: String::new(),
                invocation: "old".to_owned(),
                kind: PickerKind::App,
            });
            menus._skills = Some(Task::ready(()));
            context.harness = "pi".to_owned();
            menus.set_context(context, cx);
            assert!(menus.catalog.skills.is_empty());
            assert!(
                menus._skills.is_none(),
                "the previous context's load is dropped"
            );
        });
    }
}

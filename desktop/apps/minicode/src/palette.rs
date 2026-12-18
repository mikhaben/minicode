use std::sync::Arc;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Render, Subscription,
    Task, Window, div, prelude::*, px,
};
use minicode_app_client::rules::app_search as search;
use minicode_app_client::rules::file_ranking::{self, fuzzy_match};
use minicode_app_client::rules::paths::trim_slash;
use minicode_app_client::rules::workspace_tabs::FilePaneTab;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::history::{
    SessionSearchParams, SessionSearchResult, SessionsSearch,
};
use minicode_connection::minicode_protocol::search::{
    SearchOptions, SearchParams, SearchProject, SearchRef, SearchState, SearchTopic,
};
use minicode_connection::minicode_protocol::sessions::{HostProject, HostSessionSummary};
use minicode_connection::minicode_protocol::workspace::{
    FilesListProjectFiles, ProjectFilesParams,
};
use minicode_ui::palette::{
    Palette, PaletteEvent as KitEvent, PaletteGroup, PaletteIcon, PaletteLook, PaletteRow,
};
use minicode_ui::theme;

use crate::machine::Machine;
use crate::scope::host_path;

mod automations;
mod candidates;
mod index;
mod scope_buttons;
pub use automations::AutomationEntry;
pub use candidates::recency_bonus;
use scope_buttons::{ScopeButtons, empty_status};

#[derive(Default)]
pub struct SearchMemory(pub std::collections::HashMap<String, Vec<String>>);
impl gpui::Global for SearchMemory {}

pub fn recents_key(env: Option<&str>, cwd: &str) -> String {
    crate::scope::Scope {
        env: env.map(str::to_owned),
    }
    .id(trim_slash(cwd))
}

pub fn recent_files(key: &str, cx: &App) -> Vec<String> {
    cx.try_global::<SearchMemory>()
        .and_then(|memory| memory.0.get(key))
        .cloned()
        .unwrap_or_default()
}

pub fn remember_opened(file: &FilePaneTab, cx: &mut App) {
    let (env, cwd) = host_path(&file.cwd);
    let (_, path) = host_path(&file.path);
    if !file.path.is_empty() {
        remember_file(&recents_key(env.as_deref(), &cwd), &path, cx);
    }
}

pub fn remember_file(key: &str, path: &str, cx: &mut gpui::App) {
    let files = cx
        .default_global::<SearchMemory>()
        .0
        .entry(key.into())
        .or_default();
    files.retain(|old| old != path);
    files.insert(0, path.into());
    files.truncate(file_ranking::MAX_RECENTS);
}

const COMMAND_PREFIX: &str = ">";
const PALETTE_TOP: f32 = 0.12;
const PALETTE_WIDTH: f32 = 560.;
const PALETTE_MARGIN: f32 = 24.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    All,
    Files,
    Commands,
    Content,
}

pub enum PalettePicked {
    Picked(Picked),
    Dismiss,
}

pub struct PaletteView {
    pub palette: Entity<Palette>,
    header: Entity<ScopeButtons>,
    model: Entity<PaletteSearch>,
    mode: Mode,
    scope: search::SearchScope,
    rows: Vec<Row>,
    query: String,
    preference_error: Option<String>,
    rank_generation: u64,
    applied_generation: u64,
    applied_commands: bool,
    applied_query: String,
    applied_scope: search::SearchScope,
    applied_mode: Mode,
    ranking: bool,
    rank_task: Option<Task<()>>,
    _events: Subscription,
    _model: Subscription,
    _automations: Option<automations::AutomationFeed>,
}

impl EventEmitter<PalettePicked> for PaletteView {}
impl Focusable for PaletteView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.palette.focus_handle(cx)
    }
}

impl PaletteView {
    pub fn new(model: Entity<PaletteSearch>, mode: Mode, cx: &mut Context<Self>) -> Self {
        let scope = if matches!(mode, Mode::Files | Mode::Content) {
            search::SearchScope::Files
        } else {
            cx.try_global::<crate::settings::runtime::SettingsRuntime>()
                .and_then(|runtime| {
                    runtime
                        .store
                        .borrow()
                        .get("minicode.searchScope.v1")
                        .map(str::to_owned)
                })
                .and_then(|raw| serde_json::from_value(serde_json::Value::String(raw)).ok())
                .unwrap_or(search::SearchScope::All)
        };
        let parent = cx.weak_entity();
        let header = cx.new(|_| ScopeButtons {
            scope,
            parent,
            notices: Vec::new(),
            errors: Vec::new(),
            commands: false,
            automations: false,
            empty: None,
        });
        let mut look = PaletteLook::minicode(theme(cx), 0.85, minicode_ui::font::mono_family(cx));
        look.shadow.clear();
        let placeholder = "Search everything (type > for commands)";
        let palette = cx.new(|cx| Palette::new("minicode-palette", placeholder, look, cx));
        let events = cx.subscribe(
            &palette,
            |view: &mut Self, _, event: &KitEvent, cx| match event {
                KitEvent::Query(query) => {
                    view.query = query.clone();
                    let commands = query.trim().starts_with(COMMAND_PREFIX);
                    view.model.update(cx, |model, cx| {
                        if !commands {
                            model.set_query_content(query.clone(), cx);
                        } else {
                            model.set_query_content(String::new(), cx);
                        }
                    });
                    view.refresh(cx);
                }
                KitEvent::Pick(key) => {
                    view.pick_key(key, cx);
                }
                KitEvent::Submit(key) => {
                    view.submit_key(key.as_deref(), cx);
                }
                KitEvent::Dismiss => cx.emit(PalettePicked::Dismiss),
            },
        );
        let observed = cx.observe(&model, |view, _, cx| view.refresh(cx));
        let seeded = mode == Mode::Commands;
        let initial_mode = if seeded { Mode::All } else { mode };
        let mut view = Self {
            palette,
            header,
            model,
            mode: initial_mode,
            scope,
            rows: Vec::new(),
            query: String::new(),
            preference_error: None,
            rank_generation: 0,
            applied_generation: 0,
            applied_commands: false,
            applied_query: String::new(),
            applied_scope: scope,
            applied_mode: initial_mode,
            ranking: false,
            rank_task: None,
            _events: events,
            _model: observed,
            _automations: None,
        };
        view._automations = Some(view.follow_automations(cx));
        if seeded {
            let field = view.palette.read(cx).field().clone();
            field.update(cx, |field, cx| field.set_text(COMMAND_PREFIX, cx));
            view.query = COMMAND_PREFIX.to_owned();
        }
        view.refresh(cx);
        view
    }

    fn normalized_query(&self) -> (bool, String) {
        let commands = self.query.trim().starts_with(COMMAND_PREFIX);
        let query = self
            .query
            .trim()
            .trim_start_matches(COMMAND_PREFIX)
            .trim()
            .to_owned();
        (commands, query)
    }

    fn is_same_query(&self, commands: bool, query: &str) -> bool {
        self.applied_generation > 0
            && self.applied_commands == commands
            && self.applied_query == query
            && self.applied_scope == self.scope
            && self.applied_mode == self.mode
    }

    fn parse_row_key(key: &str) -> Option<(u64, usize)> {
        key.split_once(':').and_then(|(gen_str, idx_str)| {
            Some((gen_str.parse::<u64>().ok()?, idx_str.parse::<usize>().ok()?))
        })
    }

    fn pick_key(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some((row_gen, index)) = Self::parse_row_key(key)
            && row_gen == self.rank_generation
            && self.applied_generation == self.rank_generation
            && let Some(row) = self.rows.get(index)
        {
            cx.emit(PalettePicked::Picked(row.target.clone()));
        }
    }

    fn submit_key(&mut self, key: Option<&str>, cx: &mut Context<Self>) {
        if let Some(key) = key
            && let Some((row_gen, index)) = Self::parse_row_key(key)
            && row_gen == self.rank_generation
            && self.applied_generation == self.rank_generation
        {
            if let Some(row) = self.rows.get(index) {
                cx.emit(PalettePicked::Picked(row.target.clone()));
            }
            return;
        }
        if self.applied_generation != self.rank_generation {
            let (commands, query) = self.normalized_query();
            let same_query = self.is_same_query(commands, &query);
            let preserved = same_query
                .then(|| {
                    let (row_gen, index) = Self::parse_row_key(key?)?;
                    (row_gen == self.applied_generation)
                        .then(|| self.rows.get(index).map(|row| row.target.clone()))
                        .flatten()
                })
                .flatten();
            self.finish_ranking_now(cx);
            if let Some(target) = preserved {
                if self.rows.iter().any(|row| row.target == target) {
                    cx.emit(PalettePicked::Picked(target));
                }
                return;
            }
            if let Some(row) = self.rows.first() {
                cx.emit(PalettePicked::Picked(row.target.clone()));
            }
        }
    }

    fn finish_ranking_now(&mut self, cx: &mut Context<Self>) {
        self.rank_task = None;
        self.ranking = false;
        let (commands, query) = self.normalized_query();
        if commands {
            let ranked = self.rank_commands(&query, cx);
            self.apply_ranked(self.rank_generation, true, &query, Ok(ranked), cx);
            return;
        }
        let snapshot = self.model.read(cx).snapshot(&query, self.scope, self.mode);
        let outcome = index::rank_snapshot(&snapshot);
        self.apply_ranked(self.rank_generation, false, &query, outcome, cx);
    }

    fn rank_commands(&self, query: &str, cx: &App) -> Vec<index::RankedRow> {
        let model = self.model.read(cx);
        let mut ranked = model
            .candidates(true)
            .into_iter()
            .filter_map(|row| {
                let hit =
                    fuzzy_match(query, &row.label).or_else(|| fuzzy_match(query, &row.detail))?;
                Some((hit.score, row))
            })
            .collect::<Vec<_>>();
        ranked.sort_by(|(a, _), (b, _)| b.cmp(a));
        ranked
            .into_iter()
            .map(|(_, row)| {
                let highlights = fuzzy_match(query, &row.label)
                    .map(|hit| utf16_highlights(&row.label, &hit.positions))
                    .unwrap_or_default();
                index::RankedRow { row, highlights }
            })
            .collect()
    }

    fn header_state(&self, cx: &App) -> (Vec<String>, Vec<String>, bool, bool) {
        let model = self.model.read(cx);
        let notices = model.limit_notices(self.scope);
        let want_files = matches!(
            self.scope,
            search::SearchScope::All | search::SearchScope::Files
        );
        let want_sessions = matches!(
            self.scope,
            search::SearchScope::All | search::SearchScope::Conversations
        );
        let errors = [
            self.preference_error.clone(),
            want_files.then(|| model.error.clone()).flatten(),
            want_files.then(|| model.content_error.clone()).flatten(),
            want_sessions.then(|| model.session_error.clone()).flatten(),
        ]
        .into_iter()
        .flatten()
        .collect();
        let has_automations = !model.automations.is_empty();
        let searching = self.ranking || model.searching(want_files, want_sessions);
        (notices, errors, has_automations, searching)
    }

    fn sync_header_and_names(
        &mut self,
        commands: bool,
        query: &str,
        row_count: usize,
        cx: &mut Context<Self>,
    ) {
        let (notices, errors, has_automations, searching) = self.header_state(cx);
        let empty = empty_status(commands, has_automations, row_count, searching, query);
        self.header.update(cx, |header, cx| {
            header.notices = notices;
            header.errors = errors;
            header.commands = commands;
            header.empty = empty;
            cx.notify();
        });
        let header = (!commands || empty.is_some()).then(|| self.header.clone().into());
        self.palette.update(cx, |palette, cx| {
            if commands {
                palette.set_names("Command Palette", Some("Commands".into()), cx);
            } else {
                palette.set_names("Search", Some("Search results".into()), cx);
            }
            palette.set_header(header, cx);
        });
    }

    fn apply_ranked(
        &mut self,
        generation: u64,
        commands: bool,
        query: &str,
        outcome: Result<Vec<index::RankedRow>, String>,
        cx: &mut Context<Self>,
    ) {
        let ranked = match outcome {
            Ok(ranked) => ranked,
            Err(error) => {
                self.model.update(cx, |model, _| model.error = Some(error));
                Vec::new()
            }
        };
        let preserved_target = self
            .is_same_query(commands, query)
            .then(|| {
                let active = self.palette.read(cx).active();
                self.rows.get(active).map(|row| row.target.clone())
            })
            .flatten();
        self.applied_generation = generation;
        self.applied_commands = commands;
        self.applied_query = query.to_owned();
        self.applied_scope = self.scope;
        self.applied_mode = self.mode;
        self.rows = ranked.iter().map(|entry| entry.row.clone()).collect();
        let next_active = preserved_target
            .as_ref()
            .and_then(|target| self.rows.iter().position(|row| &row.target == target))
            .unwrap_or(0);
        let rows = ranked
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                let mut result = PaletteRow::new(
                    format!("{generation}:{index}"),
                    entry.row.label.clone(),
                );
                result.detail = (!entry.row.detail.is_empty()).then(|| entry.row.detail.into());
                result.highlights = entry.highlights;
                result.icon = Some(entry.row.icon);
                if matches!(&entry.row.target, Picked::Command(command) if command == "View: Reload")
                {
                    result.keystroke = Some(crate::shortcuts::shortcut_label("cmd-shift-r").into());
                }
                result
            })
            .collect::<Vec<_>>();
        let row_count = rows.len();
        let groups = if rows.is_empty() {
            Vec::new()
        } else {
            vec![PaletteGroup { title: None, rows }]
        };
        self.sync_header_and_names(commands, query, row_count, cx);
        self.palette.update(cx, |palette, cx| {
            palette.set_groups_with_active(groups, next_active, cx);
        });
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        gpui::frame_stats::count("palette refreshes");
        let (commands, query) = self.normalized_query();
        self.rank_generation += 1;
        let generation = self.rank_generation;
        self.rank_task = None;
        self.ranking = false;
        if commands {
            let ranked = self.rank_commands(&query, cx);
            self.apply_ranked(generation, true, &query, Ok(ranked), cx);
            return;
        }
        let scope_changed = self.scope != self.applied_scope || self.mode != self.applied_mode;
        let snapshot = self.model.read(cx).snapshot(&query, self.scope, self.mode);
        if !snapshot.needs_background() {
            #[cfg(test)]
            if snapshot
                .files
                .as_ref()
                .is_some_and(|files| !files.is_empty())
                && !query.is_empty()
            {
                gpui::frame_stats::count("palette sync file scans");
            }
            let outcome = index::rank_snapshot(&snapshot);
            self.apply_ranked(generation, false, &query, outcome, cx);
            return;
        }
        if scope_changed {
            self.rows.clear();
            self.applied_scope = self.scope;
            self.applied_mode = self.mode;
            self.palette.update(cx, |palette, cx| {
                palette.set_groups(Vec::new(), cx);
            });
        }
        self.ranking = true;
        self.sync_header_and_names(false, &query, self.rows.len(), cx);
        self.rank_task = Some(cx.spawn(async move |view, cx| {
            let outcome = cx
                .background_spawn(async move { index::rank_snapshot(&snapshot) })
                .await;
            let _ = view.update(cx, |view, cx| {
                if generation != view.rank_generation {
                    return;
                }
                view.rank_task = None;
                view.ranking = false;
                view.apply_ranked(generation, false, &query, outcome, cx);
            });
        }));
        cx.notify();
    }

    pub fn scope(&self) -> search::SearchScope {
        self.scope
    }

    pub fn model(&self) -> &Entity<PaletteSearch> {
        &self.model
    }

    pub fn set_scope(&mut self, scope: search::SearchScope, cx: &mut Context<Self>) {
        if self.mode == Mode::Content {
            self.mode = Mode::All;
        }
        self.scope = scope;
        self.header.update(cx, |header, cx| {
            header.scope = scope;
            cx.notify();
        });
        if let Some(runtime) = cx
            .try_global::<crate::settings::runtime::SettingsRuntime>()
            .cloned()
        {
            let value = serde_json::to_value(scope).expect("search scope serializes");
            if let Err(error) = runtime.store.borrow_mut().set(
                "minicode.searchScope.v1",
                value.as_str().expect("search scopes are strings"),
            ) {
                self.preference_error = Some(error.into());
            } else {
                self.preference_error = None;
            }
        }
        self.refresh(cx);
    }
}

pub fn utf16_highlights(label: &str, positions: &[usize]) -> Vec<std::ops::Range<usize>> {
    let mut units = 0;
    label
        .char_indices()
        .filter_map(|(byte, ch)| {
            let start = units;
            units += ch.len_utf16();
            positions
                .iter()
                .any(|position| (start..units).contains(position))
                .then_some(byte..byte + ch.len_utf8())
        })
        .collect()
}

impl Render for PaletteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("Palette")
            .on_action(
                cx.listener(|view, action: &crate::shortcuts::Invoke, _, cx| {
                    let scope = match action.command.as_str() {
                        "Search: All" => search::SearchScope::All,
                        "Search: Conversations" => search::SearchScope::Conversations,
                        "Search: Files" => search::SearchScope::Files,
                        "Search: Projects" => search::SearchScope::Projects,
                        _ => {
                            cx.propagate();
                            return;
                        }
                    };
                    view.set_scope(scope, cx);
                }),
            )
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_start()
            .pt(window.viewport_size().height * PALETTE_TOP)
            .occlude()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(PalettePicked::Dismiss)),
            )
            .child(
                div()
                    .w(px(PALETTE_WIDTH.min(
                        f32::from(window.viewport_size().width) - PALETTE_MARGIN,
                    )))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.palette.clone()),
            )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picked {
    File {
        path: String,
        line: Option<u64>,
        column: Option<u64>,
    },
    Session {
        project_id: String,
        session_id: String,
    },
    Message {
        session_id: String,
        block_id: String,
    },
    Project(String),
    Automation(String),
    Command(String),
}

#[derive(Clone, Debug)]
pub struct Row {
    pub label: String,
    pub detail: String,
    pub target: Picked,
    pub icon: PaletteIcon,
}

pub struct PaletteSearch {
    machine: Machine,
    cwd: String,
    pub query: String,
    files: Arc<file_ranking::ProjectFileIndex>,
    pub recents: Vec<String>,
    pub sessions: Arc<[HostSessionSummary]>,
    pub projects: Vec<HostProject>,
    pub automations: Vec<AutomationEntry>,
    pub content: Option<SearchState>,
    pub messages: SessionSearchResult,
    pub truncated_files: bool,
    pub error: Option<String>,
    pub content_error: Option<String>,
    pub session_error: Option<String>,
    pub loading_files: bool,
    pub searching_messages: bool,
    pub searching_content: bool,
    search_id: String,
    generation: u64,
    index: Option<Task<()>>,
    search: Option<Task<()>>,
    session_search: Option<Task<()>>,
    results: Option<Task<()>>,
}

impl PaletteSearch {
    pub fn searching(&self, files: bool, sessions: bool) -> bool {
        (files && (self.loading_files || self.searching_content))
            || (sessions && self.searching_messages)
    }

    pub fn limit_notices(&self, scope: search::SearchScope) -> Vec<String> {
        let files = !self.cwd.is_empty()
            && matches!(scope, search::SearchScope::All | search::SearchScope::Files);
        let sessions = matches!(
            scope,
            search::SearchScope::All | search::SearchScope::Conversations
        );
        let mut notices = Vec::new();
        if files && self.truncated_files {
            notices.push(
                if self.files.len() == 20_000 {
                    "Showing the first 20,000 files"
                } else {
                    "File list incomplete"
                }
                .into(),
            );
        }
        if files && !self.query.trim().is_empty() {
            notices.push(format!("{}Text search: 500 matches, 4 MiB output; fallback: 20,000 files, 512 KiB per file.", if self.content.as_ref().is_some_and(|content| content.truncated) { "Results limited. " } else { "" }));
        }
        if sessions && self.messages.truncated {
            notices.push(
                if self.messages.hits.len() == 80 {
                    "Showing the first 80 conversation matches."
                } else {
                    "Conversation search incomplete."
                }
                .into(),
            );
        }
        notices
    }

    pub fn new(
        machine: Machine,
        cwd: String,
        sessions: Vec<HostSessionSummary>,
        projects: Vec<HostProject>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut search = Self {
            machine,
            cwd,
            query: String::new(),
            files: Arc::new(file_ranking::ProjectFileIndex::default()),
            recents: Vec::new(),
            sessions: Arc::from(sessions),
            projects,
            automations: Vec::new(),
            content: None,
            messages: SessionSearchResult::default(),
            truncated_files: false,
            error: None,
            content_error: None,
            session_error: None,
            loading_files: true,
            searching_messages: false,
            searching_content: false,
            search_id: uuid::Uuid::new_v4().to_string(),
            generation: 0,
            index: None,
            search: None,
            session_search: None,
            results: None,
        };
        if search.cwd.is_empty() {
            search.loading_files = false;
            return search;
        }
        let request = search.machine.request::<FilesListProjectFiles>(
            ProjectFilesParams {
                cwd: search.cwd.clone(),
            },
            cx,
        );
        search.index = Some(cx.spawn(async move |search, cx| {
            let result = request.await;
            let built = match result {
                Ok(index) => {
                    let (root, files, truncated) = (index.root, index.files, index.truncated);
                    let built = cx
                        .background_spawn(async move {
                            let built = Arc::new(
                                file_ranking::ProjectFileIndex::from_relative_paths(&root, files),
                            );
                            (root, truncated, built)
                        })
                        .await;
                    Ok(built)
                }
                Err(error) => Err(error),
            };
            let _ = search.update(cx, |search, cx| {
                search.loading_files = false;
                match built {
                    Ok((root, truncated, built)) => {
                        search.cwd = root;
                        search.files = built;
                        search.truncated_files = truncated;
                    }
                    Err(error) => search.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        search
    }

    pub fn set_files(&mut self, cwd: String, files: Vec<String>, truncated: bool) {
        self.files = Arc::new(file_ranking::ProjectFileIndex::from_relative_paths(
            &cwd, files,
        ));
        self.cwd = cwd;
        self.truncated_files = truncated;
        self.loading_files = false;
    }

    pub(crate) fn set_sessions(
        &mut self,
        sessions: Vec<HostSessionSummary>,
        cx: &mut Context<Self>,
    ) {
        if self.sessions.as_ref() == sessions.as_slice() {
            return;
        }
        self.sessions = Arc::from(sessions);
        cx.notify();
    }

    fn snapshot(
        &self,
        query: &str,
        scope: search::SearchScope,
        mode: Mode,
    ) -> index::SearchSnapshot {
        let want_files = matches!(scope, search::SearchScope::All | search::SearchScope::Files);
        let want_sessions = matches!(
            scope,
            search::SearchScope::All | search::SearchScope::Conversations
        );
        let want_projects = matches!(
            scope,
            search::SearchScope::All | search::SearchScope::Projects
        );
        let want_automations = matches!(
            scope,
            search::SearchScope::All | search::SearchScope::Automations
        );
        let files = (want_files && mode != Mode::Content && !self.files.is_empty())
            .then(|| self.files.clone());
        let sessions = (want_sessions && !self.sessions.is_empty()).then(|| self.sessions.clone());
        let machine_env = (self.machine.id != minicode_connection::machines::MachineId::local())
            .then(|| self.machine.id.0.clone());
        index::SearchSnapshot {
            query: query.to_owned(),
            scope,
            mode,
            now_ms: jiff::Timestamp::now().as_millisecond(),
            machine_env,
            files,
            recents: if want_files && mode != Mode::Content {
                self.recents.clone()
            } else {
                Vec::new()
            },
            sessions,
            messages: (want_sessions && !self.messages.hits.is_empty())
                .then(|| self.messages.clone()),
            projects: if want_projects && !query.is_empty() {
                self.projects.clone()
            } else {
                Vec::new()
            },
            automations: if want_automations && !query.is_empty() {
                self.automations.clone()
            } else {
                Vec::new()
            },
            content: want_files.then(|| self.content.clone()).flatten(),
        }
    }

    pub fn query_content(&mut self, query: String, cx: &mut Context<Self>) {
        self.set_query_content(query, cx);
        cx.notify();
    }

    fn set_query_content(&mut self, query: String, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.query = query;
        self.content = None;
        self.messages = SessionSearchResult::default();
        self.content_error = None;
        self.session_error = None;
        self.results = None;
        self.search = None;
        self.session_search = None;
        self.searching_messages = false;
        self.searching_content = false;
        if self.query.trim().is_empty() {
            return;
        }
        self.searching_messages = true;
        let machine = self.machine.clone();
        let query = self.query.clone();
        self.session_search = Some(cx.spawn(async move |search, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(200))
                .await;
            let request = cx.update(|cx| {
                machine.request::<SessionsSearch>(
                    SessionSearchParams {
                        query,
                        project_id: None,
                        include_archived: false,
                        limit: 80,
                        app: None,
                    },
                    cx,
                )
            });
            let result = request.await;
            let _ = search.update(cx, |search, cx| {
                if generation != search.generation {
                    return;
                }
                search.searching_messages = false;
                match result {
                    Ok(result) => search.messages = result,
                    Err(error) => search.session_error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        if self.cwd.is_empty() {
            return;
        }
        self.searching_content = true;
        self.search_id = uuid::Uuid::new_v4().to_string();
        let search_id = self.search_id.clone();
        let machine = self.machine.clone();
        let params = SearchParams {
            search_id: search_id.clone(),
            root: self.cwd.clone(),
            query: self.query.clone(),
            options: SearchOptions::default(),
        };
        self.search = Some(cx.spawn(async move |search, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(200))
                .await;
            let active = search
                .update(cx, |search, cx| {
                    if generation != search.generation {
                        return false;
                    }
                    let subscribed = machine.subscribe::<SearchTopic>(
                        SearchRef {
                            search_id: search_id.clone(),
                        },
                        cx,
                    );
                    search.results = Some(cx.spawn(async move |search, cx| {
                        let mut feed = match subscribed {
                            Ok(feed) => feed,
                            Err(error) => {
                                let _ = search.update(cx, |search, cx| {
                                    if generation != search.generation {
                                        return;
                                    }
                                    search.content_error = Some(error.to_string());
                                    cx.notify();
                                });
                                return;
                            }
                        };
                        while let Some(step) = feed.next().await {
                            if search
                                .update(cx, |search, cx| {
                                    if generation != search.generation {
                                        return;
                                    }
                                    match step {
                                        Ok(
                                            Step::Snapshot { data, .. } | Step::Event { data, .. },
                                        ) => {
                                            search.content_error = data.error.clone();
                                            search.content = Some(data);
                                        }
                                        Err(error) => {
                                            search.content_error = Some(error.to_string())
                                        }
                                        Ok(_) => {
                                            search.content_error = Some(
                                                "Content search ended; search again to reconnect"
                                                    .into(),
                                            )
                                        }
                                    }
                                    cx.notify();
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                    }));
                    true
                })
                .unwrap_or(false);
            if !active {
                return;
            }
            let request = cx.update(|cx| machine.request::<SearchProject>(params, cx));
            let result = request.await;
            let _ = search.update(cx, |search, cx| {
                if generation != search.generation {
                    return;
                }
                search.searching_content = false;
                match result {
                    Ok(state) => {
                        search.content_error = state.error.clone();
                        search.content = Some(state);
                    }
                    Err(error) => search.content_error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    pub fn search_rows(&self, query: &str, scope: search::SearchScope) -> Result<Vec<Row>, String> {
        let snapshot = self.snapshot(query, scope, Mode::All);
        index::rank_snapshot(&snapshot)
            .map(|ranked| ranked.into_iter().map(|entry| entry.row).collect())
    }
}

#[cfg(test)]
mod audit_tests;
#[cfg(test)]
mod automation_scope_tests;
#[cfg(test)]
mod icon_tests;
#[cfg(test)]
mod perf_tests;

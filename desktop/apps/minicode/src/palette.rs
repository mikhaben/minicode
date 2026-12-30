use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Render, Subscription,
    Task, Window, div, prelude::*, px,
};
use minicode_app_client::rules::app_search as search;
use minicode_app_client::rules::file_ranking::{self, fuzzy_match};
use minicode_app_client::rules::paths::trim_slash;
use minicode_app_client::rules::workspace_tabs::FilePaneTab;
use minicode_ui::palette::{
    Palette, PaletteEvent as KitEvent, PaletteGroup, PaletteIcon, PaletteLook, PaletteRow,
};
use minicode_ui::theme;

use crate::scope::host_path;

mod automations;
mod candidates;
mod index;
mod records;
mod scope_buttons;
mod search_model;
pub use automations::AutomationEntry;
pub use candidates::{recency_bonus, recency_decay};
use scope_buttons::{ScopeButtons, empty_status};
pub use search_model::PaletteSearch;

const ARCHIVED_SETTING_KEY: &str = "minicode.searchArchived.v1";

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
    include_archived: bool,
    rows: Vec<Row>,
    query: String,
    preference_error: Option<String>,
    rank_generation: u64,
    applied_generation: u64,
    applied_commands: bool,
    applied_query: String,
    applied_scope: search::SearchScope,
    applied_mode: Mode,
    applied_archived: bool,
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
        let model_state = model.read(cx);
        let notes = model_state.has_notes_scope(cx);
        let jobs = model_state.local_machine.is_some();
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
                .filter(|scope| match scope {
                    search::SearchScope::Notes => notes,
                    search::SearchScope::Jobs => jobs,
                    _ => true,
                })
                .unwrap_or(search::SearchScope::All)
        };
        let include_archived = cx
            .try_global::<crate::settings::runtime::SettingsRuntime>()
            .and_then(|runtime| {
                runtime
                    .store
                    .borrow()
                    .get(ARCHIVED_SETTING_KEY)
                    .map(|raw| raw != "false")
            })
            .unwrap_or(true);
        if matches!(scope, search::SearchScope::All | search::SearchScope::Files) {
            model.update(cx, |model, cx| model.ensure_files_loaded(cx));
        }
        if mode != Mode::Commands {
            model.update(cx, |model, cx| {
                model.ensure_records_loaded(scope, false, cx)
            });
        }
        let parent = cx.weak_entity();
        let header = cx.new(|_| ScopeButtons {
            scope,
            include_archived,
            parent,
            notices: Vec::new(),
            errors: Vec::new(),
            commands: false,
            automations: false,
            notes,
            jobs,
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
                    let scope = view.scope;
                    let include_archived = view.include_archived;
                    view.model.update(cx, |model, cx| {
                        if !commands {
                            model.set_query_content(query.clone(), scope, include_archived, cx);
                        } else {
                            model.set_query_content(String::new(), scope, include_archived, cx);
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
            include_archived,
            rows: Vec::new(),
            query: String::new(),
            preference_error: None,
            rank_generation: 0,
            applied_generation: 0,
            applied_commands: false,
            applied_query: String::new(),
            applied_scope: scope,
            applied_mode: initial_mode,
            applied_archived: include_archived,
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
            && self.applied_archived == self.include_archived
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
            let preserve_selection =
                self.is_same_query(commands, &query) && self.palette.read(cx).has_user_navigation();
            let preserved = preserve_selection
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
        let snapshot =
            self.model
                .read(cx)
                .snapshot(&query, self.scope, self.mode, self.include_archived);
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

    fn header_state(&self, commands: bool, cx: &App) -> (Vec<String>, Vec<String>, bool) {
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
        .chain(model.record_errors(self.scope).filter(|_| !commands))
        .collect();
        let searching = self.ranking
            || model.searching(want_files, want_sessions)
            || model.searching_records(self.scope);
        (notices, errors, searching)
    }

    fn sync_header_and_names(
        &mut self,
        commands: bool,
        query: &str,
        row_count: usize,
        cx: &mut Context<Self>,
    ) {
        let (notices, errors, searching) = self.header_state(commands, cx);
        let scope = self.scope;
        let record_error = !commands
            && !searching
            && !errors.is_empty()
            && matches!(
                scope,
                search::SearchScope::Notes | search::SearchScope::Jobs
            );
        let empty = (!record_error)
            .then(|| empty_status(commands, scope, row_count, searching, query))
            .flatten();
        let include_archived = self.include_archived;
        self.header.update(cx, |header, cx| {
            let changed = header.notices != notices
                || header.errors != errors
                || header.commands != commands
                || header.empty != empty
                || header.scope != scope
                || header.include_archived != include_archived;
            if changed {
                header.notices = notices;
                header.errors = errors;
                header.commands = commands;
                header.empty = empty;
                header.scope = scope;
                header.include_archived = include_archived;
                cx.notify();
            }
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
        let preserve_selection =
            self.is_same_query(commands, query) && self.palette.read(cx).has_user_navigation();
        let preserved_target = preserve_selection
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
        self.applied_archived = self.include_archived;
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
        let snapshot =
            self.model
                .read(cx)
                .snapshot(&query, self.scope, self.mode, self.include_archived);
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

    pub fn include_archived(&self) -> bool {
        self.include_archived
    }

    pub fn model(&self) -> &Entity<PaletteSearch> {
        &self.model
    }

    pub fn set_include_archived(&mut self, include: bool, cx: &mut Context<Self>) {
        if self.include_archived == include {
            return;
        }
        self.include_archived = include;
        self.palette
            .update(cx, |palette, _| palette.reset_user_navigation());
        if let Some(runtime) = cx
            .try_global::<crate::settings::runtime::SettingsRuntime>()
            .cloned()
        {
            if let Err(error) = runtime
                .store
                .borrow_mut()
                .set(ARCHIVED_SETTING_KEY, if include { "true" } else { "false" })
            {
                self.preference_error = Some(error.into());
            } else {
                self.preference_error = None;
            }
        }
        let (commands, _) = self.normalized_query();
        if !commands {
            let query = self.query.clone();
            let scope = self.scope;
            self.model.update(cx, |model, cx| {
                model.set_query_content(query, scope, include, cx);
            });
        }
        self.refresh(cx);
    }

    pub fn set_scope(&mut self, scope: search::SearchScope, cx: &mut Context<Self>) {
        let changed = self.scope != scope || self.mode == Mode::Content;
        if self.mode == Mode::Content {
            self.mode = Mode::All;
        }
        self.scope = scope;
        if changed {
            self.palette
                .update(cx, |palette, _| palette.reset_user_navigation());
        }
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
        if changed {
            let (commands, _) = self.normalized_query();
            if !commands {
                let query = self.query.clone();
                let include_archived = self.include_archived;
                self.model.update(cx, |model, cx| {
                    model.set_query_content(query, scope, include_archived, cx);
                });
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
    Note(String),
    Job(String),
    Command(String),
}

#[derive(Clone, Debug)]
pub struct Row {
    pub label: String,
    pub detail: String,
    pub target: Picked,
    pub icon: PaletteIcon,
}

#[cfg(test)]
mod audit_tests;
#[cfg(test)]
mod automation_scope_tests;
#[cfg(test)]
mod icon_tests;
#[cfg(test)]
mod perf_tests;
#[cfg(test)]
mod ranking_tests;

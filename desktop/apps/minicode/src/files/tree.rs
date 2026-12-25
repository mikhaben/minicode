use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, ExternalPaths, FocusHandle,
    Focusable, FontWeight, Hsla, KeyBinding, MouseButton, MouseDownEvent, Pixels, Point,
    PromptLevel, SharedString, Subscription, Task, Window, actions, div, list, prelude::*, px,
    relative,
};
use minicode_app_client::rules::editor_preflight::is_equal_or_inside;
use minicode_app_client::rules::file_names::{
    NameIssue, NameIssueKind, Severity, dirs_touched_by_create, dirs_touched_by_move, leaf_name,
    validate_file_name, well_formed_file_name,
};
use minicode_app_client::rules::paths::parent_path;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::git::{GitDiffIndex, GitFileStatus};
use minicode_connection::minicode_protocol::workspace::{
    CreateParams, DirEntry, FileParams, FilesCopy, FilesCreate, FilesDelete, FilesListDir,
    FilesMove, FilesRename, RenameParams, TransferParams,
};
use minicode_display::paths::display_path;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::file_icon::{file_type_icon, folder_type_icon, open_folder_type_icon};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::list::{Row, RowList};
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Anchor, Dismiss};
use minicode_ui::theme::theme;

#[cfg(test)]
use super::watch::POLL_INTERVAL;
use crate::files::file_actions::{
    FileAction, FileActionFailure, OPEN_IN_BROWSER_LABEL, REVEAL_ICON, REVEAL_LABEL,
    dispatch_file_action, is_html_file,
};
use crate::files::git_status::{StatusMap, status_maps};
use crate::files::row_drag::{DraggedFile, FileDragPreview};
use crate::machine::Machine;
use minicode_ui::type_scale::{PX_11, PX_12, PX_14, TextStep};
mod ops;
mod render;
#[cfg(test)]
mod transfer_tests;

pub const ROW: f32 = 30.;
const OVERDRAW: f32 = 300.;
const ENTRY_TEXT: TextStep = PX_14;
const NOTE_TEXT: TextStep = PX_12;
const NOTE_LINE: f32 = 16.;
const HEADER_HEIGHT: f32 = 36.;
const HEADER_PAD_X: f32 = 8.;
const HEADER_BUTTON_HEIGHT: f32 = 24.;
const HEADER_ICON: f32 = 14.;
const ICON_STROKE: f32 = 1.75;
const ROOT_HEIGHT: f32 = 32.;
const ROOT_TEXT: TextStep = PX_11;
const ROOT_TRACKING: f32 = 0.08;
const CHEVRON_BOX: f32 = 16.;
const CHEVRON: f32 = 14.;
const TYPE_ICON: f32 = 16.;
const ROW_GAP: f32 = 4.;
const ROW_PAD_LEFT: f32 = 8.;
const NOTE_PAD_LEFT: f32 = 28.;
const DEPTH_STEP: f32 = 12.;
const PAD_RIGHT: f32 = 8.;
const NAME_BOX_HEIGHT: f32 = 20.;
const NAME_BOX_PAD_X: f32 = 4.;
const CUT_OPACITY: f32 = 0.5;
const LIFTED_OPACITY: f32 = 0.5;
const DROP_TINT: f32 = 0.2;
const LABEL_LEADING: f32 = 1.3;
const MENU_WIDTH: f32 = 220.;
const ERROR_PAD_X: f32 = 12.;
const ERROR_PAD_Y: f32 = 4.;
pub const LOADING: &str = "Loading…";
pub const EMPTY_NAME: &str = "A file or folder name must be provided.";
pub const SLASH_NAME: &str = "A file or folder name cannot start with a slash.";
pub const WHITESPACE_NAME: &str = "Leading or trailing whitespace detected in file or folder name.";
pub const PASTE_INTO_ITSELF: &str = "Cannot paste a folder into itself.";

const MOD: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl+"
};
const SHIFT: &str = if cfg!(target_os = "macos") {
    "⇧"
} else {
    "Shift+"
};

actions!(
    file_tree,
    [
        RenameSelected,
        DeleteSelected,
        ClearCut,
        CopyEntry,
        CutEntry,
        PasteEntry,
        CopyPath,
        CancelName
    ]
);

pub fn bind_keys(cx: &mut App) {
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let tree = Some("FileTree");
    cx.bind_keys([
        KeyBinding::new("f2", RenameSelected, tree),
        KeyBinding::new("delete", DeleteSelected, tree),
        KeyBinding::new("backspace", DeleteSelected, tree),
        KeyBinding::new("escape", ClearCut, tree),
        KeyBinding::new(&format!("{m}-c"), CopyEntry, tree),
        KeyBinding::new(&format!("{m}-x"), CutEntry, tree),
        KeyBinding::new(&format!("{m}-v"), PasteEntry, tree),
        KeyBinding::new(&format!("{m}-shift-c"), CopyPath, tree),
        KeyBinding::new("escape", CancelName, Some("FileTreeName")),
    ]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeEvent {
    Open {
        path: String,
        pin: bool,
    },
    OpenMatch {
        path: String,
        line: u64,
        column: u64,
        pin: bool,
    },
    Moved {
        from: String,
        to: String,
    },
    Deleted(String),
    OpenTerminal(String),
    FileActionFailed(Box<FileActionFailure>),
    Search,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Clip {
    cut: bool,
    path: String,
    is_dir: bool,
}

#[derive(Clone, Debug)]
struct Target {
    path: String,
    is_dir: bool,
    root: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Naming {
    Create {
        id: u64,
        parent: String,
        is_dir: bool,
    },
    Rename {
        path: String,
        is_dir: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Note {
        depth: usize,
        text: String,
    },
    Entry {
        entry: DirEntry,
        depth: usize,
        open: bool,
    },
    Name {
        depth: usize,
        is_dir: bool,
    },
    Issue {
        depth: usize,
        text: Vec<(String, bool)>,
        error: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LineKey {
    Note(usize, String),
    Entry(String),
    Name(usize),
    Issue(usize),
}

fn line_row(line: &Line) -> Row<LineKey> {
    let mut hasher = DefaultHasher::new();
    let key = match line {
        Line::Note { depth, text } => LineKey::Note(*depth, text.clone()),
        Line::Entry { entry, depth, open } => {
            (&entry.name, entry.is_dir, entry.ignored, depth, open).hash(&mut hasher);
            LineKey::Entry(entry.path.clone())
        }
        Line::Name { depth, is_dir } => {
            is_dir.hash(&mut hasher);
            LineKey::Name(*depth)
        }
        Line::Issue { depth, text, error } => {
            (text, error).hash(&mut hasher);
            LineKey::Issue(*depth)
        }
    };
    Row {
        key,
        signature: hasher.finish(),
    }
}

#[derive(Clone, Default)]
struct Saved {
    expanded: HashSet<String>,
    selected: Option<String>,
}

pub struct FileTree {
    machine: Machine,
    local: bool,
    cwd: String,
    label: Option<String>,
    enabled: bool,
    show_excluded: bool,
    expanded: HashSet<String>,
    selected: Option<String>,
    saved: HashMap<String, Saved>,
    dirs: HashMap<String, Result<Vec<DirEntry>, String>>,
    reading: HashMap<String, u64>,
    naming: Option<Naming>,
    name: Entity<Field>,
    name_attempted: bool,
    name_busy: bool,
    name_error: Option<String>,
    clip: Option<Clip>,
    menu: Option<(Target, Point<Pixels>)>,
    drag_over: Option<String>,
    lifted: Option<String>,
    op_error: Option<String>,
    search: Option<(Entity<super::project_search::ProjectSearch>, Subscription)>,
    statuses: StatusMap,
    git: Option<crate::source_control::resource::Binding<GitDiffIndex>>,
    lines: Vec<Line>,
    rows: RowList<LineKey>,
    focus: FocusHandle,
    next_id: u64,
    _subscriptions: Vec<Subscription>,
    _poll: Option<Task<()>>,
}

impl EventEmitter<TreeEvent> for FileTree {}

impl Focusable for FileTree {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub fn clipboard_file_paths(item: &ClipboardItem) -> Vec<String> {
    item.entries()
        .iter()
        .flat_map(|entry| match entry {
            gpui::ClipboardEntry::ExternalPaths(paths) => paths
                .paths()
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            _ => Vec::new(),
        })
        .collect()
}

pub fn rebase_path(path: &str, from: &str, to: &str) -> String {
    if path == from {
        return to.to_owned();
    }
    match path.strip_prefix(&format!("{from}/")) {
        Some(rest) => format!("{to}/{rest}"),
        None => path.to_owned(),
    }
}

fn problem(error: CommandError) -> String {
    match error {
        CommandError::Server(error) => error.message,
        other => other.to_string(),
    }
}

fn issue_text(issue: &NameIssue) -> Vec<(String, bool)> {
    match issue.kind {
        NameIssueKind::Empty => vec![(EMPTY_NAME.into(), false)],
        NameIssueKind::Slash => vec![(SLASH_NAME.into(), false)],
        NameIssueKind::Exists => vec![
            ("A file or folder ".into(), false),
            (issue.name.clone(), true),
            (
                " already exists at this location. Please choose a different name.".into(),
                false,
            ),
        ],
        NameIssueKind::Invalid => vec![
            ("The name ".into(), false),
            (issue.name.clone(), true),
            (
                " is not valid as a file or folder name. Please choose a different name.".into(),
                false,
            ),
        ],
        NameIssueKind::Whitespace => vec![(WHITESPACE_NAME.into(), false)],
    }
}

fn git_ink(status: GitFileStatus, theme: &Theme) -> Option<Hsla> {
    match status {
        GitFileStatus::Modified => Some(theme.needs),
        GitFileStatus::Added | GitFileStatus::Untracked => Some(theme.done),
        GitFileStatus::Deleted => Some(theme.failed),
        GitFileStatus::Unknown => None,
    }
}

impl FileTree {
    pub fn new(machine: Machine, local: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| Field::new(FieldKind::SingleLine, cx));
        let name_focus = name.focus_handle(cx);
        let subscriptions = vec![
            cx.subscribe_in(&name, window, |tree, _, event, window, cx| match event {
                FieldEvent::Submit => tree.finish_name(true, window, cx),
                FieldEvent::Changed => {
                    tree.name_error = None;
                    tree.rebuild(cx);
                }
                _ => {}
            }),
            cx.observe_window_activation(window, |tree, window, cx| {
                if window.is_window_active() {
                    tree.resume(cx);
                }
            }),
            cx.on_blur(&name_focus, window, |tree, window, cx| {
                if tree.naming.is_some() && !tree.name_busy {
                    let ok = tree
                        .issue(cx)
                        .is_none_or(|issue| issue.severity != Severity::Error);
                    tree.finish_name(ok, window, cx);
                }
            }),
        ];
        let rows = RowList::with_uniform_item_height(px(OVERDRAW), px(ROW));
        let scrolling = cx.weak_entity();
        minicode_ui::list::after_scroll(rows.state(), move |cx| {
            let _ = scrolling.update(cx, |tree, cx| {
                if tree.menu.take().is_some() {
                    cx.notify();
                }
            });
        });
        Self {
            machine,
            local,
            cwd: String::new(),
            label: None,
            enabled: false,
            show_excluded: false,
            expanded: HashSet::new(),
            selected: None,
            saved: HashMap::new(),
            dirs: HashMap::new(),
            reading: HashMap::new(),
            naming: None,
            name,
            name_attempted: false,
            name_busy: false,
            name_error: None,
            clip: None,
            menu: None,
            drag_over: None,
            lifted: None,
            op_error: None,
            search: None,
            statuses: StatusMap::default(),
            git: None,
            lines: Vec::new(),
            rows,
            focus: cx.focus_handle(),
            next_id: 0,
            _subscriptions: subscriptions,
            _poll: Some(super::watch::poll(window, cx, Self::resume)),
        }
    }

    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn op_error(&self) -> Option<&str> {
        self.op_error.as_deref()
    }

    pub fn set_show_excluded(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_excluded != show {
            self.show_excluded = show;
            self.rebuild(cx);
        }
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let was = self.enabled;
        self.enabled = enabled;
        if !enabled {
            self.git = None;
        }
        if let Some((search, _)) = &self.search {
            search.update(cx, |search, cx| search.set_active(enabled, cx));
        }
        if enabled && !was {
            self.read_git(cx);
            self.refresh_loaded(cx);
        }
    }

    pub fn set_root(&mut self, cwd: &str, label: Option<String>, cx: &mut Context<Self>) {
        self.label = label;
        if cwd == self.cwd {
            cx.notify();
            return;
        }
        if !self.cwd.is_empty() {
            self.saved.insert(
                self.cwd.clone(),
                Saved {
                    expanded: std::mem::take(&mut self.expanded),
                    selected: self.selected.take(),
                },
            );
        }
        self.cwd = cwd.to_owned();
        if let Some((search, _)) = &self.search {
            search.update(cx, |search, cx| search.set_root(cwd.to_owned(), cx));
        }
        let saved = self.saved.get(cwd).cloned().unwrap_or_else(|| Saved {
            expanded: HashSet::from([cwd.to_owned()]),
            selected: None,
        });
        self.expanded = saved.expanded;
        self.selected = saved.selected;
        self.naming = None;
        self.clip = None;
        self.menu = None;
        self.op_error = None;
        self.statuses = StatusMap::default();
        self.rows.state().scroll_to(gpui::ListOffset::default());
        self.read_dir(cwd.to_owned(), cx);
        self.read_git(cx);
        self.rebuild(cx);
    }

    pub fn resume(&mut self, cx: &mut Context<Self>) {
        if self.enabled {
            self.refresh_loaded(cx);
        }
    }

    pub fn start_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use super::project_search::{ProjectSearch, SearchEvent};
        if !self.available() {
            return;
        }
        if self.search.is_none() {
            let search =
                cx.new(|cx| ProjectSearch::new(self.machine.clone(), self.cwd.clone(), cx));
            let events =
                cx.subscribe_in(&search, window, |tree, _, event, window, cx| match event {
                    SearchEvent::Close => {
                        tree.search = None;
                        window.focus(&tree.focus, cx);
                        cx.notify();
                    }
                    SearchEvent::Open { matched, pin } => cx.emit(TreeEvent::OpenMatch {
                        path: matched.path.clone(),
                        line: matched.line,
                        column: matched.column,
                        pin: *pin,
                    }),
                });
            self.search = Some((search, events));
        }
        if let Some((search, _)) = &self.search {
            search.update(cx, |search, cx| search.focus(window, cx));
        }
        cx.notify();
    }

    fn available(&self) -> bool {
        !self.cwd.is_empty() && self.cwd != "~"
    }

    pub fn read_git(&mut self, cx: &mut Context<Self>) {
        if !self.available() {
            self.git = None;
            return;
        }
        let cwd = self.cwd.clone();
        let source = crate::source_control::resource::index(&self.machine, &cwd, cx);
        self.statuses = source
            .read(cx)
            .snapshot
            .data
            .as_ref()
            .map(|index| status_maps(index, &cwd))
            .unwrap_or_default();
        crate::source_control::resource::follow(
            &mut self.git,
            source,
            |tree, snapshot, cx| {
                let statuses = snapshot
                    .data
                    .as_ref()
                    .map(|index| status_maps(index, &tree.cwd))
                    .unwrap_or_default();
                if tree.statuses != statuses {
                    tree.statuses = statuses;
                    cx.notify();
                }
            },
            cx,
        );
    }

    fn read_dir(&mut self, path: String, cx: &mut Context<Self>) {
        if self.reading.contains_key(&path) {
            return;
        }
        self.next_id += 1;
        let id = self.next_id;
        self.reading.insert(path.clone(), id);
        let task = self
            .machine
            .request::<FilesListDir>(FileParams { path: path.clone() }, cx);
        cx.spawn(async move |tree, cx| {
            let result = task.await.map(|listing| listing.entries).map_err(problem);
            let _ = tree.update(cx, |tree, cx| {
                tree.finish_read(path, id, result, cx);
            });
        })
        .detach();
    }

    fn finish_read(
        &mut self,
        path: String,
        id: u64,
        result: Result<Vec<DirEntry>, String>,
        cx: &mut Context<Self>,
    ) {
        if self.reading.get(&path) != Some(&id) {
            return;
        }
        self.reading.remove(&path);
        if self.dirs.get(&path) != Some(&result) {
            self.dirs.insert(path, result);
            self.rebuild(cx);
        }
    }

    fn refresh_loaded(&mut self, cx: &mut Context<Self>) {
        let mut shown = self
            .expanded
            .iter()
            .filter(|path| **path == self.cwd || self.dirs.contains_key(parent_path(path)))
            .cloned()
            .collect::<Vec<_>>();
        if !shown.contains(&self.cwd) {
            shown.push(self.cwd.clone());
        }
        for path in shown {
            self.read_dir(path, cx);
        }
        self.read_git(cx);
    }

    fn forget(&mut self, path: &str) {
        self.dirs.retain(|key, _| !is_equal_or_inside(key, path));
    }

    fn is_dir_at(&self, path: &str) -> bool {
        if path == self.cwd {
            return true;
        }
        match self.dirs.get(parent_path(path)) {
            Some(Ok(entries)) => entries
                .iter()
                .find(|entry| entry.path == path)
                .map_or_else(|| self.dirs.contains_key(path), |entry| entry.is_dir),
            _ => self.dirs.contains_key(path),
        }
    }

    fn create_parent(&self, at: Option<&str>) -> String {
        match at {
            None => self.cwd.clone(),
            Some(path) if path == self.cwd => self.cwd.clone(),
            Some(path) if self.is_dir_at(path) => path.to_owned(),
            Some(path) => parent_path(path).to_owned(),
        }
    }

    fn siblings(&self, parent: &str, except: Option<&str>) -> Vec<String> {
        match self.dirs.get(parent) {
            Some(Ok(entries)) => entries
                .iter()
                .map(|entry| entry.name.clone())
                .filter(|name| Some(name.as_str()) != except)
                .collect(),
            _ => Vec::new(),
        }
    }

    fn issue(&self, cx: &App) -> Option<NameIssue> {
        let value = self.name.read(cx).text().to_owned();
        let siblings = match self.naming.as_ref()? {
            Naming::Create { parent, .. } => self.siblings(parent, None),
            Naming::Rename { path, .. } => self.siblings(parent_path(path), Some(basename(path))),
        };
        validate_file_name(&value, &siblings)
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let mut lines = Vec::new();
        if self.available() && self.expanded.contains(&self.cwd) {
            self.push_children(&self.cwd, 0, &mut lines, cx);
        }
        self.lines = lines;
        self.rows.sync(self.lines.iter().map(line_row).collect());
        cx.notify();
    }

    fn push_children(&self, parent: &str, depth: usize, lines: &mut Vec<Line>, cx: &App) {
        let listing = self.dirs.get(parent);
        let creating = match &self.naming {
            Some(Naming::Create {
                parent: at, is_dir, ..
            }) if at == parent => Some(*is_dir),
            _ => None,
        };
        if let Some(Err(error)) = listing {
            lines.push(Line::Note {
                depth,
                text: error.clone(),
            });
        }
        if creating == Some(true) {
            self.push_name(depth, true, lines, cx);
        }
        if listing.is_none() {
            lines.push(Line::Note {
                depth,
                text: LOADING.into(),
            });
        }
        let entries = match listing {
            Some(Ok(entries)) => entries
                .iter()
                .filter(|entry| self.show_excluded || !entry.ignored)
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        for entry in entries.iter().filter(|entry| entry.is_dir) {
            self.push_entry(entry, depth, lines, cx);
        }
        if creating == Some(false) {
            self.push_name(depth, false, lines, cx);
        }
        for entry in entries.iter().filter(|entry| !entry.is_dir) {
            self.push_entry(entry, depth, lines, cx);
        }
    }

    fn push_entry(&self, entry: &DirEntry, depth: usize, lines: &mut Vec<Line>, cx: &App) {
        let open = entry.is_dir && self.expanded.contains(&entry.path);
        if matches!(&self.naming, Some(Naming::Rename { path, .. }) if path == &entry.path) {
            self.push_name(depth, entry.is_dir, lines, cx);
        } else {
            lines.push(Line::Entry {
                entry: entry.clone(),
                depth,
                open,
            });
        }
        if open {
            self.push_children(&entry.path, depth + 1, lines, cx);
        }
    }

    fn push_name(&self, depth: usize, is_dir: bool, lines: &mut Vec<Line>, cx: &App) {
        lines.push(Line::Name { depth, is_dir });
        let value = self.name.read(cx).text().to_owned();
        let issue = self.issue(cx);
        let show = self.name_error.is_some()
            || issue.as_ref().is_some_and(|issue| {
                issue.severity == Severity::Warning
                    || (issue.kind != NameIssueKind::Empty && !value.is_empty())
                    || (issue.kind == NameIssueKind::Empty && self.name_attempted)
            });
        if !show {
            return;
        }
        let text = match (&self.name_error, &issue) {
            (Some(error), _) => vec![(error.clone(), false)],
            (None, Some(issue)) => issue_text(issue),
            (None, None) => return,
        };
        let error = self.name_error.is_some()
            || issue
                .as_ref()
                .is_none_or(|issue| issue.severity == Severity::Error);
        lines.push(Line::Issue { depth, text, error });
    }

    fn select(&mut self, path: String, cx: &mut Context<Self>) {
        self.selected = Some(path);
        cx.notify();
    }

    pub fn toggle(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.expanded.remove(path) {
            self.forget(path);
        } else {
            self.expanded.insert(path.to_owned());
            if !self.dirs.contains_key(path) {
                self.read_dir(path.to_owned(), cx);
            }
        }
        self.rebuild(cx);
    }

    fn expand(&mut self, dirs: &[String], cx: &mut Context<Self>) {
        for dir in dirs {
            if self.expanded.insert(dir.clone()) && !self.dirs.contains_key(dir) {
                self.read_dir(dir.clone(), cx);
            }
        }
    }

    fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.naming = None;
        for path in std::mem::take(&mut self.expanded) {
            if path != self.cwd {
                self.forget(&path);
            }
        }
        self.expanded = HashSet::from([self.cwd.clone()]);
        self.rebuild(cx);
    }

    pub fn start_create(
        &mut self,
        is_dir: bool,
        at: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let parent = self.create_parent(at.as_deref().or(self.selected.as_deref()));
        self.next_id += 1;
        self.expand(&[self.cwd.clone(), parent.clone()], cx);
        self.begin_name(
            Naming::Create {
                id: self.next_id,
                parent,
                is_dir,
            },
            String::new(),
            window,
            cx,
        );
    }

    pub fn start_rename(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if path == self.cwd {
            return;
        }
        self.menu = None;
        let is_dir = self.is_dir_at(&path);
        let name = basename(&path).to_owned();
        self.selected = Some(path.clone());
        self.begin_name(Naming::Rename { path, is_dir }, name.clone(), window, cx);
        let end = if is_dir {
            name.len()
        } else {
            name.rfind('.').filter(|dot| *dot > 0).unwrap_or(name.len())
        };
        let end = name[..end].encode_utf16().count();
        self.name
            .update(cx, |field, cx| field.select_range(0..end, cx));
    }

    fn begin_name(
        &mut self,
        naming: Naming,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.naming = Some(naming);
        self.name_attempted = false;
        self.set_name_busy(false, cx);
        self.name_error = None;
        self.name
            .update(cx, |field, cx| field.set_text(initial, cx));
        let focus = self.name.focus_handle(cx);
        window.focus(&focus, cx);
        self.rebuild(cx);
        if let Some(index) = self
            .lines
            .iter()
            .position(|line| matches!(line, Line::Name { .. }))
        {
            self.rows.state().scroll_to_reveal_item(index);
        }
    }

    pub fn set_name(&mut self, text: &str, cx: &mut Context<Self>) {
        self.name.update(cx, |field, cx| field.set_text(text, cx));
        self.name_error = None;
        self.rebuild(cx);
    }

    fn cancel_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.naming = None;
        window.focus(&self.focus, cx);
        self.rebuild(cx);
    }

    pub fn finish_name(&mut self, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(naming) = self.naming.clone() else {
            return;
        };
        if self.name_busy {
            return;
        }
        if !commit {
            self.cancel_name(window, cx);
            return;
        }
        if self
            .issue(cx)
            .is_some_and(|issue| issue.severity == Severity::Error)
        {
            self.name_attempted = true;
            self.rebuild(cx);
            return;
        }
        let raw = self.name.read(cx).text().to_owned();
        let name = well_formed_file_name(&raw);
        match naming {
            Naming::Rename { path, is_dir } => {
                if name.is_empty() || (name == basename(&path) && !raw.contains(['/', '\\'])) {
                    self.cancel_name(window, cx);
                    return;
                }
                self.set_name_busy(true, cx);
                let task = self.machine.request::<FilesRename>(
                    RenameParams {
                        path: path.clone(),
                        name: name.clone(),
                    },
                    cx,
                );
                cx.spawn_in(window, async move |tree, cx| {
                    let result = task.await;
                    let _ = tree.update_in(cx, |tree, window, cx| match result {
                        Ok(next) => {
                            let parent = parent_path(&path).to_owned();
                            if is_dir {
                                tree.forget(&path);
                            }
                            let touched = dirs_touched_by_create(&parent, &name);
                            for dir in touched.iter().chain([&parent]) {
                                tree.reread(dir.clone(), cx);
                            }
                            tree.naming = None;
                            tree.expand(&touched, cx);
                            tree.remap(&path, &next.path);
                            cx.emit(TreeEvent::Moved {
                                from: path.clone(),
                                to: next.path,
                            });
                            tree.after_op(window, cx);
                        }
                        Err(error) => tree.name_failed(problem(error), cx),
                    });
                })
                .detach();
            }
            Naming::Create { id, parent, is_dir } => {
                let as_folder = is_dir || raw.ends_with(['/', '\\']);
                self.set_name_busy(true, cx);
                let task = self.machine.request::<FilesCreate>(
                    CreateParams {
                        parent: parent.clone(),
                        name: name.clone(),
                        is_dir: as_folder,
                    },
                    cx,
                );
                cx.spawn_in(window, async move |tree, cx| {
                    let result = task.await;
                    let _ = tree.update_in(cx, |tree, window, cx| match result {
                        Ok(created) => {
                            let touched = dirs_touched_by_create(&parent, &name);
                            for dir in &touched {
                                tree.reread(dir.clone(), cx);
                            }
                            if matches!(&tree.naming, Some(Naming::Create { id: open, .. }) if *open == id)
                            {
                                tree.naming = None;
                            }
                            tree.expand(&touched, cx);
                            tree.selected = Some(created.path.clone());
                            if !as_folder {
                                cx.emit(TreeEvent::Open {
                                    path: created.path,
                                    pin: false,
                                });
                            }
                            tree.after_op(window, cx);
                        }
                        Err(error) => tree.name_failed(problem(error), cx),
                    });
                })
                .detach();
            }
        }
    }
}

#[cfg(test)]
mod tests;

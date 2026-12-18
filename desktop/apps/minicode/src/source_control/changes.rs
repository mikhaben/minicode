use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, AnyWindowHandle, App, AsyncWindowContext, ClickEvent, Context, Entity,
    EventEmitter, FontWeight, Hsla, PromptLevel, SharedString, Subscription, Task, Transformation,
    WeakEntity, Window, div, list, percentage, prelude::*, px, relative, svg,
};
use minicode_app_client::rules::change_tree::{ChangeDir, build_change_tree};
use minicode_app_client::rules::git_rules::working_tree::DiffSide;
use minicode_app_client::rules::linked_activity::created_pr_number;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::git::{
    GitChangedFile, GitCommitMessageParams, GitCommitMethod, GitCwdParams, GitDiffIndex,
    GitFileStatus, GitHeadMessageMethod, GitPr, GitPrCreateMethod, GitPrCreateParams, GitPrStatus,
    GitPrStatusMethod, GitPullMethod, GitPushMethod, GitRangeContextMethod, GitSyncMethod,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::file_icon::{file_type_icon, folder_type_icon, open_folder_type_icon};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{Glyph, HugeIcon, Icon};
use minicode_ui::list::{Row, RowList};
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::motion::{Pose, Rate, looping};
use minicode_ui::popover::{Anchor, AnchorSlot, Dismiss};
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;

use crate::machine::Machine;
use crate::source_control::actions::{
    ChangesView, FileAction, Gate, NO_PR_CONTENT, NO_PROJECT, PULL_DONE, Planned, PrDraft,
    Question, Rewritten, TextRunTicket, basename, create_pr_title, dirname, empty_label,
    generated_pr_draft, is_active, plan_all, plan_file, pr_prompt, remote_pr_draft, run_call,
    run_text, side_title, status_letter, sync_title, truncation_label, view_pr_label,
    view_pr_title,
};
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_8, PX_10, PX_11, PX_12, PX_13, TextStep, TypeScaled};

#[cfg(test)]
mod control_tests;
#[cfg(test)]
mod layout_tests;
mod operations;
mod render;

const MOD: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl+"
};
const ROW: f32 = 28.;
const OVERDRAW: f32 = 300.;
const HEADER_HEIGHT: f32 = 36.;
const PAD_X: f32 = 12.;
const HEADER_TEXT: TextStep = PX_12;
const SMALL_TEXT: TextStep = PX_11;
const NAME_TEXT: TextStep = PX_13;
const SECTION_TEXT: TextStep = PX_10;
const SECTION_TRACKING: f32 = 0.04;
const BADGE_TEXT: TextStep = PX_8;
const BADGE: f32 = 16.;
const ICON_BUTTON: f32 = 20.;
const ICON: f32 = 14.;
const SMALL_ICON: f32 = 12.;
const TYPE_ICON: f32 = 16.;
const STROKE: f32 = 1.75;
const BOLD_STROKE: f32 = 2.;
const BOX_PAD: f32 = 8.;
const FIELD_LINE: f32 = 20.;
const FIELD_MAX: f32 = 160.;
const FIELD_PAD_Y: f32 = 4.;
const FIELD_PAD_RIGHT: f32 = 32.;
const STACK_GAP: f32 = 6.;
const DEPTH_STEP: f32 = 12.;
const DOT: f32 = 6.;
const STATUS_WIDTH: f32 = 14.;
const DISABLED: f32 = 0.4;
const SPLIT_LINE: f32 = 0.1;
const BRANCH_MENU_WIDTH: f32 = 144.;
const COMMIT_MENU_WIDTH: f32 = 192.;
const STATUS_CLEAR: Duration = Duration::from_secs(4);
const SPIN_PERIOD: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangesEvent {
    OpenFile {
        path: String,
        side: DiffSide,
        pin: bool,
    },
    OpenAllChanges(DiffSide),
    Mutated(Rewritten),
    PrActivity {
        number: u64,
        cwd: String,
    },
    ViewChanged(ChangesView),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangesMemory {
    view: ChangesView,
    staged_open: bool,
    changes_open: bool,
    collapsed: HashSet<String>,
}

impl gpui::Global for ChangesMemory {}

impl ChangesMemory {
    pub fn new(view: ChangesView) -> Self {
        Self {
            view,
            staged_open: true,
            changes_open: true,
            collapsed: HashSet::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Empty(String),
    Section(DiffSide),
    Notice(String),
    File {
        side: DiffSide,
        file: usize,
        depth: Option<usize>,
    },
    Dir {
        side: DiffSide,
        path: String,
        name: String,
        depth: usize,
        status: Option<GitFileStatus>,
        open: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LineKey {
    Empty,
    Section(DiffSide),
    Notice(String),
    File(DiffSide, String),
    Dir(DiffSide, String),
}

fn line_row(line: &Line, index: Option<&GitDiffIndex>) -> Row<LineKey> {
    let mut hasher = DefaultHasher::new();
    let key = match line {
        Line::Empty(text) => {
            text.hash(&mut hasher);
            LineKey::Empty
        }
        Line::Section(side) => LineKey::Section(*side),
        Line::Notice(text) => LineKey::Notice(text.clone()),
        Line::File { side, file, depth } => {
            depth.hash(&mut hasher);
            let path = index
                .and_then(|index| index.files.get(*file))
                .map(|file| file.path.clone())
                .unwrap_or_default();
            LineKey::File(*side, path)
        }
        Line::Dir {
            side,
            path,
            name,
            depth,
            open,
            ..
        } => {
            (name, depth, open).hash(&mut hasher);
            LineKey::Dir(*side, path.clone())
        }
    };
    Row {
        key,
        signature: hasher.finish(),
    }
}

pub struct Layout<'a> {
    pub view: ChangesView,
    pub staged_open: bool,
    pub changes_open: bool,
    pub collapsed: &'a HashSet<String>,
}

pub fn collapse_key(side: DiffSide, path: &str) -> String {
    format!("{}:{path}", side.as_str())
}

pub fn change_lines(index: Option<&GitDiffIndex>, layout: &Layout) -> Vec<Line> {
    let files = index.map_or(&[][..], |index| &index.files[..]);
    if files.is_empty() {
        return vec![Line::Empty(empty_label(index))];
    }
    let mut lines = Vec::new();
    for (side, open, total) in [
        (
            DiffSide::Staged,
            layout.staged_open,
            index.map_or(0, |index| index.staged_total),
        ),
        (
            DiffSide::Unstaged,
            layout.changes_open,
            index.map_or(0, |index| index.unstaged_total),
        ),
    ] {
        let members: Vec<usize> = (0..files.len())
            .filter(|&at| match side {
                DiffSide::Staged => files[at].staged,
                DiffSide::Unstaged => files[at].unstaged,
            })
            .collect();
        if members.is_empty() {
            continue;
        }
        lines.push(Line::Section(side));
        if !open {
            continue;
        }
        if let Some(label) = truncation_label(members.len() as u64, total) {
            lines.push(Line::Notice(label));
        }
        match layout.view {
            ChangesView::List => lines.extend(members.iter().map(|&file| Line::File {
                side,
                file,
                depth: None,
            })),
            ChangesView::Tree => {
                let tree = build_change_tree(members.iter().map(|&at| files[at].clone()));
                push_dir(&tree, files, side, 0, layout.collapsed, &mut lines);
            }
        }
    }
    lines
}

fn push_dir(
    dir: &ChangeDir,
    files: &[GitChangedFile],
    side: DiffSide,
    depth: usize,
    collapsed: &HashSet<String>,
    lines: &mut Vec<Line>,
) {
    for child in &dir.dirs {
        let open = !collapsed.contains(&collapse_key(side, &child.path));
        lines.push(Line::Dir {
            side,
            path: child.path.clone(),
            name: child.name.clone(),
            depth,
            status: child.status,
            open,
        });
        if open {
            push_dir(child, files, side, depth + 1, collapsed, lines);
        }
    }
    lines.extend(dir.files.iter().filter_map(|file| {
        files
            .iter()
            .position(|known| known.relative == file.relative)
            .map(|at| Line::File {
                side,
                file: at,
                depth: Some(depth),
            })
    }));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuKind {
    Branch,
    Commit,
}

type AmendTarget = (Option<String>, Option<String>);

pub struct ChangesPanel {
    machine: Machine,
    cwd: String,
    remote: bool,
    harness: HarnessId,
    index: Option<GitDiffIndex>,
    loading: Option<super::resource::Binding<GitDiffIndex>>,
    window: AnyWindowHandle,
    pr: Option<GitPr>,
    pr_branch: Option<String>,
    pr_loading: Option<super::resource::Binding<GitPrStatus>>,
    message: Entity<Field>,
    amend: Option<AmendTarget>,
    busy: Option<String>,
    status: Option<String>,
    status_clear: Option<Task<()>>,
    generating: Option<(Task<()>, Rc<TextRunTicket>)>,
    staged_open: bool,
    changes_open: bool,
    view: ChangesView,
    collapsed: HashSet<String>,
    selected: Option<(String, Option<DiffSide>)>,
    hovered: Option<usize>,
    lines: Vec<Line>,
    list: RowList<LineKey>,
    menu: Option<MenuKind>,
    branch_anchor: AnchorSlot,
    commit_anchor: AnchorSlot,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ChangesEvent> for ChangesPanel {}

impl ChangesPanel {
    pub fn new(
        machine: Machine,
        cwd: String,
        remote: bool,
        harness: HarnessId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let message = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_label("Commit message");
            field.set_height_range(px(FIELD_LINE), px(FIELD_MAX - 2. * FIELD_PAD_Y), cx);
            field
        });
        let memory = cx
            .try_global::<ChangesMemory>()
            .cloned()
            .unwrap_or_else(|| ChangesMemory::new(ChangesView::default()));
        let subscriptions = vec![
            cx.subscribe_in(&message, window, Self::message_event),
            cx.on_release(|panel: &mut Self, cx| panel.cancel_generation(cx)),
        ];
        let mut panel = Self {
            machine,
            cwd,
            remote,
            harness,
            index: None,
            loading: None,
            window: window.window_handle(),
            pr: None,
            pr_branch: None,
            pr_loading: None,
            message,
            amend: None,
            busy: None,
            status: None,
            status_clear: None,
            generating: None,
            staged_open: memory.staged_open,
            changes_open: memory.changes_open,
            view: memory.view,
            collapsed: memory.collapsed,
            selected: None,
            hovered: None,
            lines: Vec::new(),
            list: RowList::with_uniform_item_height(px(OVERDRAW), px(ROW)),
            menu: None,
            branch_anchor: AnchorSlot::default(),
            commit_anchor: AnchorSlot::default(),
            _subscriptions: subscriptions,
        };
        panel.update_placeholder(cx);
        panel.rebuild(cx);
        panel.reload(cx);
        panel
    }

    pub fn index(&self) -> Option<&GitDiffIndex> {
        self.index.as_ref()
    }

    pub fn view(&self) -> ChangesView {
        self.view
    }

    pub fn selected(&self) -> Option<&(String, Option<DiffSide>)> {
        self.selected.as_ref()
    }

    pub fn set_selected(
        &mut self,
        selected: Option<(String, Option<DiffSide>)>,
        cx: &mut Context<Self>,
    ) {
        if self.selected != selected {
            self.selected = selected;
            cx.notify();
        }
    }

    fn has_project(&self) -> bool {
        !self.cwd.is_empty() && self.cwd != "~"
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.has_project() {
            return;
        }
        let source = super::resource::index(&self.machine, &self.cwd, cx);
        if let Some(index) = source.read(cx).snapshot.data.clone() {
            self.index_changed(index, cx);
        }
        super::resource::follow(
            &mut self.loading,
            source,
            |panel, snapshot, cx| {
                if let Some(index) = &snapshot.data {
                    panel.index_changed(index.clone(), cx);
                }
            },
            cx,
        );
        if let Some(binding) = &mut self.loading {
            super::resource::poll_index(binding, self.window, cx);
        }
    }

    fn index_changed(&mut self, index: GitDiffIndex, cx: &mut Context<Self>) {
        if self.index.as_ref() == Some(&index) {
            return;
        }
        if let Some((branch, head)) = &self.amend
            && (index.branch != *branch || index.head != *head)
        {
            self.amend = None;
            self.message.update(cx, |field, cx| field.set_text("", cx));
            self.update_placeholder(cx);
        }
        let branch = index.branch.clone();
        self.index = Some(index);
        if branch != self.pr_branch {
            self.pr_branch = branch;
            self.load_pr(cx);
        }
        self.rebuild(cx);
    }

    fn load_pr(&mut self, cx: &mut Context<Self>) {
        if self.pr_branch.is_none() || !self.has_project() {
            self.pr = None;
            self.pr_loading = None;
            return;
        }
        let source = super::resource::method::<GitPrStatusMethod>(
            &self.machine,
            &self.cwd,
            GitCwdParams {
                cwd: self.cwd.clone(),
            },
            cx,
        );
        self.pr = source
            .read(cx)
            .snapshot
            .data
            .as_ref()
            .and_then(|status| status.pr.clone());
        if self.pr_loading.is_some() {
            source.update(cx, |source, cx| source.read(true, cx));
        }
        super::resource::follow(
            &mut self.pr_loading,
            source,
            |panel, snapshot, cx| {
                panel.pr = snapshot.data.as_ref().and_then(|status| status.pr.clone());
                cx.notify();
            },
            cx,
        );
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.lines = change_lines(
            self.index.as_ref(),
            &Layout {
                view: self.view,
                staged_open: self.staged_open,
                changes_open: self.changes_open,
                collapsed: &self.collapsed,
            },
        );
        let keyed = self
            .lines
            .iter()
            .map(|line| line_row(line, self.index.as_ref()))
            .collect();
        self.list.sync(keyed);
        self.hovered = None;
        cx.notify();
    }

    fn update_placeholder(&mut self, cx: &mut Context<Self>) {
        let placeholder = if self.amend.is_some() {
            format!("Amend message ({MOD}↩ to amend)")
        } else {
            format!("Message ({MOD}↩ to commit)")
        };
        self.message
            .update(cx, |field, cx| field.set_placeholder(placeholder, cx));
    }

    fn message_event(
        &mut self,
        field: &Entity<Field>,
        event: &FieldEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FieldEvent::Changed => cx.notify(),
            FieldEvent::Submit => field.update(cx, |field, cx| {
                let range = field.selection().range.clone();
                let mut text = field.text().to_owned();
                text.replace_range(range.clone(), "\n");
                field.set_text(text, cx);
                field.select_range(range.start + 1..range.start + 1, cx);
            }),
            FieldEvent::SubmitSecondary => {
                if self.gate(cx).can_commit() {
                    self.commit(false, false, window, cx);
                }
            }
        }
    }

    fn gate<'a>(&'a self, cx: &'a App) -> Gate<'a> {
        Gate {
            index: self.index.as_ref(),
            pr: self.pr.as_ref(),
            busy: self.busy.is_some(),
            amend: self.amend.is_some(),
            message: self.message.read(cx).text(),
            remote: self.remote,
        }
    }
}

pub(crate) fn spinner(id: impl Into<SharedString>, size: f32, ink: Hsla) -> AnyElement {
    let path = Glyph::from(HugeIcon::Loader).asset_path(STROKE);
    looping(
        gpui::ElementId::Name(id.into()),
        SPIN_PERIOD,
        Rate::Smooth,
        move |pose| {
            let icon = svg().path(path).size(px(size)).flex_none().text_color(ink);
            match pose {
                Pose::Moving(phase) => {
                    icon.with_transformation(Transformation::rotate(percentage(phase)))
                }
                Pose::Still(_) => icon,
            }
        },
    )
    .busy()
    .into_any_element()
}

fn status_color(status: GitFileStatus, theme: &Theme) -> Hsla {
    match status {
        GitFileStatus::Untracked | GitFileStatus::Added => theme.done,
        GitFileStatus::Deleted => theme.failed,
        _ => theme.needs,
    }
}

fn icon_action(
    id: impl Into<SharedString>,
    title: &'static str,
    glyph: HugeIcon,
    disabled: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let hover_fill = theme.fill_control;
    let hover_ink = theme.text;
    div()
        .id(gpui::ElementId::Name(id.clone()))
        .group(id.clone())
        .relative()
        .child(minicode_ui::locator::probe(
            if disabled {
                minicode_ui::locator::Target::Surface
            } else {
                minicode_ui::locator::Target::Press
            },
            Some(id.clone()),
            title.into(),
        ))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(ICON_BUTTON))
        .rounded(RADIUS_DESKTOP.xs)
        .tooltip(tooltip(title))
        .named(gpui::Role::Button, title)
        .when(!disabled, |button| {
            button.reachable(minicode_outline(theme))
        })
        .when(disabled, |button| button.opacity(DISABLED))
        .when(!disabled, |button| {
            button.hover(move |style| style.bg(hover_fill))
        })
        .child(
            Icon::new(glyph, px(ICON), theme.text_tertiary)
                .stroke(STROKE)
                .when(!disabled, |icon| icon.group_hover_color(id, hover_ink)),
        )
}

fn secondary_button(
    id: &'static str,
    name: impl Into<SharedString>,
    title: String,
    disabled: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let hover = theme.fill_strong;
    div()
        .id(id)
        .named(gpui::Role::Button, name)
        .when(!disabled, |button| {
            button.reachable(minicode_outline(theme))
        })
        .flex()
        .w_full()
        .min_w_0()
        .h(px(ROW))
        .items_center()
        .justify_center()
        .gap(px(STACK_GAP))
        .px(px(BOX_PAD))
        .rounded(RADIUS_DESKTOP.sm)
        .bg(theme.fill_control)
        .text_color(theme.text)
        .text_step(HEADER_TEXT)
        .font_weight(FontWeight::MEDIUM)
        .tooltip(tooltip(title))
        .when(disabled, |button| button.opacity(DISABLED))
        .when(!disabled, |button| {
            button.hover(move |style| style.bg(hover))
        })
}

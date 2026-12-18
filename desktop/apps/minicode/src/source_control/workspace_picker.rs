use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, KeyDownEvent, ParentElement, Pixels, Render, SharedString, Styled, Subscription,
    Task, Window, div, prelude::*, px,
};
use minicode_connection::minicode_protocol::git::{
    GitBranch, GitBranches, GitBranchesMethod, GitCwdParams,
};
use minicode_connection::minicode_protocol::sessions::WorkspaceMode;
use minicode_connection::minicode_protocol::worktrees::{Worktree, WorktreeList};
use minicode_display::paths::pretty_cwd;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::{Align, Anchor, AnchorSlot, Popover, PopoverOptions, Side};
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;

use crate::machine::Machine;
use crate::settings::runtime::SettingsRuntime;
use crate::shortcuts::shortcut_label;
use crate::source_control::branch_picker::{GitTrigger, git_trigger};
use crate::source_control::changes::spinner;
use crate::source_control::worktrees::list;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_10, PX_12, TextStep, TypeScaled};

#[cfg(test)]
mod control_tests;
mod menus;

pub const TOGGLE_WORKSPACE_COMMAND: &str = "Composer: Toggle Workspace";
const HEAD: &str = "HEAD";
const MODE_WIDTH: f32 = 240.;
const SUBMENU_WIDTH: f32 = 300.;
const SUBMENU_MAX: f32 = 320.;
const SUBMENU_GAP: f32 = 4.;
const BASE_WIDTH: f32 = 280.;
const BASE_MIN: f32 = 160.;
const BASE_MAX: f32 = 280.;
const TRIGGER_HEIGHT: f32 = 24.;
const TRIGGER_MAX: f32 = 192.;
const TRIGGER_PULL: f32 = 6.;
const TRIGGER_X: f32 = 6.;
const TRIGGER_GAP: f32 = 6.;
const SMALL: TextStep = PX_12;
const TINY: TextStep = PX_10;
const ICON: f32 = 14.;
const DISABLED: f32 = 0.4;
const DETACHED_HEAD: usize = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Mode,
    Base,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WorkspacePickerEvent {
    ModeChanged {
        mode: WorkspaceMode,
        base: Option<String>,
    },
    BaseChanged(String),
    OpenSettings,
    Closed,
    OpenChanged(bool),
}

pub fn workspace_label(mode: WorkspaceMode) -> &'static str {
    match mode {
        WorkspaceMode::Worktree => "New worktree",
        WorkspaceMode::Current | WorkspaceMode::Unknown => "Current checkout",
    }
}

pub fn workspace_icon(mode: WorkspaceMode) -> HugeIcon {
    match mode {
        WorkspaceMode::Worktree => HugeIcon::FolderTree,
        WorkspaceMode::Current | WorkspaceMode::Unknown => HugeIcon::Folder,
    }
}

pub fn branch_ref(branch: &GitBranch) -> String {
    match &branch.remote {
        Some(remote) => format!("{remote}/{}", branch.name),
        None => branch.name.clone(),
    }
}

pub fn base_rows(branches: &[GitBranch], query: &str) -> Vec<String> {
    let needle = query.trim().to_lowercase();
    let mut refs: Vec<String> = Vec::new();
    for branch in branches {
        let name = branch_ref(branch);
        if let Some(index) = refs.iter().position(|known| *known == name) {
            refs.remove(index);
        }
        refs.push(name);
    }
    refs.retain(|name| name.to_lowercase().contains(&needle));
    refs
}

pub fn existing_worktrees(list: &WorktreeList) -> Vec<Worktree> {
    list.worktrees
        .iter()
        .filter(|tree| !tree.is_main && !tree.missing)
        .cloned()
        .collect()
}

pub fn worktree_name(tree: &Worktree) -> String {
    tree.branch.clone().unwrap_or_else(|| {
        format!(
            "Detached {}",
            tree.head.chars().take(DETACHED_HEAD).collect::<String>()
        )
    })
}

pub fn effective_base(base: Option<&str>, branches: Option<&GitBranches>) -> String {
    base.filter(|base| !base.is_empty())
        .map(str::to_owned)
        .or_else(|| branches.and_then(|branches| branches.current.clone()))
        .unwrap_or_else(|| HEAD.to_owned())
}

pub type SelectWorktree = Rc<dyn Fn(Worktree, &mut App) -> Task<Result<(), String>>>;

pub struct WorkspacePicker {
    trigger_radius: Pixels,
    bubble_segment: bool,
    machine: Machine,
    cwd: String,
    mode: WorkspaceMode,
    base: Option<String>,
    enabled: bool,
    inline: bool,
    side: Side,
    select: Option<SelectWorktree>,
    busy_path: Option<String>,
    pick_error: Option<String>,
    offers_settings: bool,
    branches: Option<GitBranches>,
    settled: bool,
    open: Option<Surface>,
    worktree_menu: bool,
    worktrees: Option<Result<WorktreeList, String>>,
    active: usize,
    active_existing: usize,
    activity: minicode_ui::menu::picker::PickerActivity,
    query: Entity<Field>,
    mode_anchor: AnchorSlot,
    existing_anchor: AnchorSlot,
    existing_surface: AnchorSlot,
    base_anchor: AnchorSlot,
    focus: FocusHandle,
    _branches: Option<Task<()>>,
    _worktrees: Option<Task<()>>,
    _pick: Option<Task<()>>,
    _query: Subscription,
}

impl EventEmitter<WorkspacePickerEvent> for WorkspacePicker {}

impl Focusable for WorkspacePicker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl WorkspacePicker {
    pub fn new(
        machine: Machine,
        cwd: String,
        mode: WorkspaceMode,
        base: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder("Search base branches…", cx);
            field.set_label("Search base branches");
            field
        });
        let typed = cx.subscribe(&query, |picker, _, event: &FieldEvent, cx| match event {
            FieldEvent::Changed => {
                picker.active = 0;
                cx.notify();
            }
            FieldEvent::Submit => picker.pick_base(picker.active, cx),
            FieldEvent::SubmitSecondary => {}
        });
        let mut picker = Self {
            machine,
            cwd,
            mode,
            base,
            enabled: true,
            inline: false,
            trigger_radius: RADIUS_DESKTOP.sm,
            bubble_segment: false,
            side: Side::Top,
            select: None,
            busy_path: None,
            pick_error: None,
            offers_settings: false,
            branches: None,
            settled: false,
            open: None,
            worktree_menu: false,
            worktrees: None,
            active: 0,
            active_existing: 0,
            activity: Default::default(),
            query,
            mode_anchor: AnchorSlot::default(),
            existing_anchor: AnchorSlot::default(),
            existing_surface: AnchorSlot::default(),
            base_anchor: AnchorSlot::default(),
            focus: cx.focus_handle(),
            _branches: None,
            _worktrees: None,
            _pick: None,
            _query: typed,
        };
        picker.load_branches(cx);
        picker
    }

    pub fn mode(&self) -> WorkspaceMode {
        self.mode
    }

    pub fn base(&self) -> String {
        effective_base(self.base.as_deref(), self.branches.as_ref())
    }

    pub fn branches(&self) -> Option<&GitBranches> {
        self.branches.as_ref()
    }

    pub fn is_settled(&self) -> bool {
        self.settled
    }

    pub fn surface(&self) -> Option<Surface> {
        self.open
    }

    pub fn set_side(&mut self, side: Side) {
        self.side = side;
    }

    pub fn select_worktrees_with(&mut self, select: SelectWorktree) {
        self.select = Some(select);
    }

    pub fn offer_settings(&mut self) {
        self.offers_settings = true;
    }

    pub fn use_bubble_segment(&mut self) {
        self.trigger_radius = RADIUS_DESKTOP.pill;
        self.bubble_segment = true;
    }

    pub fn set_choice(
        &mut self,
        mode: WorkspaceMode,
        base: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.mode = mode;
        self.base = base;
        cx.notify();
    }

    pub fn set_cwd(&mut self, cwd: String, cx: &mut Context<Self>) {
        if cwd != self.cwd {
            self.cwd = cwd;
            self.worktrees = None;
            self.load_branches(cx);
        }
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        if !enabled && self.open.is_some() && self.busy_path.is_none() {
            self.close(false, cx);
        }
        cx.notify();
    }

    fn in_project(&self) -> bool {
        !self.cwd.is_empty() && self.cwd != "~"
    }

    fn load_branches(&mut self, cx: &mut Context<Self>) {
        self.settled = false;
        self.branches = None;
        if !self.in_project() {
            self.settled = true;
            cx.notify();
            return;
        }
        let request = self.machine.request::<GitBranchesMethod>(
            GitCwdParams {
                cwd: self.cwd.clone(),
            },
            cx,
        );
        self._branches = Some(cx.spawn(async move |picker, cx| {
            let result = request.await;
            let _gone = picker.update(cx, |picker, cx| {
                picker.branches = result.ok();
                picker.settled = true;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn resolved_base(&self) -> Option<String> {
        self.base
            .clone()
            .filter(|base| !base.is_empty())
            .or_else(|| {
                self.branches
                    .as_ref()
                    .and_then(|branches| branches.current.clone())
            })
    }

    fn mode_enabled(&self) -> bool {
        self.enabled && self.resolved_base().is_some()
    }

    fn base_enabled(&self) -> bool {
        self.enabled && self.branches.is_some()
    }

    pub fn open_inline(&mut self, surface: Surface, window: &mut Window, cx: &mut Context<Self>) {
        self.inline = true;
        self.show(surface, window, cx);
    }

    pub fn toggle(&mut self, surface: Surface, window: &mut Window, cx: &mut Context<Self>) {
        if self.open == Some(surface) {
            self.close(true, cx);
        } else {
            self.show(surface, window, cx);
        }
    }

    fn show(&mut self, surface: Surface, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.open.is_some();
        self.open = Some(surface);
        self.worktree_menu = false;
        if surface == Surface::Base {
            self.query.update(cx, |field, cx| field.set_text("", cx));
            let base = self.base();
            self.active = base_rows(self.base_branches(), "")
                .iter()
                .position(|name| *name == base)
                .unwrap_or(0);
            window.focus(&self.query.focus_handle(cx), cx);
        } else {
            window.focus(&self.focus, cx);
        }
        if !was {
            cx.emit(WorkspacePickerEvent::OpenChanged(true));
        }
        cx.notify();
    }

    fn close(&mut self, restore: bool, cx: &mut Context<Self>) {
        let was = self.open.is_some();
        self.open = None;
        self.worktree_menu = false;
        self.busy_path = None;
        self.pick_error = None;
        self._pick = None;
        self.query.update(cx, |field, cx| field.set_text("", cx));
        if was {
            cx.emit(WorkspacePickerEvent::OpenChanged(false));
        }
        if restore {
            cx.emit(WorkspacePickerEvent::Closed);
        }
        cx.notify();
    }

    fn base_branches(&self) -> &[GitBranch] {
        self.branches
            .as_ref()
            .map_or(&[], |branches| branches.branches.as_slice())
    }

    fn rows(&self, cx: &App) -> Vec<String> {
        base_rows(self.base_branches(), self.query.read(cx).text())
    }

    pub fn choose_mode(&mut self, mode: WorkspaceMode, cx: &mut Context<Self>) {
        let base = (mode == WorkspaceMode::Worktree).then(|| self.base());
        self.mode = mode;
        if base.is_some() {
            self.base = base.clone();
        }
        cx.emit(WorkspacePickerEvent::ModeChanged { mode, base });
        self.close(true, cx);
    }

    pub fn pick_base(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(base) = self.rows(cx).get(index).cloned() else {
            return;
        };
        self.base = Some(base.clone());
        cx.emit(WorkspacePickerEvent::BaseChanged(base));
        self.close(true, cx);
    }

    pub fn open_existing(&mut self, cx: &mut Context<Self>) {
        if self.worktree_menu {
            return;
        }
        self.worktree_menu = true;
        self.active_existing = 0;
        if self.worktrees.is_none() {
            let task = list(self.machine.clone(), self.cwd.clone(), cx);
            self._worktrees = Some(cx.spawn(async move |picker, cx| {
                let result = task.await;
                let _gone = picker.update(cx, |picker, cx| {
                    picker.worktrees = Some(result);
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn close_existing(&mut self, cx: &mut Context<Self>) {
        if self.worktree_menu {
            self.worktree_menu = false;
            self.pick_error = None;
            cx.notify();
        }
    }

    pub fn pick_error(&self) -> Option<&str> {
        self.pick_error.as_deref()
    }

    pub fn select_worktree(&mut self, tree: Worktree, cx: &mut Context<Self>) {
        let Some(select) = self.select.clone() else {
            return;
        };
        if self.busy_path.is_some() {
            return;
        }
        self.busy_path = Some(tree.path.clone());
        self.pick_error = None;
        self._pick = Some(cx.spawn(async move |picker, cx| {
            let answer = cx.update(|cx| select(tree, cx));
            let result = answer.await;
            let _gone = picker.update(cx, |picker, cx| match result {
                Ok(()) => picker.close(true, cx),
                Err(error) => {
                    picker.pick_error = Some(error);
                    picker.busy_path = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.close(false, cx);
        cx.emit(WorkspacePickerEvent::OpenSettings);
    }

    fn arrow(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let count = self.rows(cx).len();
        if count == 0 {
            return;
        }
        self.active = match event.keystroke.key.as_str() {
            "down" => (self.active + 1) % count,
            "up" => (self.active + count - 1) % count,
            _ => return,
        };
        self.activity.navigation();
        cx.stop_propagation();
        cx.notify();
    }

    fn mode_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.worktree_menu && matches!(event.keystroke.key.as_str(), "up" | "down" | "enter") {
            let trees = self
                .worktrees
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .map(existing_worktrees)
                .unwrap_or_default();
            if !trees.is_empty() {
                match event.keystroke.key.as_str() {
                    "down" => self.active_existing = (self.active_existing + 1) % trees.len(),
                    "up" => {
                        self.active_existing =
                            (self.active_existing + trees.len() - 1) % trees.len()
                    }
                    "enter" => self.select_worktree(trees[self.active_existing].clone(), cx),
                    _ => unreachable!(),
                }
                self.activity.navigation();
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        match event.keystroke.key.as_str() {
            "right" if self.select.is_some() => self.open_existing(cx),
            "left" if self.worktree_menu => self.close_existing(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn shortcut(cx: &App) -> Option<String> {
        cx.try_global::<SettingsRuntime>()
            .and_then(|runtime| runtime.shortcuts.chord(TOGGLE_WORKSPACE_COMMAND))
            .map(shortcut_label)
    }

    fn popover(&self, id: &'static str, anchor: &AnchorSlot, options: PopoverOptions) -> Popover {
        minicode_ui::menu::picker::picker_popover(id, Anchor::Slot(anchor.clone()))
            .inline(self.inline)
            .options(options)
    }

    fn mode_trigger(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let enabled = self.mode_enabled();
        let expanded = self.open == Some(Surface::Mode);
        let label = workspace_label(self.mode);
        let (hover, ink, tertiary) = (theme.fill_hover, theme.text, theme.text_tertiary);
        let title = Self::shortcut(cx).map_or_else(
            || format!("Workspace: {label}"),
            |shortcut| format!("Workspace: {label} ({shortcut})"),
        );
        div()
            .id("workspace-mode")
            .debug_selector(|| "workspace-mode".to_owned())
            .named(
                gpui::Role::Button,
                SharedString::from(format!("Workspace {label}")),
            )
            .children(minicode_ui::locator::locator(
                cx,
                if enabled {
                    minicode_ui::locator::Target::Press
                } else {
                    minicode_ui::locator::Target::Surface
                },
                Some("workspace-mode".into()),
                format!("Workspace {label}").into(),
            ))
            .tooltip(tooltip(title))
            .flex()
            .h(px(TRIGGER_HEIGHT))
            .min_w_0()
            .max_w(px(TRIGGER_MAX))
            .ml(px(if self.bubble_segment {
                0.
            } else {
                -TRIGGER_PULL
            }))
            .items_center()
            .gap(px(TRIGGER_GAP))
            .rounded(self.trigger_radius)
            .px(px(TRIGGER_X))
            .text_step(SMALL)
            .text_color(if expanded { ink } else { tertiary })
            .when(expanded, |button| button.bg(hover))
            .when(!enabled, |button| button.opacity(DISABLED))
            .when(enabled, |button| {
                button
                    .reachable(minicode_outline(theme))
                    .hover(move |button| button.bg(hover).text_color(ink))
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                        window.prevent_default()
                    })
                    .on_click(cx.listener(|picker, event, window, cx| {
                        picker.activity.from_click(event);
                        picker.toggle(Surface::Mode, window, cx);
                    }))
            })
            .child(self.mode_anchor.probe())
            .child(Icon::new(
                workspace_icon(self.mode),
                px(ICON),
                if expanded { ink } else { tertiary },
            ))
            .child(div().min_w_0().truncate().child(label))
    }

    fn base_trigger(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let base = self.base();
        let enabled = self.base_enabled();
        git_trigger(
            GitTrigger {
                id: "workspace-base",
                label: self.settled.then(|| format!("From {base}")),
                title: format!("Create from {base}"),
                worktree: false,
                expanded: self.open == Some(Surface::Base),
                enabled,
                radius: self.trigger_radius,
            },
            &self.base_anchor,
            theme,
        )
        .when(self.bubble_segment, |button| button.ml_0())
        .when(enabled, |button| {
            button
                .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                    window.prevent_default()
                })
                .on_click(cx.listener(|picker, event, window, cx| {
                    picker.activity.from_click(event);
                    picker.toggle(Surface::Base, window, cx);
                }))
        })
    }
}

impl Render for WorkspacePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let mode_trigger = (!self.inline).then(|| self.mode_trigger(&theme, cx));
        let base_trigger = (!self.inline && self.mode == WorkspaceMode::Worktree)
            .then(|| self.base_trigger(&theme, cx));
        let mode_menu = (self.open == Some(Surface::Mode)).then(|| self.mode_menu(&theme, cx));
        let existing = (self.open == Some(Surface::Mode) && self.worktree_menu)
            .then(|| self.existing_menu(&theme, cx));
        let base_menu = (self.open == Some(Surface::Base)).then(|| self.base_menu(&theme, cx));
        div()
            .relative()
            .flex()
            .min_w_0()
            .items_center()
            .when(self.inline, |root| root.w_full().flex_col().items_start())
            .children(mode_trigger)
            .children(base_trigger)
            .children(mode_menu)
            .children(existing)
            .children(base_menu)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn branch(name: &str, remote: Option<&str>) -> GitBranch {
        GitBranch {
            name: name.to_owned(),
            current: false,
            remote: remote.map(str::to_owned),
            worktree: None,
        }
    }

    #[test]
    fn base_choices_name_remote_branches_once_and_filter_case_blind() {
        let branches = [
            branch("main", None),
            branch("feature/Login", None),
            branch("release", Some("origin")),
            branch("main", None),
        ];
        assert_eq!(
            base_rows(&branches, ""),
            ["feature/Login", "origin/release", "main"],
            "a repeated ref is listed once, where it last appears"
        );
        assert_eq!(base_rows(&branches, "LOGIN"), ["feature/Login"]);
        assert_eq!(base_rows(&branches, "origin/"), ["origin/release"]);
    }

    #[test]
    fn the_base_falls_back_to_the_current_branch_then_head() {
        let branches: GitBranches = serde_json::from_value(json!({
            "current": "develop", "detached": false, "branches": []
        }))
        .expect("synthetic branches");
        assert_eq!(effective_base(Some("v2"), Some(&branches)), "v2");
        assert_eq!(effective_base(Some(""), Some(&branches)), "develop");
        assert_eq!(effective_base(None, None), "HEAD");
    }

    #[test]
    fn existing_worktrees_skip_the_main_checkout_and_missing_folders() {
        let list: WorktreeList = serde_json::from_value(json!({
            "defaultRoot": null,
            "worktrees": [
                { "path": "/p", "branch": "main", "head": "aaaaaaaaaa", "isMain": true, "locked": false,
                  "prunable": false, "missing": false, "dirty": false, "unpushed": 0, "sessionIds": [] },
                { "path": "/w/a", "branch": null, "head": "1234567890", "isMain": false, "locked": false,
                  "prunable": false, "missing": false, "dirty": false, "unpushed": 0, "sessionIds": [] },
                { "path": "/w/gone", "branch": "old", "head": "bbbbbbbbbb", "isMain": false, "locked": false,
                  "prunable": true, "missing": true, "dirty": null, "unpushed": null, "sessionIds": [] }
            ]
        }))
        .expect("synthetic list");
        let trees = existing_worktrees(&list);
        assert_eq!(trees.len(), 1);
        assert_eq!(worktree_name(&trees[0]), "Detached 1234567");
        assert_eq!(workspace_label(WorkspaceMode::Worktree), "New worktree");
        assert_eq!(workspace_label(WorkspaceMode::Current), "Current checkout");
    }
}

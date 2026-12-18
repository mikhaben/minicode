use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, Styled, Subscription, Window,
    div, prelude::*, px,
};
use minicode_app_client::rules::workspace_tabs::same_project_path;
use minicode_connection::minicode_protocol::git::{GitBranches, GitBranchesMethod, GitCwdParams};
use minicode_connection::minicode_protocol::worktrees::{Worktree, WorktreeList};
use minicode_display::paths::pretty_cwd;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::{Align, Anchor, AnchorSlot, Popover, PopoverOptions, Side};
use minicode_ui::theme::theme;

use crate::machine::Machine;
use crate::source_control::branch_picker::{
    BranchPicker, BranchPickerEvent, GitTrigger, git_trigger,
};
use crate::source_control::create_worktree::{CreateWorktree, CreateWorktreeEvent};

#[cfg(test)]
mod control_tests;

pub const NO_BRANCH_LABEL: &str = "No branch selected";

const MENU_WIDTH: f32 = 320.;
const MENU_MAX: f32 = 400.;
const DISABLED: f32 = 0.4;
const SHORT_SHA: usize = 7;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreePickerEvent {
    Select(Worktree),
    BranchChanged,
    Manage,
    Closed,
}

pub fn working_copy_rows(data: Option<&WorktreeList>, query: &str) -> Vec<Worktree> {
    let needle = query.to_lowercase();
    data.into_iter()
        .flat_map(|data| &data.worktrees)
        .filter(|tree| {
            format!(
                "{} {}",
                tree.branch.as_deref().unwrap_or("detached"),
                tree.path
            )
            .to_lowercase()
            .contains(&needle)
        })
        .cloned()
        .collect()
}

pub fn active_row(rows: &[Worktree], active_path: Option<&str>, execution_cwd: &str) -> usize {
    let target = active_path.unwrap_or(execution_cwd);
    rows.iter()
        .position(|tree| same_project_path(&tree.path, target))
        .unwrap_or(0)
}

pub fn working_copy_label(
    removed: bool,
    branches: Option<&GitBranches>,
    settled: bool,
    in_worktree: bool,
) -> String {
    if removed {
        return NO_BRANCH_LABEL.to_owned();
    }
    match branches.and_then(|branches| branches.current.as_deref().map(|c| (branches, c))) {
        Some((branches, current)) if branches.detached => format!("detached {current}"),
        Some((_, current)) => current.to_owned(),
        None if !settled => "Loading…".to_owned(),
        None if in_worktree => "Worktree unavailable".to_owned(),
        None => "No repo".to_owned(),
    }
}

pub fn tree_title(tree: &Worktree) -> String {
    match &tree.branch {
        Some(branch) => branch.clone(),
        None => format!(
            "Detached {}",
            tree.head.get(..SHORT_SHA).unwrap_or(&tree.head)
        ),
    }
}

pub fn tree_place(tree: &Worktree) -> String {
    let place = if tree.is_main {
        "Project folder".to_owned()
    } else {
        pretty_cwd(&tree.path)
    };
    if tree.missing {
        format!("{place} · Missing")
    } else {
        place
    }
}

struct BranchMode {
    picker: Entity<BranchPicker>,
    shown: bool,
    _events: Subscription,
}

pub struct WorktreePicker {
    machine: Machine,
    cwd: String,
    execution_cwd: String,
    enabled: bool,
    opens_new_session: bool,
    removed: bool,
    manage: bool,
    open: bool,
    branches: Option<GitBranches>,
    settled: bool,
    data: Option<WorktreeList>,
    load_error: Option<String>,
    pick_error: Option<String>,
    pending: bool,
    active_path: Option<String>,
    activity: minicode_ui::menu::picker::PickerActivity,
    query: Entity<Field>,
    anchor: AnchorSlot,
    focus: FocusHandle,
    creating: Option<(Entity<CreateWorktree>, Subscription)>,
    branch: Option<BranchMode>,
    _branches: Option<super::resource::Binding<GitBranches>>,
    _list: Option<super::resource::Binding<WorktreeList>>,
    _query: Subscription,
}

impl EventEmitter<WorktreePickerEvent> for WorktreePicker {}

impl Focusable for WorktreePicker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl WorktreePicker {
    pub fn new(
        machine: Machine,
        cwd: String,
        execution_cwd: String,
        removed: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder("Search working copies…", cx);
            field.set_label("Search working copies");
            field
        });
        let typed = cx.subscribe(&query, |picker, _, event, cx| match event {
            FieldEvent::Changed => {
                picker.active_path = None;
                cx.notify();
            }
            FieldEvent::Submit => {
                let rows = picker.rows(cx);
                let active = picker.active(&rows);
                if let Some(tree) = rows.get(active).cloned() {
                    picker.select(tree, cx);
                }
            }
            FieldEvent::SubmitSecondary => {}
        });
        let mut picker = Self {
            machine,
            cwd,
            execution_cwd,
            enabled: true,
            opens_new_session: false,
            removed,
            manage: false,
            open: false,
            branches: None,
            settled: false,
            data: None,
            load_error: None,
            pick_error: None,
            pending: false,
            active_path: None,
            activity: Default::default(),
            query,
            anchor: AnchorSlot::default(),
            focus: cx.focus_handle(),
            creating: None,
            branch: None,
            _branches: None,
            _list: None,
            _query: typed,
        };
        picker.load_branches(cx);
        picker
    }

    pub fn set_paths(
        &mut self,
        cwd: String,
        execution_cwd: String,
        removed: bool,
        cx: &mut Context<Self>,
    ) {
        if cwd == self.cwd && execution_cwd == self.execution_cwd && removed == self.removed {
            return;
        }
        self.cwd = cwd;
        self.execution_cwd = execution_cwd;
        self.removed = removed;
        self.data = None;
        self.load_error = None;
        self.load_branches(cx);
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        if !enabled {
            self._branches = None;
            if !self.pending {
                self.open = false;
            }
            self.creating = None;
            self.branch = None;
        } else {
            self.load_branches(cx);
        }
        self.load_list(cx);
        cx.notify();
    }

    pub fn set_opens_new_session(&mut self, opens: bool, cx: &mut Context<Self>) {
        self.opens_new_session = opens;
        cx.notify();
    }

    pub fn offer_manage(&mut self, offered: bool, cx: &mut Context<Self>) {
        self.manage = offered;
        cx.notify();
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn data(&self) -> Option<&WorktreeList> {
        self.data.as_ref()
    }

    pub fn create_dialog(&self) -> Option<Entity<CreateWorktree>> {
        self.creating.as_ref().map(|(dialog, _)| dialog.clone())
    }

    pub fn branch_picker(&self) -> Option<Entity<BranchPicker>> {
        self.branch
            .as_ref()
            .filter(|mode| mode.shown)
            .map(|mode| mode.picker.clone())
    }

    fn in_worktree(&self) -> bool {
        !same_project_path(&self.cwd, &self.execution_cwd)
    }

    fn branch_cwd(&self) -> String {
        if self.removed {
            self.cwd.clone()
        } else {
            self.execution_cwd.clone()
        }
    }

    fn lists(&self) -> bool {
        self.enabled
            && (self.removed
                || self
                    .branches
                    .as_ref()
                    .is_some_and(|branches| branches.current.is_some())
                || self.in_worktree())
    }

    fn load_branches(&mut self, cx: &mut Context<Self>) {
        if self.cwd.is_empty() || self.cwd == "~" {
            self.branches = None;
            self.settled = true;
            self._branches = None;
            cx.notify();
            return;
        }
        let source = super::resource::method::<GitBranchesMethod>(
            &self.machine,
            &self.branch_cwd(),
            GitCwdParams {
                cwd: self.branch_cwd(),
            },
            cx,
        );
        let snapshot = source.read(cx).snapshot.clone();
        self.branches = snapshot.data;
        self.settled = snapshot.settled;
        super::resource::follow(
            &mut self._branches,
            source,
            |picker, snapshot, cx| {
                picker.branches = snapshot.data.clone();
                picker.settled = snapshot.settled;
                picker.load_list(cx);
                cx.notify();
            },
            cx,
        );
        self.load_list(cx);
    }

    pub fn load_list(&mut self, cx: &mut Context<Self>) {
        if !self.lists() {
            self._list = None;
            return;
        }
        let source = super::worktrees::resource(&self.machine, &self.cwd, cx);
        let snapshot = source.read(cx).snapshot.clone();
        self.data = snapshot.data;
        self.load_error = snapshot.error;
        super::resource::follow(
            &mut self._list,
            source,
            |picker, snapshot, cx| {
                picker.data = snapshot.data.clone();
                picker.load_error = snapshot.error.clone();
                cx.notify();
            },
            cx,
        );
    }

    fn rows(&self, cx: &App) -> Vec<Worktree> {
        working_copy_rows(self.data.as_ref(), self.query.read(cx).text())
    }

    fn active(&self, rows: &[Worktree]) -> usize {
        active_row(rows, self.active_path.as_deref(), &self.execution_cwd)
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.lists() {
            return;
        }
        self.active_path = None;
        self.query.update(cx, |field, cx| field.set_text("", cx));
        if self.open {
            self.open = false;
        } else {
            self.load_list(cx);
            self.open = true;
            window.focus(&self.query.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.active_path = None;
        self.query.update(cx, |field, cx| field.set_text("", cx));
        cx.emit(WorktreePickerEvent::Closed);
        cx.notify();
    }

    fn select(&mut self, tree: Worktree, cx: &mut Context<Self>) {
        if tree.missing || self.pending {
            return;
        }
        self.pending = true;
        self.pick_error = None;
        self.active_path = Some(tree.path.clone());
        cx.emit(WorktreePickerEvent::Select(tree));
        cx.notify();
    }

    pub fn selection_finished(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.pending = false;
        match result {
            Ok(()) => self.dismiss(cx),
            Err(error) => {
                self.pick_error = Some(error);
                cx.notify();
            }
        }
    }

    fn start_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.open = false;
        let (machine, cwd, base) = (self.machine.clone(), self.cwd.clone(), self.branch_cwd());
        let root = self
            .data
            .as_ref()
            .and_then(|data| data.default_root.clone());
        let dialog = cx.new(|cx| CreateWorktree::new(machine, cwd, base, root, window, cx));
        let events = cx.subscribe(&dialog, |picker, _, event: &CreateWorktreeEvent, cx| {
            picker.creating = None;
            match event {
                CreateWorktreeEvent::Created(tree) => picker.select(tree.clone(), cx),
                CreateWorktreeEvent::Cancelled => cx.emit(WorktreePickerEvent::Closed),
            }
            cx.notify();
        });
        self.creating = Some((dialog, events));
        cx.notify();
    }

    fn switch_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.removed || self.pending {
            return;
        }
        self.open = false;
        let (machine, cwd) = (self.machine.clone(), self.execution_cwd.clone());
        let in_worktree = self.in_worktree();
        let enabled = self.enabled;
        let picker = cx.new(|cx| {
            let mut picker = BranchPicker::new(machine, cwd, cx);
            picker.set_worktree(in_worktree, cx);
            picker.set_enabled(enabled, cx);
            picker.set_side(Side::Top);
            picker
        });
        let events = cx.subscribe(&picker, |this, _, event: &BranchPickerEvent, cx| {
            match event {
                BranchPickerEvent::Changed => cx.emit(WorktreePickerEvent::BranchChanged),
                BranchPickerEvent::Closed => cx.emit(WorktreePickerEvent::Closed),
                BranchPickerEvent::OpenChanged(false) => {
                    if let Some(mode) = &mut this.branch {
                        mode.shown = false;
                    }
                }
                BranchPickerEvent::OpenChanged(true) => {}
            }
            cx.notify();
        });
        picker.update(cx, |picker, cx| picker.toggle(window, cx));
        self.branch = Some(BranchMode {
            picker,
            shown: true,
            _events: events,
        });
        cx.notify();
    }

    fn manage(&mut self, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.dismiss(cx);
        cx.emit(WorktreePickerEvent::Manage);
    }

    fn arrow(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        let count = rows.len();
        if count == 0 {
            return;
        }
        let active = self.active(&rows);
        let next = match event.keystroke.key.as_str() {
            "down" => (active + 1) % count,
            "up" => (active + count - 1) % count,
            _ => return,
        };
        self.active_path = Some(rows[next].path.clone());
        self.activity.navigation();
        cx.stop_propagation();
        cx.notify();
    }
}

mod popover;

impl Render for WorktreePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let creating = self.create_dialog();
        if let Some(picker) = self.branch_picker() {
            return div()
                .relative()
                .flex()
                .min_w_0()
                .flex_shrink_1()
                .child(picker)
                .children(creating);
        }
        let enabled = self.lists();
        let title = if self.removed {
            "Select a branch or worktree to continue this session".to_owned()
        } else {
            format!("Working copy: {}", pretty_cwd(&self.execution_cwd))
        };
        let trigger = git_trigger(
            GitTrigger {
                id: "working-copy-picker",
                label: Some(working_copy_label(
                    self.removed,
                    self.branches.as_ref(),
                    self.settled,
                    self.in_worktree(),
                )),
                title,
                worktree: !self.removed && self.in_worktree(),
                expanded: self.open,
                enabled,
                radius: RADIUS_DESKTOP.sm,
            },
            &self.anchor,
            &theme,
        )
        .children(minicode_ui::locator::locator(
            cx,
            if enabled {
                minicode_ui::locator::Target::Press
            } else {
                minicode_ui::locator::Target::Surface
            },
            Some("working-copy-picker".into()),
            "Working copy".into(),
        ))
        .when(enabled, |button| {
            button.on_click(cx.listener(|picker, event, window, cx| {
                picker.activity.from_click(event);
                picker.toggle(window, cx);
            }))
        });
        let popover = self.open.then(|| self.popover(&theme, cx));
        div()
            .track_focus(&self.focus)
            .relative()
            .flex()
            .min_w_0()
            .flex_shrink_1()
            .child(trigger)
            .children(popover)
            .children(creating)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn tree(path: &str, branch: Option<&str>, main: bool, missing: bool) -> Worktree {
        serde_json::from_value(json!({
            "path": path, "head": "a1b2c3d4e5", "branch": branch, "isMain": main,
            "locked": false, "prunable": false, "missing": missing,
            "dirty": null, "unpushed": null, "sessionIds": []
        }))
        .expect("synthetic worktree")
    }

    fn list(trees: Vec<Worktree>) -> WorktreeList {
        serde_json::from_value(json!({ "worktrees": trees, "defaultRoot": null }))
            .expect("synthetic list")
    }

    #[test]
    fn search_matches_branch_or_path_and_names_a_detached_copy() {
        let data = list(vec![
            tree("/p/app", Some("main"), true, false),
            tree("/w/app-login", Some("feature/login"), false, false),
            tree("/w/app-old", None, false, true),
        ]);
        let paths = |query: &str| -> Vec<String> {
            working_copy_rows(Some(&data), query)
                .into_iter()
                .map(|tree| tree.path)
                .collect()
        };
        assert_eq!(paths("LOGIN"), ["/w/app-login"]);
        assert_eq!(paths("detached"), ["/w/app-old"]);
        assert_eq!(paths("").len(), 3);
        let old = &data.worktrees[2];
        assert_eq!(tree_title(old), "Detached a1b2c3d");
        assert_eq!(tree_place(old), "/w/app-old · Missing");
        assert_eq!(tree_place(&data.worktrees[0]), "Project folder");
    }

    #[test]
    fn the_highlight_follows_the_working_copy_until_the_pointer_moves_it() {
        let data = list(vec![
            tree("/p/app", Some("main"), true, false),
            tree("/w/app-login", Some("feature/login"), false, false),
        ]);
        let rows = working_copy_rows(Some(&data), "");
        assert_eq!(active_row(&rows, None, "/w/app-login/"), 1);
        assert_eq!(active_row(&rows, Some("/p/app"), "/w/app-login"), 0);
        assert_eq!(active_row(&rows, None, "/elsewhere"), 0);
    }

    #[test]
    fn the_label_says_why_there_is_no_branch() {
        let branches: GitBranches = serde_json::from_value(json!({
            "current": "abc1234", "detached": true, "branches": []
        }))
        .expect("synthetic branches");
        assert_eq!(
            working_copy_label(false, Some(&branches), true, false),
            "detached abc1234"
        );
        assert_eq!(
            working_copy_label(true, Some(&branches), true, false),
            NO_BRANCH_LABEL
        );
        assert_eq!(working_copy_label(false, None, false, false), "Loading…");
        assert_eq!(
            working_copy_label(false, None, true, true),
            "Worktree unavailable"
        );
        assert_eq!(working_copy_label(false, None, true, false), "No repo");
    }
}

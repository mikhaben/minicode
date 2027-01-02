use std::rc::Rc;

use gpui::{
    AnyElement, AnyWindowHandle, App, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, SharedString, Styled,
    Subscription, Task, Window, div, prelude::*, px,
};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::git::{
    GitBranchParams, GitBranches, GitBranchesMethod, GitCheckoutMethod, GitCheckoutParams,
    GitCommitMessageParams, GitCommitMethod, GitCreateBranchMethod, GitCwdParams,
    GitStageAllMethod, GitStashMethod, GitStashParams,
};
use minicode_theme::{MOTION, RADIUS_DESKTOP, Theme};
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::modal::{Modal, Motion, Phase};
use minicode_ui::popover::{Align, Anchor, AnchorSlot, Popover, PopoverOptions, Side};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;

use crate::actions::TextRunTicket;
use crate::changes::spinner;
use crate::problem;
use minicode_app_core::background::{self, WorkId};
use minicode_app_core::machine::Machine;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_10, PX_11, PX_12, PX_13, TextStep, TypeScaled};

mod dialogs;
mod generation;
mod pending;
mod popover;

pub use pending::{Pending, blocked_detail};

const MENU_WIDTH: f32 = 280.;
const MENU_MIN: f32 = 180.;
const MENU_MAX: f32 = 280.;
const TRIGGER_HEIGHT: f32 = 24.;
const TRIGGER_MAX: f32 = 256.;
const TRIGGER_PULL: f32 = 6.;
const TRIGGER_GAP: f32 = 6.;
const TRIGGER_PAD: f32 = 6.;
const TRIGGER_TEXT: TextStep = PX_12;
const TRIGGER_ICON: f32 = 14.;
const LOADING_BAR: f32 = 6.;
const LOADING_ALPHA: f32 = 0.5;
const TAG_TEXT: TextStep = PX_10;
const TAG_PAD: f32 = 4.;
const DISABLED: f32 = 0.4;
const SEARCH_GAP: f32 = 8.;
const TEXT: TextStep = PX_13;
const SMALL_TEXT: TextStep = PX_11;
const BUTTON_X: f32 = 12.;
const BUTTON_Y: f32 = 6.;
const BUTTON_TEXT: TextStep = PX_12;
const BUTTON_GAP: f32 = 6.;
const SPINNER: f32 = 14.;
const FIELD_HEIGHT: f32 = 36.;
const FIELD_X: f32 = 10.;
const BODY_GAP: f32 = 16.;
const LABEL_GAP: f32 = 6.;
const MESSAGE_MIN: f32 = 20.;
const MESSAGE_MAX: f32 = 160.;
const MESSAGE_X: f32 = 8.;
const MESSAGE_Y: f32 = 4.;
const LOCAL_CHANGES: &str = "local_changes";
const NO_REPO: &str = "No repo";
const NEW_BRANCH: &str = "New branch";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchRow {
    pub name: String,
    pub remote: Option<String>,
    pub current: bool,
    pub worktree: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TriggerState {
    Loading,
    NoRepo,
    Branch(String),
}

pub fn branch_rows(
    branches: Option<&GitBranches>,
    selected: Option<&str>,
    query: &str,
) -> Vec<BranchRow> {
    let Some(branches) = branches else {
        return Vec::new();
    };
    let needle = query.trim().to_lowercase();
    let selected = selected.or(branches.current.as_deref());
    branches
        .branches
        .iter()
        .filter(|entry| {
            let hay = match &entry.remote {
                Some(remote) => format!("{} {remote}", entry.name),
                None => entry.name.clone(),
            };
            needle.is_empty() || hay.to_lowercase().contains(&needle)
        })
        .map(|entry| BranchRow {
            name: entry.name.clone(),
            remote: entry.remote.clone(),
            current: Some(entry.name.as_str()) == selected && entry.remote.is_none(),
            worktree: entry.worktree.as_deref().map(|path| {
                format!(
                    "in worktree {}",
                    std::path::Path::new(path)
                        .file_name()
                        .map_or(path.into(), |name| name.to_string_lossy())
                )
            }),
        })
        .collect()
}

pub fn create_row(branches: Option<&GitBranches>, query: &str) -> Option<String> {
    let name = query.trim();
    let taken = branches.is_some_and(|branches| {
        branches
            .branches
            .iter()
            .any(|entry| entry.remote.is_none() && entry.name == name)
    });
    (!taken).then(|| name.to_owned())
}

pub fn create_label(name: &str) -> String {
    if name.is_empty() {
        NEW_BRANCH.to_owned()
    } else {
        format!("Create and checkout {name}")
    }
}

pub fn trigger_state(
    in_project: bool,
    branch: Option<&str>,
    branches: Option<&GitBranches>,
    settled: bool,
) -> TriggerState {
    let current = branch.or(branches.and_then(|branches| branches.current.as_deref()));
    match current {
        Some(current) => {
            let detached = branch.is_none() && branches.is_some_and(|branches| branches.detached);
            TriggerState::Branch(if detached {
                format!("detached {current}")
            } else {
                current.to_owned()
            })
        }
        None if in_project && !settled => TriggerState::Loading,
        None => TriggerState::NoRepo,
    }
}

fn blocked_by_changes(error: &CommandError) -> bool {
    matches!(error, CommandError::Server(wire) if wire.reason.as_deref() == Some(LOCAL_CHANGES))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Resolve {
    Stash,
    Commit,
}

struct Creating {
    name: Entity<Field>,
    _events: Subscription,
}

struct Blocked {
    pending: Pending,
    message: Entity<Field>,
    busy: Option<Resolve>,
    error: Option<String>,
    _events: Subscription,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BranchPickerEvent {
    Changed,
    Closed,
    OpenChanged(bool),
}

pub struct BranchPicker {
    trigger_radius: Pixels,
    bubble_segment: bool,
    machine: Machine,
    cwd: String,
    branch: Option<String>,
    worktree: bool,
    enabled: bool,
    side: Side,
    inline: bool,
    branches: Option<GitBranches>,
    settled: bool,
    open: bool,
    active: usize,
    activity: minicode_ui::menu::picker::PickerActivity,
    busy: bool,
    work: Option<WorkId>,
    error: Option<String>,
    creating: Option<Creating>,
    blocked: Option<Blocked>,
    generating: Option<(Task<()>, Rc<TextRunTicket>)>,
    query: Entity<Field>,
    anchor: AnchorSlot,
    focus: FocusHandle,
    window: Option<AnyWindowHandle>,
    dialog_focus: minicode_ui::modal::ModalFocus,
    _load: Option<super::resource::Binding<GitBranches>>,
    _query: Subscription,
    _release: Subscription,
}

impl EventEmitter<BranchPickerEvent> for BranchPicker {}

impl Focusable for BranchPicker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BranchPicker {
    pub fn new(machine: Machine, cwd: String, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder("Search or create a branch...", cx);
            field.set_label("Search or create a branch");
            field
        });
        let typed = cx.subscribe(&query, |picker, _, event, cx| match event {
            FieldEvent::Changed => {
                picker.active = 0;
                picker.error = None;
                cx.notify();
            }
            FieldEvent::Submit => picker.pick_active(cx),
            FieldEvent::SubmitSecondary => {}
        });
        let mut picker = Self {
            machine,
            cwd,
            branch: None,
            worktree: false,
            enabled: true,
            side: Side::Top,
            inline: false,
            trigger_radius: RADIUS_DESKTOP.sm,
            bubble_segment: false,
            branches: None,
            settled: false,
            open: false,
            active: 0,
            activity: Default::default(),
            busy: false,
            work: None,
            error: None,
            creating: None,
            blocked: None,
            generating: None,
            query,
            anchor: AnchorSlot::default(),
            focus: cx.focus_handle(),
            window: None,
            dialog_focus: minicode_ui::modal::ModalFocus::new(cx),
            _load: None,
            _query: typed,
            _release: cx.on_release(|picker: &mut Self, cx| {
                picker.cancel_generation(cx);
                picker.hand_over(cx);
            }),
        };
        picker.reload(cx);
        picker
    }

    fn in_project(&self) -> bool {
        !self.cwd.is_empty() && self.cwd != "~"
    }

    pub fn use_bubble_segment(&mut self) {
        self.trigger_radius = RADIUS_DESKTOP.pill;
        self.bubble_segment = true;
    }

    pub fn set_cwd(&mut self, cwd: String, cx: &mut Context<Self>) {
        if cwd != self.cwd {
            self.cancel_generation(cx);
            self.cwd = cwd;
            self.branches = None;
            self.reload(cx);
        }
    }

    pub fn set_branch(&mut self, branch: Option<String>, cx: &mut Context<Self>) {
        self.branch = branch;
        cx.notify();
    }

    pub fn set_worktree(&mut self, worktree: bool, cx: &mut Context<Self>) {
        self.worktree = worktree;
        cx.notify();
    }

    pub fn set_side(&mut self, side: Side) {
        self.side = side;
    }

    pub fn open_inline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inline = true;
        self.set_open(true, window, cx);
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if enabled == self.enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            self.cancel_generation(cx);
            self.hand_over(cx);
            self._load = None;
            self.open = false;
            self.creating = None;
            self.blocked = None;
            self.busy = false;
            self.error = None;
        } else {
            self.reload(cx);
        }
        cx.notify();
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.in_project() {
            self._load = None;
            self.branches = None;
            self.settled = true;
            cx.notify();
            return;
        }
        let source = super::resource::method::<GitBranchesMethod>(
            &self.machine,
            &self.cwd,
            GitCwdParams {
                cwd: self.cwd.clone(),
            },
            cx,
        );
        let snapshot = source.read(cx).snapshot.clone();
        self.branches = snapshot.data;
        self.settled = snapshot.settled;
        super::resource::follow(
            &mut self._load,
            source,
            |picker, snapshot, cx| {
                picker.branches = snapshot.data.clone();
                picker.settled = snapshot.settled;
                cx.notify();
            },
            cx,
        );
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.blocked.is_some() {
            return;
        }
        if self.open {
            self.dismiss(true, cx);
        } else {
            self.set_open(true, window, cx);
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn branches(&self) -> Option<&GitBranches> {
        self.branches.as_ref()
    }

    fn surface_open(&self) -> bool {
        self.open || self.creating.is_some() || self.blocked.is_some()
    }

    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.surface_open();
        self.open = open;
        if open {
            self.window = Some(window.window_handle());
            self.active = 0;
            self.error = None;
            self.query.update(cx, |field, cx| field.set_text("", cx));
            window.focus(&self.query.focus_handle(cx), cx);
        }
        self.announce(was, cx);
        cx.notify();
    }

    fn announce(&self, was: bool, cx: &mut Context<Self>) {
        let now = self.surface_open();
        if now != was {
            cx.emit(BranchPickerEvent::OpenChanged(now));
        }
    }

    fn dismiss(&mut self, restore: bool, cx: &mut Context<Self>) {
        let was = self.surface_open();
        self.cancel_generation(cx);
        self.hand_over(cx);
        self.open = false;
        self.creating = None;
        self.blocked = None;
        self.busy = false;
        self.error = None;
        self.query.update(cx, |field, cx| field.set_text("", cx));
        self.query
            .update(cx, |field, cx| field.set_disabled(false, cx));
        self.announce(was, cx);
        if restore {
            cx.emit(BranchPickerEvent::Closed);
        }
        cx.notify();
    }

    fn hand_over(&mut self, cx: &mut App) {
        if let Some(work) = self.work.take() {
            background::reveal(work, cx);
        }
    }

    fn owns(&mut self, work: WorkId, switched: bool, cx: &mut Context<Self>) -> bool {
        if self.work == Some(work) {
            self.work = None;
            return true;
        }
        if switched {
            cx.emit(BranchPickerEvent::Changed);
            self.reload(cx);
        }
        false
    }

    fn rows(&self, cx: &App) -> Vec<BranchRow> {
        branch_rows(
            self.branches.as_ref(),
            self.branch.as_deref(),
            self.query.read(cx).text(),
        )
    }

    fn pick_active(&mut self, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        if let Some(row) = rows.get(self.active).cloned() {
            self.pick_branch(row, cx);
            return;
        }
        if let Some(name) = create_row(self.branches.as_ref(), self.query.read(cx).text())
            .filter(|name| !name.is_empty())
        {
            self.run(Pending::Create(name), cx);
        }
    }

    fn pick_branch(&mut self, row: BranchRow, cx: &mut Context<Self>) {
        if row.current {
            self.dismiss(true, cx);
            return;
        }
        self.run(
            Pending::Checkout {
                name: row.name,
                remote: row.remote,
            },
            cx,
        );
    }

    fn pick_create(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if !name.is_empty() {
            self.run(Pending::Create(name), cx);
            return;
        }
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder("feature/my-branch", cx);
            field.set_label("Branch name");
            field
        });
        let events = cx.subscribe(&field, |picker, field, event, cx| match event {
            FieldEvent::Submit => {
                let name = field.read(cx).text().trim().to_owned();
                if !name.is_empty() && !picker.busy {
                    picker.run(Pending::Create(name), cx);
                }
            }
            FieldEvent::Changed => cx.notify(),
            FieldEvent::SubmitSecondary => {}
        });
        window.focus(&field.focus_handle(cx), cx);
        self.window = Some(window.window_handle());
        self.open = false;
        self.error = None;
        self.query.update(cx, |query, cx| query.set_text("", cx));
        self.creating = Some(Creating {
            name: field,
            _events: events,
        });
        cx.notify();
    }

    fn switch(
        machine: &Machine,
        cwd: String,
        pending: &Pending,
        cx: &App,
    ) -> Task<Result<(), CommandError>> {
        match pending.clone() {
            Pending::Create(name) => {
                let task =
                    machine.request::<GitCreateBranchMethod>(GitBranchParams { cwd, name }, cx);
                cx.background_spawn(async move { task.await.map(drop) })
            }
            Pending::Checkout { name, remote } => {
                let task = machine
                    .request::<GitCheckoutMethod>(GitCheckoutParams { cwd, name, remote }, cx);
                cx.background_spawn(async move { task.await.map(drop) })
            }
        }
    }

    fn run(&mut self, pending: Pending, cx: &mut Context<Self>) {
        if self.busy || self.blocked.is_some() {
            return;
        }
        self.busy = true;
        self.error = None;
        self.query
            .update(cx, |field, cx| field.set_disabled(true, cx));
        if let Some(creating) = &self.creating {
            creating
                .name
                .update(cx, |field, cx| field.set_disabled(true, cx));
        }
        let task = Self::switch(&self.machine, self.cwd.clone(), &pending, cx);
        let work = pending.start(cx);
        self.work = Some(work);
        cx.notify();
        cx.spawn(async move |picker, cx| {
            let result = task
                .await
                .map_err(|error| (blocked_by_changes(&error), problem(error)));
            let told = result.clone().map_err(|(_, error)| error);
            cx.update(|cx| pending.settle(work, told, cx));
            let _gone = picker.update(cx, |picker, cx| {
                if !picker.owns(work, result.is_ok(), cx) {
                    return;
                }
                match result {
                    Ok(()) => picker.finish(cx),
                    Err((true, _)) => picker.block(pending, cx),
                    Err((false, error)) => {
                        picker.busy = false;
                        picker.error = Some(error);
                        picker
                            .query
                            .update(cx, |field, cx| field.set_disabled(false, cx));
                        if let Some(creating) = &picker.creating {
                            creating
                                .name
                                .update(cx, |field, cx| field.set_disabled(false, cx));
                        }
                        if let Some(window) = picker.window {
                            let focus = picker.creating.as_ref().map_or_else(
                                || picker.query.focus_handle(cx),
                                |creating| creating.name.focus_handle(cx),
                            );
                            cx.defer(move |cx| {
                                let _ = window.update(cx, |_, window, cx| window.focus(&focus, cx));
                            });
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        cx.emit(BranchPickerEvent::Changed);
        self.dismiss(true, cx);
        self.reload(cx);
    }

    fn block(&mut self, pending: Pending, cx: &mut Context<Self>) {
        let message = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_placeholder(format!("Message ({}\u{21a9} to commit)", mod_key()), cx);
            field.set_label("Commit message");
            field.set_height_range(px(MESSAGE_MIN), px(MESSAGE_MAX), cx);
            field
        });
        let events = cx.subscribe(&message, |picker, _, event, cx| match event {
            FieldEvent::SubmitSecondary => picker.commit(cx),
            FieldEvent::Changed => cx.notify(),
            FieldEvent::Submit => {}
        });
        self.open = false;
        self.creating = None;
        self.busy = false;
        self.error = None;
        self.blocked = Some(Blocked {
            pending,
            message,
            busy: None,
            error: None,
            _events: events,
        });
        cx.notify();
    }

    fn stash(&mut self, cx: &mut Context<Self>) {
        let Some(blocked) = &self.blocked else { return };
        if blocked.busy.is_some() || self.generating.is_some() {
            return;
        }
        let params = GitStashParams {
            cwd: self.cwd.clone(),
            message: Some(format!(
                "WIP before switching to {}",
                blocked.pending.name()
            )),
        };
        let work = self.machine.request::<GitStashMethod>(params, cx);
        self.resolve(
            Resolve::Stash,
            cx.background_spawn(async move { work.await.map(drop) }),
            cx,
        );
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        let Some(blocked) = &self.blocked else { return };
        let message = blocked.message.read(cx).text().trim().to_owned();
        if message.is_empty() || blocked.busy.is_some() || self.generating.is_some() {
            return;
        }
        let stage = self.machine.request::<GitStageAllMethod>(
            GitCwdParams {
                cwd: self.cwd.clone(),
            },
            cx,
        );
        let (machine, cwd) = (self.machine.clone(), self.cwd.clone());
        let work = cx.spawn(async move |_, cx| {
            stage.await?;
            let commit = cx.update(|cx| {
                machine.request::<GitCommitMethod>(
                    GitCommitMessageParams {
                        cwd,
                        message,
                        amend: false,
                    },
                    cx,
                )
            });
            commit.await.map(drop)
        });
        self.resolve(Resolve::Commit, work, cx);
    }

    fn resolve(
        &mut self,
        kind: Resolve,
        work: Task<Result<(), CommandError>>,
        cx: &mut Context<Self>,
    ) {
        let Some(blocked) = &mut self.blocked else {
            return;
        };
        if blocked.busy.is_some() {
            return;
        }
        blocked.busy = Some(kind);
        blocked.error = None;
        blocked
            .message
            .update(cx, |field, cx| field.set_disabled(true, cx));
        let pending = blocked.pending.clone();
        let (machine, cwd) = (self.machine.clone(), self.cwd.clone());
        let id = pending.start(cx);
        self.work = Some(id);
        cx.notify();
        cx.spawn(async move |picker, cx| {
            let saved = work.await.map_err(problem);
            let told = match saved {
                Ok(()) => cx
                    .update(|cx| Self::switch(&machine, cwd, &pending, cx))
                    .await
                    .map_err(|error| {
                        let kept = match kind {
                            Resolve::Stash => "Your changes are stashed.",
                            Resolve::Commit => "Your changes are committed.",
                        };
                        format!("{kept} {}", problem(error))
                    }),
                Err(error) => Err(error),
            };
            let done = told.clone();
            cx.update(|cx| pending.settle(id, told, cx));
            let _gone = picker.update(cx, |picker, cx| {
                if !picker.owns(id, done.is_ok(), cx) {
                    return;
                }
                match done {
                    Ok(()) => picker.finish(cx),
                    Err(error) => {
                        if let Some(blocked) = &mut picker.blocked {
                            blocked.busy = None;
                            blocked.error = Some(error);
                            blocked
                                .message
                                .update(cx, |field, cx| field.set_disabled(false, cx));
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn cancel_blocked(&mut self, cx: &mut Context<Self>) {
        if self.generating.is_some() {
            return;
        }
        self.dismiss(true, cx);
    }

    fn cancel_create(&mut self, cx: &mut Context<Self>) {
        self.dismiss(true, cx);
    }

    fn arrow(&mut self, event: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) {
        if self.busy || !self.query.focus_handle(cx).is_focused(window) {
            return;
        }
        let count = self.rows(cx).len();
        match event.keystroke.key.as_str() {
            "down" if count > 0 => self.active = (self.active + 1) % count,
            "up" if count > 0 => self.active = (self.active + count - 1) % count,
            _ => return,
        }
        self.activity.navigation();
        cx.stop_propagation();
        cx.notify();
    }
}

fn mod_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "\u{2318}"
    } else {
        "Ctrl+"
    }
}

pub struct GitTrigger {
    pub id: &'static str,
    pub label: Option<String>,
    pub title: String,
    pub worktree: bool,
    pub expanded: bool,
    pub enabled: bool,
    pub radius: Pixels,
}

pub fn git_trigger(
    trigger: GitTrigger,
    anchor: &AnchorSlot,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let GitTrigger {
        id,
        label,
        title,
        worktree,
        expanded,
        enabled,
        radius,
    } = trigger;
    let (hover, ink) = (theme.fill_hover, theme.text);
    let tertiary = theme.text_tertiary;
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .named(
            gpui::Role::Button,
            label.clone().unwrap_or_else(|| title.clone()),
        )
        .flex()
        .h(px(TRIGGER_HEIGHT))
        .min_w_0()
        .max_w(px(TRIGGER_MAX))
        .ml(px(-TRIGGER_PULL))
        .items_center()
        .gap(px(TRIGGER_GAP))
        .px(px(TRIGGER_PAD))
        .rounded(radius)
        .text_step(TRIGGER_TEXT)
        .text_color(if expanded { ink } else { tertiary })
        .when(expanded, |button| button.bg(hover))
        .tooltip(tooltip(title))
        .child(anchor.probe())
        .child(Icon::new(
            if worktree {
                HugeIcon::FolderTree
            } else {
                HugeIcon::GitBranch
            },
            px(TRIGGER_ICON),
            if expanded { ink } else { tertiary },
        ))
        .child(div().relative().min_w_0().flex_1().truncate().map(|line| {
            match label {
                Some(label) => line.child(label),
                None => line.child(div().invisible().child("main")).child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px((TRIGGER_TEXT.size() * 1.25 - LOADING_BAR) / 2.))
                        .h(px(LOADING_BAR))
                        .rounded_full()
                        .bg(tertiary.opacity(LOADING_ALPHA)),
                ),
            }
        }))
        .when(worktree, |button| {
            button.child(
                div()
                    .flex_none()
                    .rounded(RADIUS_DESKTOP.xs)
                    .bg(theme.fill_hover)
                    .px(px(TAG_PAD))
                    .text_step(TAG_TEXT)
                    .text_color(tertiary)
                    .child("Worktree"),
            )
        })
        .when(!enabled, |button| button.opacity(DISABLED))
        .when(enabled, move |button| {
            button
                .cursor_pointer()
                .reachable(minicode_outline(theme))
                .hover(move |button| button.bg(hover).text_color(ink))
        })
}

impl BranchPicker {
    fn trigger(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = trigger_state(
            self.in_project(),
            self.branch.as_deref(),
            self.branches.as_ref(),
            self.settled,
        );
        let (label, title, name) = match &state {
            TriggerState::Loading => (
                None,
                "Loading branch…".to_owned(),
                "Loading branch".to_owned(),
            ),
            TriggerState::NoRepo => (
                Some(NO_REPO.to_owned()),
                "No git repository".to_owned(),
                "No git repository".to_owned(),
            ),
            TriggerState::Branch(label) => (
                Some(label.clone()),
                label.clone(),
                format!("Branch {label}"),
            ),
        };
        let interactive = self.enabled && matches!(state, TriggerState::Branch(_));
        git_trigger(
            GitTrigger {
                id: "branch-picker",
                label,
                title,
                worktree: self.worktree,
                expanded: self.open,
                enabled: interactive,
                radius: self.trigger_radius,
            },
            &self.anchor,
            theme,
        )
        .when(self.bubble_segment, |button| button.ml_0())
        .named(gpui::Role::Button, SharedString::from(name.clone()))
        .children(minicode_ui::locator::locator(
            cx,
            if interactive {
                minicode_ui::locator::Target::Press
            } else {
                minicode_ui::locator::Target::Surface
            },
            Some("branch-picker".into()),
            name.into(),
        ))
        .when(interactive, |button| {
            button.on_click(cx.listener(|picker, event, window, cx| {
                picker.activity.from_click(event);
                picker.toggle(window, cx);
            }))
        })
    }
}

impl Render for BranchPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let trigger = (!self.inline).then(|| self.trigger(&theme, cx));
        let popover = self.open.then(|| self.popover(&theme, cx));
        let create = self.create_dialog(&theme, cx);
        let switch = self.switch_dialog(&theme, cx);
        div()
            .track_focus(&self.focus)
            .relative()
            .flex()
            .min_w_0()
            .flex_shrink_1()
            .when(self.inline, |root| root.w_full().flex_col())
            .children(trigger)
            .children(popover)
            .children(create)
            .children(switch)
    }
}

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AnyElement, AnyView, App, AppContext, ClickEvent, Context, Entity, InteractiveElement,
    IntoElement, ParentElement, Render, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use minicode_connection::link::{CommandError, MachineStatus};
use minicode_connection::minicode_protocol::ErrorCode;
use minicode_connection::minicode_protocol::sessions::{ProjectsList, ProjectsListParams};
use minicode_connection::minicode_protocol::worktrees::{
    RemovalCheck, Worktree, WorktreeList, WorktreeRemoval, WorktreeRemovalReview,
    WorktreesCheckRemove, WorktreesList, WorktreesListParams, WorktreesProject,
    WorktreesProjectParams, WorktreesRemove, WorktreesRemoveParams, WorktreesRemoveReviewed,
    WorktreesRemoveReviewedParams,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::Button;
use minicode_ui::a11y::Named;
use minicode_ui::controls::{
    Pagination, SettingsGroup, SettingsLook, Toggle, ToggleLook, page_count, page_rows,
};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::modal::{Modal, Motion, Phase};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::theme::theme;

use crate::create_worktree::{CreateWorktree, CreateWorktreeEvent};
use crate::problem;
use minicode_app_core::machine::Machine;
use minicode_app_core::picker_project::PickerProject;
use minicode_ui::type_scale::{PX_12, PX_12_5, PX_13, TypeScaled};

mod bulk;
#[cfg(test)]
mod control_tests;
mod delete;
mod rows;
mod sessions;

use bulk::{BulkRemoval, BulkResult};

pub(crate) const WORKTREES_PER_PAGE: usize = 5;

pub const SECTION_TITLE: &str = "Project worktrees";
pub const NO_WORKTREES: &str = "No additional worktrees";
pub const DELETE_TITLE: &str = "Delete worktree?";
pub const NO_PROJECT: &str = "Choose a Git project to manage its worktrees.";
const OFFLINE: &str = "Machine offline. Reconnect, then refresh to load its worktrees.";
const MISSING_TITLE: &str = "Remove worktree record?";

fn project_key(machine: &Machine, cwd: &str) -> String {
    minicode_app_core::scope::Scope {
        env: (machine.id != minicode_connection::machines::MachineId::local())
            .then(|| machine.id.0.clone()),
    }
    .path(cwd)
}

pub fn first_project(cwd: &str, projects: &[PickerProject]) -> String {
    if !cwd.is_empty() && cwd != "~" {
        return cwd.to_owned();
    }
    projects
        .iter()
        .filter(|project| project.listed)
        .map(|project| project.path.clone())
        .find(|path| !path.is_empty() && path != "~")
        .unwrap_or_default()
}

pub fn refresh_title(load_error: Option<&str>) -> String {
    match load_error {
        Some(error) => format!("Refresh failed: {error}. Click to retry."),
        None => "Refresh worktrees".to_owned(),
    }
}

fn refusal(
    removed: bool,
    reason: Option<impl serde::Serialize>,
    detail: Option<String>,
) -> Result<(), String> {
    if removed {
        return Ok(());
    }
    Err(detail
        .or_else(|| {
            reason
                .and_then(|reason| serde_json::to_value(reason).ok())
                .and_then(|value| value.as_str().map(str::to_owned))
        })
        .unwrap_or_else(|| "unknown".to_owned()))
}

fn load_problem(error: CommandError) -> String {
    match error {
        CommandError::Server(error)
            if error.reason.as_deref() == Some("not_a_repository")
                || error.message.starts_with("fatal: not a git repository") =>
        {
            "No Git repository in this folder. Choose a Git project using the project picker."
                .into()
        }
        CommandError::Server(error)
            if error.reason.as_deref() == Some("project_folder_missing") =>
        {
            "Project folder is missing. Restore the folder and refresh, or choose another project."
                .into()
        }
        CommandError::Server(error) if error.code == ErrorCode::Forbidden => {
            "Can’t access the project folder. Check its permissions on this machine, then refresh."
                .into()
        }
        CommandError::Failed { .. } | CommandError::UnknownMachine(_) => OFFLINE.into(),
        error => format!(
            "Couldn’t load worktrees. Refresh to try again, or choose another project. {}",
            problem(error)
        ),
    }
}

async fn project_id(machine: &Machine, cwd: String, cx: &gpui::AsyncApp) -> Result<String, String> {
    let task =
        cx.update(|cx| machine.request::<WorktreesProject>(WorktreesProjectParams { cwd }, cx));
    task.await
        .map(|project| project.project_id)
        .map_err(load_problem)
}

async fn list_for_project(
    machine: &Machine,
    project_id: String,
    cx: &gpui::AsyncApp,
) -> Result<WorktreeList, String> {
    let task = cx.update(|cx| {
        machine.request::<WorktreesList>(
            WorktreesListParams {
                project_id,
                app: None,
            },
            cx,
        )
    });
    task.await.map_err(load_problem)
}

pub fn list(machine: Machine, cwd: String, cx: &App) -> Task<Result<WorktreeList, String>> {
    cx.spawn(async move |cx| {
        let project_id = project_id(&machine, cwd, cx).await?;
        list_for_project(&machine, project_id, cx).await
    })
}

pub fn resource(
    machine: &Machine,
    cwd: &str,
    cx: &mut App,
) -> Entity<super::resource::Resource<WorktreeList>> {
    let (reader, path) = (machine.clone(), cwd.to_owned());
    super::resource::get(
        machine,
        cwd,
        "worktrees.list",
        move |cx| list(reader.clone(), path.clone(), cx),
        cx,
    )
}

pub fn check_remove(
    machine: Machine,
    cwd: String,
    path: String,
    force: bool,
    cx: &App,
) -> Task<Result<(), String>> {
    cx.spawn(async move |cx| {
        let project_id = project_id(&machine, cwd, cx).await?;
        let task = cx.update(|cx| {
            machine.request::<WorktreesCheckRemove>(
                WorktreesRemoveParams {
                    project_id,
                    path,
                    force: Some(force),
                    keep_sessions: None,
                    app: None,
                },
                cx,
            )
        });
        let RemovalCheck {
            removed,
            reason,
            detail,
        } = task.await.map_err(problem)?;
        refusal(removed, reason, detail)
    })
}

pub fn remove(
    machine: Machine,
    cwd: String,
    path: String,
    force: bool,
    keep_sessions: bool,
    cx: &App,
) -> Task<Result<WorktreeRemoval, String>> {
    cx.spawn(async move |cx| {
        let project_id = project_id(&machine, cwd.clone(), cx).await?;
        let task = cx.update(|cx| {
            machine.request::<WorktreesRemove>(
                WorktreesRemoveParams {
                    project_id,
                    path,
                    force: Some(force),
                    keep_sessions: Some(keep_sessions),
                    app: None,
                },
                cx,
            )
        });
        let removal = task.await.map_err(problem)?;
        refusal(removal.removed, removal.reason, removal.detail.clone())?;
        cx.update(|cx| super::resource::refresh(&machine, &cwd, false, cx));
        Ok(removal)
    })
}

async fn remove_reviewed(
    machine: &Machine,
    project_id: String,
    path: String,
    review: WorktreeRemovalReview,
    cx: &gpui::AsyncApp,
) -> Result<WorktreeRemoval, String> {
    let task = cx.update(|cx| {
        machine.request::<WorktreesRemoveReviewed>(
            WorktreesRemoveReviewedParams {
                project_id,
                path,
                review,
                app: None,
            },
            cx,
        )
    });
    let removal = task.await.map_err(|error| {
        if matches!(&error, CommandError::Server(error) if error.code == ErrorCode::NotFound && error.reason.as_deref() == Some("unknown_method")) {
            "Update Minicode on this machine to use reviewed worktree removal.".into()
        } else {
            problem(error)
        }
    })?;
    refusal(removal.removed, removal.reason, removal.detail.clone())?;
    Ok(removal)
}

pub fn delete_blocked(tree: &Worktree) -> Option<&'static str> {
    if tree.locked {
        Some("Unlock this worktree in Git first")
    } else if tree.branch.is_none() {
        Some("Create a branch before deleting this detached worktree")
    } else {
        None
    }
}

pub fn status_word(tree: &Worktree) -> &'static str {
    if tree.missing {
        "Missing folder"
    } else {
        match tree.dirty {
            None => "Status unavailable",
            Some(true) => "Uncommitted changes",
            Some(false) => "Clean",
        }
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

pub fn consequences(tree: &Worktree, delete_sessions: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let count = tree.session_ids.len();
    if count > 0 {
        let verb = if count == 1 { "is" } else { "are" };
        let fate = if delete_sessions {
            "permanently deleted.".to_owned()
        } else {
            "kept. Select a branch or worktree to continue them.".to_owned()
        };
        lines.push(format!(
            "{} using this worktree {verb} {fate}",
            plural(count, "session", "sessions")
        ));
    }
    match (tree.missing, tree.dirty) {
        (false, Some(true)) => {
            lines.push("All uncommitted and untracked changes here are discarded.".into())
        }
        (false, None) => lines
            .push("Changes could not be checked. Anything uncommitted here is discarded.".into()),
        (true, _) | (false, Some(false)) => {}
    }
    lines.push(match &tree.branch {
        Some(branch) => format!("The {branch} branch and its commits are kept."),
        None => "The branch is kept.".into(),
    });
    if let Some(unpushed) = tree.unpushed.filter(|count| *count > 0) {
        let verb = if unpushed == 1 {
            "commit is"
        } else {
            "commits are"
        };
        lines.push(format!(
            "{unpushed} {verb} not on a remote. They stay on the branch."
        ));
    }
    lines
}

pub fn delete_label(tree: &Worktree, delete_sessions: bool) -> String {
    let action = if tree.missing {
        "Remove worktree record"
    } else {
        "Delete worktree"
    };
    match (delete_sessions, tree.session_ids.len()) {
        (false, _) | (true, 0) => action.into(),
        (true, 1) => format!("{action} and session"),
        (true, _) => format!("{action} and sessions"),
    }
}

struct Deleting {
    tree: Worktree,
    delete_sessions: bool,
    busy: bool,
    error: Option<String>,
}

pub type PickProject = Rc<dyn Fn(&str, &mut App)>;
pub type SetProjects = Rc<dyn Fn(Vec<PickerProject>, &mut App)>;
pub type SetCwd = Rc<dyn Fn(String, &mut App)>;

pub struct WorktreePicker {
    pub view: AnyView,
    pub set_projects: SetProjects,
    pub set_cwd: SetCwd,
    pub display_label: Rc<dyn Fn(&App) -> String>,
}

pub struct WorktreesPage {
    machine: Machine,
    project: String,
    local: bool,
    data: Option<WorktreeList>,
    load_error: Option<String>,
    error: Option<String>,
    page: usize,
    bulk: Option<BulkRemoval>,
    bulk_result: Option<BulkResult>,
    running_sessions: HashSet<String>,
    known_sessions: HashSet<String>,
    session_feed: Option<Task<()>>,
    deleting: Option<Deleting>,
    creating: Option<(Entity<CreateWorktree>, Subscription)>,
    picker: WorktreePicker,
    project_sources: std::collections::HashMap<String, (Machine, String)>,
    available_machines: Vec<Machine>,
    project_error: Option<String>,
    focus: minicode_ui::modal::ModalFocus,
    _load: Option<super::resource::Binding<WorktreeList>>,
    _projects: Option<Task<()>>,
    _connection: Subscription,
}

impl WorktreesPage {
    pub fn new(
        machine: Machine,
        project: String,
        local: bool,
        make_picker: impl FnOnce(String, PickProject, &mut App) -> WorktreePicker,
        cx: &mut Context<Self>,
    ) -> Self {
        let project = first_project(&project, &[]);
        let weak = cx.weak_entity();
        let on_select: PickProject = Rc::new(move |path, cx| {
            let _ = weak.update(cx, |page, cx| page.pick_project(path, cx));
        });
        let picker = make_picker(project_key(&machine, &project), on_select, cx);
        let connection = cx.observe(&machine.machines, |page: &mut Self, _, cx| {
            cx.notify();
            page.follow_running_sessions(cx);
        });
        let mut page = Self {
            machine,
            project,
            local,
            data: None,
            load_error: None,
            error: None,
            page: 0,
            bulk: None,
            bulk_result: None,
            running_sessions: HashSet::new(),
            known_sessions: HashSet::new(),
            session_feed: None,
            deleting: None,
            creating: None,
            picker,
            project_sources: Default::default(),
            available_machines: Vec::new(),
            project_error: None,
            focus: minicode_ui::modal::ModalFocus::new(cx),
            _load: None,
            _projects: None,
            _connection: connection,
        };
        page.set_machines(vec![page.machine.clone()], cx);
        page.refresh(cx);
        page
    }

    pub fn set_machines(&mut self, machines: Vec<Machine>, cx: &mut Context<Self>) {
        self.available_machines.clone_from(&machines);
        let reads = machines
            .into_iter()
            .map(|machine| {
                let read = machine.request::<ProjectsList>(ProjectsListParams { app: None }, cx);
                (machine, read)
            })
            .collect::<Vec<_>>();
        self._projects = Some(cx.spawn(async move |page, cx| {
            let mut choices = Vec::new();
            let mut sources = std::collections::HashMap::new();
            let mut errors = Vec::new();
            for (machine, read) in reads {
                match read.await {
                    Ok(projects) => {
                        for project in projects {
                            let key = project_key(&machine, &project.cwd);
                            sources.insert(key.clone(), (machine.clone(), project.cwd.clone()));
                            let mut choice = PickerProject::of_host(&project);
                            choice.path = key;
                            choice.listed = !project.unlisted;
                            choices.push(choice);
                        }
                    }
                    Err(error) => errors.push(format!(
                        "Could not list projects on {}: {error}",
                        machine.id
                    )),
                }
            }
            let _ = page.update(cx, |page, cx| {
                page.project_sources = sources;
                (page.picker.set_projects)(choices.clone(), cx);
                if page.project.is_empty()
                    && let Some(first) = choices.iter().find(|choice| choice.listed)
                {
                    page.pick_project(&first.path, cx);
                }
                page.project_error = (!errors.is_empty()).then(|| errors.join("\n"));
                cx.notify();
            });
        }));
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn project_sources(&self) -> &std::collections::HashMap<String, (Machine, String)> {
        &self.project_sources
    }

    fn pick_project(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.removal_busy() {
            return;
        }
        if let Some((machine, cwd)) = self.project_sources.get(path).cloned() {
            self.machine = machine;
            self.local = self.machine.id == minicode_connection::machines::MachineId::local();
            self.select_project(cwd, cx);
        }
    }

    pub fn project(&self) -> &str {
        &self.project
    }

    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    pub fn select_project(&mut self, path: String, cx: &mut Context<Self>) {
        if self.removal_busy() {
            return;
        }
        (self.picker.set_cwd)(project_key(&self.machine, &path), cx);
        self.project = path;
        self.page = 0;
        self.bulk = None;
        self.bulk_result = None;
        self.running_sessions.clear();
        self.known_sessions.clear();
        self.session_feed = None;
        self.error = None;
        self.deleting = None;
        self.creating = None;
        self.data = None;
        self.load_error = None;
        self.refresh(cx);
    }

    pub fn data(&self) -> Option<&WorktreeList> {
        self.data.as_ref()
    }

    pub fn delete_error(&self) -> Option<&str> {
        self.deleting.as_ref()?.error.as_deref()
    }

    pub fn deleting(&self) -> Option<&Worktree> {
        self.deleting.as_ref().map(|deleting| &deleting.tree)
    }

    fn offline(&self, cx: &App) -> bool {
        !matches!(
            self.machine.status(cx),
            Some(MachineStatus::Open { .. } | MachineStatus::Connecting)
        )
    }

    fn can_manage(&self, cx: &App) -> bool {
        self.load_error.is_none()
            && matches!(self.machine.status(cx), Some(MachineStatus::Open { .. }))
    }

    fn has_dialog(&self) -> bool {
        self.bulk.is_some() || self.deleting.is_some() || self.creating.is_some()
    }

    fn removal_busy(&self) -> bool {
        self.bulk.as_ref().is_some_and(|bulk| bulk.busy)
            || self.deleting.as_ref().is_some_and(|delete| delete.busy)
    }

    fn apply_snapshot(
        &mut self,
        snapshot: &super::resource::Snapshot<WorktreeList>,
        cx: &mut Context<Self>,
    ) {
        self.data = snapshot.data.clone();
        self.load_error = snapshot.error.clone();
        let total = self.data.as_ref().map_or(0, |data| {
            data.worktrees.iter().filter(|tree| !tree.is_main).count()
        });
        self.page = self.page.min(page_count(total, WORKTREES_PER_PAGE) - 1);
        self.follow_running_sessions(cx);
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.project.is_empty() {
            self._load = None;
            cx.notify();
            return;
        }
        let source = resource(&self.machine, &self.project, cx);
        let snapshot = source.read(cx).snapshot.clone();
        self.apply_snapshot(&snapshot, cx);
        super::resource::follow(&mut self._load, source, Self::apply_snapshot, cx);
    }

    pub fn create_dialog(&self) -> Option<Entity<CreateWorktree>> {
        self.creating.as_ref().map(|(dialog, _)| dialog.clone())
    }

    pub fn start_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_manage(cx) || self.has_dialog() {
            return;
        }
        let Some(data) = &self.data else {
            return;
        };
        let (machine, project, root) = (
            self.machine.clone(),
            self.project.clone(),
            data.default_root.clone(),
        );
        let dialog =
            cx.new(|cx| CreateWorktree::new(machine, project.clone(), project, root, window, cx));
        let events = cx.subscribe(&dialog, |page, _, event: &CreateWorktreeEvent, cx| {
            page.creating = None;
            if let CreateWorktreeEvent::Created(_) = event {
                page.refresh(cx);
            }
            cx.notify();
        });
        self.creating = Some((dialog, events));
        cx.notify();
    }

    pub fn start_delete(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.can_manage(cx) || self.has_dialog() {
            return;
        }
        let Some(tree) = self
            .data
            .as_ref()
            .and_then(|data| data.worktrees.iter().find(|tree| tree.path == path))
            .cloned()
        else {
            return;
        };
        if tree.is_main || self.session_running(&tree) || delete_blocked(&tree).is_some() {
            return;
        }
        self.error = None;
        self.bulk_result = None;
        self.deleting = Some(Deleting {
            tree,
            delete_sessions: false,
            busy: false,
            error: None,
        });
        cx.notify();
    }

    pub fn set_delete_sessions(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(deleting) = &mut self.deleting {
            deleting.delete_sessions = on;
            cx.notify();
        }
    }

    pub fn cancel_delete(&mut self, cx: &mut Context<Self>) {
        if self
            .deleting
            .as_ref()
            .is_some_and(|deleting| !deleting.busy)
        {
            self.deleting = None;
            cx.notify();
        }
    }

    fn render_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let deleting = self.deleting.as_ref()?;
        let tree = &deleting.tree;
        let entity = cx.entity().downgrade();
        let dismiss = {
            let entity = entity.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = entity.update(cx, |page, cx| page.cancel_delete(cx));
            }
        };
        let modal = Modal {
            id: "delete-worktree".into(),
            scrim: theme.scrim,
            ease: minicode_theme::MOTION.ease,
            motion: Motion::Lift,
            blur: None,
            phase: Phase::Entering,
            opening: 0,
        };
        let count = if tree.missing {
            0
        } else {
            tree.session_ids.len()
        };
        let lines = consequences(tree, deleting.delete_sessions);
        let cancel = Button::ghost("delete-worktree-cancel", "Cancel")
            .disabled(deleting.busy)
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.cancel_delete(cx)));
        let confirm = Button::primary(
            "delete-worktree-confirm",
            delete_label(tree, deleting.delete_sessions),
        )
        .danger(true)
        .disabled(!self.can_manage(cx))
        .loading(deleting.busy)
        .on_click(cx.listener(|page, _: &ClickEvent, _, cx| page.confirm_delete(cx)));
        let content = StepDialog::new(
            "delete-worktree",
            if tree.missing { MISSING_TITLE } else { DELETE_TITLE },
            Vec::new(),
            0,
            DialogLook::minicode(theme, 1.),
            modal,
            &self.focus,
            dismiss,
        )
        .back(cancel)
        .next(confirm)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(14.))
                .text_step(PX_13)
                .line_height(px(19.5))
                .child(
                    div().text_color(theme.text_secondary).child(if tree.missing {
                        "The working folder is already missing. Minicode will remove its worktree record."
                    } else {
                        "This permanently deletes the working copy and everything inside it."
                    }),
                )
                .child(
                    div()
                        .rounded(RADIUS_DESKTOP.md)
                        .border_1()
                        .border_color(theme.stroke_control)
                        .bg(theme.fill_subtle)
                        .p(px(12.))
                        .child(
                            div()
                                .flex()
                                .gap(px(10.))
                                .text_step(PX_12)
                                .text_color(theme.text_tertiary)
                                .child(Icon::new(HugeIcon::Folder, px(14.), theme.text_faint))
                                .child(
                                    div()
                                        .font_family(minicode_ui::font::mono_family(cx))
                                        .child(tree.path.clone()),
                                ),
                        )
                        .child(
                            div()
                                .mt(px(10.))
                                .pt(px(10.))
                                .border_t_1()
                                .border_color(theme.stroke_separator)
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .text_step(PX_12_5)
                                .text_color(theme.text_secondary)
                                .children(lines),
                        ),
                )
                .when(count > 0, |body| {
                    let on = deleting.delete_sessions;
                    let entity = entity.clone();
                    body.child(
                        div()
                            .rounded(RADIUS_DESKTOP.md)
                            .border_1()
                            .border_color(theme.stroke_control)
                            .p(px(12.))
                            .text_step(PX_12_5)
                            .text_color(theme.text_secondary)
                            .child(
                                Toggle::new(
                                    "delete-worktree-sessions",
                                    "Also delete associated sessions",
                                    on,
                                    ToggleLook::minicode(theme),
                                )
                                .disabled(deleting.busy)
                                .on_change(move |next, _, cx| {
                                    let _ = entity
                                        .update(cx, |page, cx| page.set_delete_sessions(next, cx));
                                }),
                            ),
                    )
                })
                .children(deleting.error.clone().map(|error| {
                    div()
                        .text_step(PX_12_5)
                        .text_color(theme.failed)
                        .child(error)
                })),
        );
        Some(content.into_any_element())
    }
}

impl Render for WorktreesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let worktrees = self
            .data
            .iter()
            .flat_map(|data| &data.worktrees)
            .filter(|tree| !tree.is_main)
            .collect::<Vec<_>>();
        let count = worktrees.len();
        let look = SettingsLook::minicode(&theme);
        let manage = self.can_manage(cx);
        let can_remove = manage && worktrees.iter().any(|tree| self.bulk_eligible(tree));
        let start_create =
            cx.listener(|page, _: &ClickEvent, window, cx| page.start_create(window, cx));
        let refresh = cx.listener(|page, _: &ClickEvent, _, cx| {
            if page.project.is_empty() || page.project_error.is_some() {
                page.set_machines(page.available_machines.clone(), cx);
            }
            page.refresh(cx);
        });
        let actions = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_none().child(self.picker.view.clone()))
            .child(
                Button::secondary("worktrees-create", "Create worktree")
                    .icon(HugeIcon::Plus)
                    .disabled(!manage || self.data.is_none())
                    .on_click(start_create),
            )
            .child(
                Button::secondary("worktrees-refresh", "Refresh")
                    .name("Refresh worktrees")
                    .tooltip(refresh_title(self.load_error.as_deref()))
                    .disabled(self.offline(cx))
                    .on_click(refresh),
            );
        let actions = actions.when(count > 0 && manage, |actions| {
            actions.child(
                Button::secondary("worktrees-remove-all", "Remove all…")
                    .icon(HugeIcon::Trash2)
                    .danger(true)
                    .disabled(!can_remove)
                    .tooltip(if can_remove {
                        "Remove eligible worktrees from this project"
                    } else {
                        "No worktrees are eligible for bulk removal"
                    })
                    .on_click(cx.listener(|page, _, _, cx| page.start_bulk(cx))),
            )
        });
        let mut group = SettingsGroup::new(look)
            .title(SECTION_TITLE)
            .action(actions);
        if let Some(outcome) = self.render_bulk_result(&theme) {
            group = group.child(outcome);
        }
        group = if self.offline(cx) {
            group.child(failure(OFFLINE, &theme))
        } else if self.project.is_empty() {
            group.empty(NO_PROJECT)
        } else if let Some(error) = &self.load_error {
            group.child(failure(error, &theme))
        } else if self.data.is_none() {
            group.empty("Loading worktrees…")
        } else if worktrees.is_empty() {
            group.empty(NO_WORKTREES)
        } else {
            let shown = page_rows(self.page, WORKTREES_PER_PAGE, count);
            let owner = cx.weak_entity();
            for tree in &worktrees[shown] {
                group = group.list_row(self.render_row(tree, &theme, cx));
            }
            group.child(
                Pagination::new(
                    "worktrees-pages",
                    self.page,
                    WORKTREES_PER_PAGE,
                    count,
                    look,
                )
                .on_page(move |page, _, cx| {
                    let _ = owner.update(cx, |worktrees, cx| {
                        worktrees.page = page;
                        cx.notify();
                    });
                }),
            )
        };
        let dialog = self.render_dialog(&theme, cx);
        let create = self.create_dialog();
        let bulk = self.render_bulk(&theme, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(group)
            .children(
                self.error
                    .as_ref()
                    .or(self.project_error.as_ref())
                    .cloned()
                    .map(|error| div().text_step(PX_12).text_color(theme.failed).child(error)),
            )
            .children(dialog)
            .children(create)
            .children(bulk)
    }
}

fn failure(error: &str, theme: &Theme) -> impl IntoElement {
    div()
        .px(px(16.))
        .py(px(14.))
        .text_step(PX_12)
        .text_color(theme.needs)
        .id("worktrees-load-problem")
        .named(gpui::Role::Status, error.to_owned())
        .child(error.to_owned())
}

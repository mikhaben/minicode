use gpui::{
    AnyElement, App, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Role,
    Styled, Subscription, Task, div, prelude::*, px,
};
use minicode_connection::minicode_protocol::sessions::{
    HostSession, SessionSelectWorktreeParams, SessionsSelectWorktree,
};
use minicode_connection::minicode_protocol::worktrees::Worktree;
use minicode_theme::{RADIUS_DESKTOP, Theme};

use super::{Composer, ComposerEvent};
use crate::project_picker::PickerProject;
use crate::session_review::work_cwd;
use minicode_app_core::problem::problem;
use minicode_source_control::worktree_picker::{WorktreePicker, WorktreePickerEvent};
use minicode_ui::a11y::Named;
use minicode_ui::glass_pill::floating_glass;
use minicode_ui::popover::frost_border;
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};

pub const WORKSPACE_BUBBLE: &str = "composer-workspace-bubble";
pub(super) const BUBBLE_HEIGHT: f32 = 28.;
const BUBBLE_GAP: f32 = 2.;
pub(super) const BUBBLE_PAD: f32 = 2.;
pub(super) const BUBBLE_TEXT: TextStep = PX_12;

pub(super) fn bubble_glass<E: Styled + ParentElement>(bubble: E, theme: &Theme, cx: &App) -> E {
    let radius = RADIUS_DESKTOP.pill;
    bubble
        .relative()
        .rounded(radius)
        .child(floating_glass(theme.surface_raise, radius))
        .child(frost_border(radius, cx))
}

pub(super) struct WorkspaceBar {
    session_id: String,
    cwd: String,
    execution_cwd: String,
    enabled: bool,
    working_copy: Option<(Entity<WorktreePicker>, Subscription)>,
}

impl Composer {
    pub(crate) fn workspace_preparation(
        &self,
    ) -> crate::quick_composer::workspace::WorkspacePreparation {
        self.workspace_preparation.clone()
    }

    pub(crate) fn check_worktrees_with(
        &mut self,
        check: crate::quick_composer::workspace::WorktreeCheck,
    ) {
        self.worktree_check = Some(check);
    }

    pub(super) fn followed_workspace(&self) -> Option<(String, String, String, bool, bool)> {
        self.workspace.as_ref().map(|bar| {
            (
                bar.session_id.clone(),
                bar.cwd.clone(),
                bar.execution_cwd.clone(),
                bar.enabled,
                bar.working_copy.is_some(),
            )
        })
    }

    pub(super) fn follow_workspace(&mut self, host: &HostSession, cx: &mut Context<Self>) {
        let session = &host.session;
        let blank = !session.busy
            && !session.blocks.iter().any(|block| {
                matches!(
                    block.as_ref(),
                    minicode_connection::minicode_protocol::sessions::Block::User(_)
                )
            });
        if session.parent_session_id.is_none()
            && session.inbox_ask.is_none()
            && !session.worktree_removed
            && session.worktree_cwd.is_none()
            && (blank || (session.workspace_mode.is_some() && !session.busy))
        {
            self.follow_pending_workspace(host, cx);
            return;
        }
        let cwd = session.cwd.clone();
        let execution_cwd = work_cwd(host).to_owned();
        let removed = session.worktree_removed;
        self.draft_workspace = None;
        let bar = self.workspace.get_or_insert_with(|| WorkspaceBar {
            session_id: session.id.clone(),
            cwd: cwd.clone(),
            execution_cwd: execution_cwd.clone(),
            enabled: true,
            working_copy: None,
        });
        bar.session_id = session.id.clone();
        bar.cwd = cwd.clone();
        bar.execution_cwd = execution_cwd.clone();
        match (&bar.working_copy, removed) {
            (Some((picker, _)), true) => picker.update(cx, |picker, cx| {
                picker.set_paths(cwd, execution_cwd, true, cx)
            }),
            (None, true) => {
                let machine = self.machine.clone();
                let picker = cx.new(|cx| {
                    let mut picker = WorktreePicker::new(machine, cwd, execution_cwd, true, cx);
                    picker.offer_manage(true, cx);
                    picker
                });
                let events = cx.subscribe(&picker, |composer, _, event, cx| match event {
                    WorktreePickerEvent::Select(tree) => composer.select_worktree(tree, cx),
                    WorktreePickerEvent::BranchChanged => cx.emit(ComposerEvent::GitChanged),
                    WorktreePickerEvent::Manage => cx.emit(ComposerEvent::OpenWorktreeSettings),
                    WorktreePickerEvent::Closed => {
                        composer.focus_soon(composer.field.focus_handle(cx), cx);
                        cx.notify();
                    }
                });
                bar.working_copy = Some((picker, events));
            }
            (Some(_), false) => bar.working_copy = None,
            (None, false) => {}
        }
        self.sync_workspace_enabled(cx);
    }

    pub(super) fn sync_workspace_enabled(&mut self, cx: &mut Context<Self>) {
        let enabled = !self.busy && !self.locked();
        self.sync_draft_workspace_enabled(enabled, cx);
        let Some(bar) = &mut self.workspace else {
            return;
        };
        if bar.enabled == enabled {
            return;
        }
        bar.enabled = enabled;
        if let Some((picker, _)) = &bar.working_copy {
            picker.update(cx, |picker, cx| picker.set_enabled(enabled, cx));
        }
    }

    pub(crate) fn select_worktree(&mut self, tree: &Worktree, cx: &mut Context<Self>) {
        let Some(bar) = &self.workspace else {
            return;
        };
        let session_id = bar.session_id.clone();
        self.select_saved_worktree(session_id, tree, cx).detach();
    }

    fn finished_worktree_selection(&mut self, result: &Result<(), String>, cx: &mut Context<Self>) {
        self.switching_worktree = None;
        if let Some(bar) = &self.workspace {
            if let Some((picker, _)) = &bar.working_copy {
                picker.update(cx, |picker, cx| {
                    picker.selection_finished(result.clone(), cx)
                });
            }
            if let Err(error) = result {
                self.file_notice = Some(error.clone());
            }
        }
        self.sync_lock(cx);
        if result.is_ok() {
            cx.emit(ComposerEvent::GitChanged);
            self.focus_soon(self.field.focus_handle(cx), cx);
        }
    }

    pub(super) fn select_saved_worktree(
        &mut self,
        session_id: String,
        tree: &Worktree,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        if self.switching_worktree.is_some() {
            return Task::ready(Err("A working copy change is already pending".into()));
        }
        if let Err(error) = crate::quick_composer::workspace::check_worktree(
            &self.machine,
            self.worktree_check.as_ref(),
            &tree.path,
            cx,
        ) {
            self.finished_worktree_selection(&Err(error.clone()), cx);
            return Task::ready(Err(error));
        }
        let request = self.machine.request::<SessionsSelectWorktree>(
            SessionSelectWorktreeParams {
                session_id,
                worktree_path: Some(tree.path.clone()),
                mode: None,
                base: None,
                auto_worktree_branch: None,
                app: None,
            },
            cx,
        );
        let (finished, answer) = futures::channel::oneshot::channel();
        self.file_notice = None;
        self.switching_worktree = Some(cx.spawn(async move |composer, cx| {
            let result = request.await.map(drop).map_err(problem);
            let _ = composer.update(cx, |composer, cx| {
                composer.finished_worktree_selection(&result, cx);
                let _ = finished.send(result);
            });
        }));
        self.sync_lock(cx);
        cx.background_spawn(async move {
            answer
                .await
                .unwrap_or_else(|_| Err("The conversation was closed".into()))
        })
    }

    pub fn set_project(&mut self, project: Option<PickerProject>, cx: &mut Context<Self>) {
        if self.project != project {
            self.project = project;
            cx.notify();
        }
    }

    pub fn project(&self) -> Option<&PickerProject> {
        self.project.as_ref()
    }

    pub fn set_project_picker(
        &mut self,
        picker: Option<Entity<crate::project_picker::ProjectPicker>>,
        cx: &mut Context<Self>,
    ) {
        self.project_picker = picker;
        cx.notify();
    }

    pub(super) fn render_removed_worktree(&self) -> Option<AnyElement> {
        let (picker, _) = self.workspace.as_ref()?.working_copy.as_ref()?;
        Some(picker.clone().into_any_element())
    }

    pub(super) fn render_bubble(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.holding() {
            return None;
        }
        let draft = self.render_draft_workspace(cx)?;
        let segments: Vec<AnyElement> = self
            .render_machine_chip(theme, cx)
            .into_iter()
            .chain(
                self.project_picker
                    .iter()
                    .map(|picker| picker.clone().into_any_element()),
            )
            .chain(
                draft
                    .into_iter()
                    .map(|segment| div().flex_none().child(segment).into_any_element()),
            )
            .collect();
        Some(
            div()
                .id(WORKSPACE_BUBBLE)
                .debug_selector(|| WORKSPACE_BUBBLE.to_owned())
                .flex()
                .flex_none()
                .max_w_full()
                .min_w_0()
                .items_center()
                .h(px(BUBBLE_HEIGHT))
                .gap(px(BUBBLE_GAP))
                .px(px(BUBBLE_PAD))
                .map(|bubble| bubble_glass(bubble, theme, cx))
                .text_step(BUBBLE_TEXT)
                .text_color(theme.text_tertiary)
                .named(Role::Group, "Workspace")
                .children(segments)
                .into_any_element(),
        )
    }
}

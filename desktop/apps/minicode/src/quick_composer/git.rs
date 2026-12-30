use std::time::{Duration, Instant};

use gpui::{App, Bounds, Context, Pixels, Window, WindowHandle};
use minicode_connection::minicode_protocol::git::{GitBranchesMethod, GitCwdParams};
use minicode_connection::minicode_protocol::sessions::WorkspaceMode;

use super::QuickComposer;
use super::git_popup::{self, QuickGit, QuickGitEvent};
use super::panel;
use super::workspace::{GitKind, QuickWorkspace};
use crate::scope::host_path;
use minicode_source_control::workspace_picker::effective_base;

const REOPEN_GUARD: Duration = Duration::from_millis(300);

pub struct GitPopup {
    pub kind: GitKind,
    pub window: WindowHandle<QuickGit>,
    _events: gpui::Subscription,
}

fn remove(window: WindowHandle<QuickGit>, cx: &mut App) {
    cx.defer(move |cx| {
        let _closed = window.update(cx, |_, window, _| window.remove_window());
    });
}

impl QuickComposer {
    pub fn workspace(&self) -> &QuickWorkspace {
        &self.workspace
    }

    pub fn git_window(&self) -> Option<WindowHandle<QuickGit>> {
        self.git.as_ref().map(|git| git.window)
    }

    pub fn git_open(&self) -> Option<GitKind> {
        self.git.as_ref().map(|git| git.kind)
    }

    pub(super) fn raw_cwd(&self) -> Option<String> {
        self.cwd.as_deref().map(|cwd| host_path(cwd).1)
    }

    pub fn git_enabled(&self) -> bool {
        self.picker.is_none()
            && self
                .branches
                .as_ref()
                .is_some_and(|branches| branches.current.is_some())
    }

    pub(super) fn sync_workspace(&mut self, cx: &mut Context<Self>) {
        if self.workspace_cwd != self.cwd {
            self.workspace = QuickWorkspace::default();
            self.workspace_cwd = self.cwd.clone();
            self.close_git(cx);
        }
        self.load_branches(cx);
    }

    pub(super) fn load_branches(&mut self, cx: &mut Context<Self>) {
        self.branches = None;
        self.branches_settled = false;
        let (Some(project), Some(cwd)) = (self.project().cloned(), self.raw_cwd()) else {
            self.branches_settled = true;
            self._branches = None;
            return;
        };
        let Some(machine) = (self.host.machine)(project.env.as_deref(), cx) else {
            self.branches_settled = true;
            return;
        };
        let request = machine.request::<GitBranchesMethod>(
            GitCwdParams {
                cwd: self.workspace.checkout(&cwd).to_owned(),
            },
            cx,
        );
        self._branches = Some(cx.spawn(async move |quick, cx| {
            let result = request.await;
            let _gone = quick.update(cx, |quick, cx| {
                quick.branches = result.ok();
                quick.branches_settled = true;
                cx.notify();
            });
        }));
    }

    pub fn toggle_git(&mut self, kind: GitKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.git_open() == Some(kind) {
            self.finish_git(None, true, cx);
            return;
        }
        if self
            .git_blurred
            .take()
            .is_some_and(|(blurred, at)| blurred == kind && at.elapsed() < REOPEN_GUARD)
        {
            return;
        }
        self.close_git(cx);
        let anchor = match kind {
            GitKind::Workspace => self.mode_anchor.bounds(),
            GitKind::Base | GitKind::Branch => self.git_anchor.bounds(),
        };
        let (Some(anchor), Some(project), Some(cwd)) =
            (anchor, self.project().cloned(), self.raw_cwd())
        else {
            return;
        };
        let Some(machine) = (self.host.machine)(project.env.as_deref(), cx) else {
            self.error = Some("This project's machine is not connected".to_owned());
            cx.notify();
            return;
        };
        let panel_bounds = window.bounds();
        let screen = window
            .display(cx)
            .map_or(panel_bounds, |display| display.visible_bounds());
        let bounds: Bounds<Pixels> =
            git_popup::popup_bounds(panel_bounds, anchor, screen, git_popup::initial_height());
        let mut choice = self.workspace.clone();
        if choice.mode == WorkspaceMode::Worktree {
            choice.base = Some(self.base_label());
        }
        match git_popup::open(kind, machine, cwd, choice, bounds, cx) {
            Ok(handle) => {
                let events = handle.update(cx, |_, _, cx| cx.entity()).map(|popup| {
                    cx.subscribe(&popup, |quick, _, event: &QuickGitEvent, cx| match event {
                        QuickGitEvent::Finished(choice) => {
                            quick.finish_git(choice.clone(), true, cx);
                        }
                        QuickGitEvent::Blurred => {
                            if let Some(kind) = quick.git_open() {
                                quick.git_blurred = Some((kind, Instant::now()));
                            }
                            quick.finish_git(None, false, cx);
                        }
                    })
                });
                match events {
                    Ok(events) => {
                        self.git = Some(GitPopup {
                            kind,
                            window: handle,
                            _events: events,
                        });
                    }
                    Err(error) => self.error = Some(error.to_string()),
                }
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }

    pub(super) fn base_label(&self) -> String {
        effective_base(self.workspace.base.as_deref(), self.branches.as_ref())
    }

    fn finish_git(
        &mut self,
        choice: Option<QuickWorkspace>,
        restore: bool,
        cx: &mut Context<Self>,
    ) {
        self.close_git(cx);
        if let Some(choice) = choice {
            if let Some(tree) = &choice.tree {
                let path = crate::scope::Scope {
                    env: self.project().and_then(|project| project.env.clone()),
                }
                .path(&crate::scope::host_path(&tree.path).1);
                if let Err(error) = (self.host.worktree_check)(&path, cx) {
                    self.error = Some(error);
                    cx.notify();
                    return;
                }
            }
            self.workspace = choice;
        }
        self.load_branches(cx);
        if restore {
            panel::focus_panel(cx);
        }
        cx.notify();
    }

    pub(super) fn close_git(&mut self, cx: &mut Context<Self>) {
        if let Some(git) = self.git.take() {
            remove(git.window, cx);
            cx.notify();
        }
    }
}

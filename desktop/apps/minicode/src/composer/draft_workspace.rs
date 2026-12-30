use gpui::{
    AnyElement, App, AppContext, Context, Entity, Focusable, IntoElement, Subscription, Task,
};
use minicode_connection::minicode_protocol::sessions::{
    HostSession, SessionSelectWorktreeParams, SessionsSelectWorktree, WorkspaceMode,
};

use super::{Composer, ComposerEvent};
use crate::quick_composer::workspace::QuickWorkspace;
use minicode_source_control::branch_picker::{BranchPicker, BranchPickerEvent};
use minicode_source_control::workspace_picker::{
    SelectWorktree, WorkspacePicker, WorkspacePickerEvent,
};

pub(super) struct DraftWorkspace {
    cwd: String,
    picker: Entity<WorkspacePicker>,
    branch: Entity<BranchPicker>,
    _events: [Subscription; 2],
    session: Option<(String, WorkspaceMode, Option<String>)>,
    changing: Option<Task<()>>,
}

impl DraftWorkspace {
    pub(super) fn changing(&self) -> bool {
        self.changing.is_some()
    }
}

impl Composer {
    pub(super) fn follow_draft_workspace(&mut self, cwd: String, cx: &mut Context<Self>) {
        self.workspace = None;
        if let Some(bar) = &mut self.draft_workspace {
            bar.session = None;
            if bar.cwd != cwd {
                bar.cwd = cwd.clone();
                bar.picker.update(cx, |picker, cx| {
                    picker.set_choice(WorkspaceMode::Current, None, cx);
                    picker.set_cwd(cwd.clone(), cx);
                });
                bar.branch.update(cx, |picker, cx| picker.set_cwd(cwd, cx));
                cx.notify();
            }
            return;
        }
        let machine = self.machine.clone();
        let select = self.draft_select.clone();
        let picker = cx.new(|cx| {
            let mut picker = WorkspacePicker::new(
                machine.clone(),
                cwd.clone(),
                WorkspaceMode::Current,
                None,
                cx,
            );
            picker.offer_settings();
            picker.use_bubble_segment();
            if let Some(select) = select {
                picker.select_worktrees_with(select);
            }
            picker
        });
        let branch = cx.new(|cx| {
            let mut picker = BranchPicker::new(machine, cwd.clone(), cx);
            picker.use_bubble_segment();
            picker
        });
        let picked = cx.subscribe(&picker, |composer, _, event, cx| match event {
            WorkspacePickerEvent::OpenSettings => cx.emit(ComposerEvent::OpenWorktreeSettings),
            WorkspacePickerEvent::ModeChanged { .. } | WorkspacePickerEvent::BaseChanged(_) => {
                composer.persist_workspace_choice(cx)
            }
            WorkspacePickerEvent::Closed => {
                composer.focus_soon(composer.field.focus_handle(cx), cx);
                cx.notify();
            }
            WorkspacePickerEvent::OpenChanged(_) => cx.notify(),
        });
        let branched = cx.subscribe(&branch, |_, _, event, cx| match event {
            BranchPickerEvent::Changed => cx.emit(ComposerEvent::GitChanged),
            BranchPickerEvent::Closed | BranchPickerEvent::OpenChanged(_) => cx.notify(),
        });
        self.draft_workspace = Some(DraftWorkspace {
            cwd,
            picker,
            branch,
            _events: [picked, branched],
            session: None,
            changing: None,
        });
        self.sync_workspace_enabled(cx);
        cx.notify();
    }

    pub(super) fn follow_pending_workspace(&mut self, host: &HostSession, cx: &mut Context<Self>) {
        self.follow_draft_workspace(host.session.cwd.clone(), cx);
        let mode = host
            .session
            .workspace_mode
            .unwrap_or(WorkspaceMode::Current);
        let base = host.session.worktree_base.clone();
        let composer = cx.weak_entity();
        let session_id = host.session.id.clone();
        if let Some(bar) = &mut self.draft_workspace {
            bar.session = Some((host.session.id.clone(), mode, base.clone()));
            bar.picker.update(cx, |picker, cx| {
                picker.set_choice(mode, base, cx);
                picker.select_worktrees_with(std::rc::Rc::new(move |tree, cx| {
                    composer
                        .update(cx, |composer, cx| {
                            composer.select_saved_worktree(session_id.clone(), &tree, cx)
                        })
                        .unwrap_or_else(|_| Task::ready(Err("The conversation was closed".into())))
                }));
            });
        }
    }

    fn persist_workspace_choice(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.draft_workspace else {
            return;
        };
        let Some((session_id, previous_mode, previous_base)) = bar.session.clone() else {
            cx.notify();
            return;
        };
        let picker = bar.picker.read(cx);
        let request = self.machine.request::<SessionsSelectWorktree>(
            SessionSelectWorktreeParams {
                session_id,
                worktree_path: None,
                mode: Some(picker.mode()),
                base: (picker.mode() == WorkspaceMode::Worktree).then(|| picker.base()),
                auto_worktree_branch: None,
                app: None,
            },
            cx,
        );
        bar.changing = Some(cx.spawn(async move |composer, cx| {
            let result = request.await;
            let _ = composer.update(cx, |composer, cx| {
                if let Some(bar) = &mut composer.draft_workspace {
                    bar.changing = None;
                    if result.is_err() {
                        bar.picker.update(cx, |picker, cx| {
                            picker.set_choice(previous_mode, previous_base, cx)
                        });
                    }
                }
                if let Err(error) = result {
                    composer.file_notice = Some(format!("Changing workspace failed: {error}"));
                }
                composer.sync_lock(cx);
            });
        }));
        self.sync_lock(cx);
    }

    pub fn select_draft_worktrees_with(&mut self, select: SelectWorktree) {
        self.draft_select = Some(select);
    }

    pub fn restore_new_worktree(&mut self, cx: &mut Context<Self>) {
        if let Some(bar) = &self.draft_workspace {
            bar.picker.update(cx, |picker, cx| {
                picker.set_choice(WorkspaceMode::Worktree, None, cx)
            });
            cx.notify();
        }
    }

    pub(crate) fn replace_draft(
        &mut self,
        draft: Option<crate::drafts::Draft>,
        cx: &mut Context<Self>,
    ) {
        self.clear(cx);
        self.editing = draft.as_ref().is_some_and(|draft| draft.editing);
        self.workspace_preparation = draft
            .as_ref()
            .map(|draft| draft.workspace_preparation.clone())
            .unwrap_or_default();
        let (mcp_tags, automations, folder_placed) = match &draft {
            Some(draft) => (
                draft.mcp_tags.clone(),
                draft.automations.clone(),
                draft.folder_placed,
            ),
            None => (Vec::new(), Vec::new(), false),
        };
        self.menus.update(cx, |menus, _| {
            menus.restore_mcp_tags(mcp_tags);
            menus.restore_automation_picks(automations);
            menus.restore_folder_placed(folder_placed);
        });
        if let Some(draft) = draft {
            self.files = draft.files;
            self.highlighted = None;
            self.field.update(cx, |field, cx| {
                field.set_text(draft.text, cx);
                field.select(draft.selection, cx);
            });
        }
        self.count_folder_items(cx);
        cx.notify();
    }

    pub(crate) fn restore_workspace_choice(
        &mut self,
        choice: QuickWorkspace,
        cx: &mut Context<Self>,
    ) {
        if let Some(bar) = &self.draft_workspace {
            bar.picker.update(cx, |picker, cx| {
                picker.set_choice(choice.mode, choice.base, cx)
            });
        }
    }

    pub fn draft_workspace(&self, cx: &App) -> Option<QuickWorkspace> {
        let bar = self.draft_workspace.as_ref()?;
        let picker = bar.picker.read(cx);
        let mode = picker.mode();
        Some(QuickWorkspace {
            mode,
            base: (mode == WorkspaceMode::Worktree).then(|| picker.base()),
            tree: None,
        })
    }

    pub fn toggle_draft_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = &self.draft_workspace else {
            return;
        };
        if self.busy || self.locked() {
            return;
        }
        bar.picker.update(cx, |picker, cx| {
            let next = match picker.mode() {
                WorkspaceMode::Worktree => WorkspaceMode::Current,
                WorkspaceMode::Current | WorkspaceMode::Unknown => WorkspaceMode::Worktree,
            };
            let based = picker
                .branches()
                .is_some_and(|branches| branches.current.is_some());
            if next == WorkspaceMode::Current || based {
                picker.choose_mode(next, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn sync_draft_workspace_enabled(&self, enabled: bool, cx: &mut Context<Self>) {
        let Some(bar) = &self.draft_workspace else {
            return;
        };
        bar.picker
            .update(cx, |picker, cx| picker.set_enabled(enabled, cx));
        bar.branch
            .update(cx, |picker, cx| picker.set_enabled(enabled, cx));
    }

    pub(super) fn render_draft_workspace(&self, cx: &App) -> Option<Vec<AnyElement>> {
        let bar = self.draft_workspace.as_ref()?;
        let current = bar.picker.read(cx).mode() != WorkspaceMode::Worktree;
        Some(
            [bar.picker.clone().into_any_element()]
                .into_iter()
                .chain(current.then(|| bar.branch.clone().into_any_element()))
                .collect(),
        )
    }
}

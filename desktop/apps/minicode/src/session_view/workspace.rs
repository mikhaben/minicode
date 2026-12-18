use super::*;
use crate::quick_composer::workspace::{QuickWorkspace, WorktreeCheck, check_worktree};
use minicode_connection::minicode_protocol::sessions::WorkspaceMode;

impl SessionView {
    pub(crate) fn check_worktrees_with(&mut self, check: WorktreeCheck) {
        self.worktree_check = Some(check);
        self.admission_pending = self.live.value().is_none();
    }

    pub(super) fn admit_worktree(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.admission_pending {
            return true;
        }
        let Some(host) = self.live.value() else {
            return true;
        };
        let path = crate::session_review::work_cwd(host).to_owned();
        self.admission_pending = false;
        if let Err(error) = check_worktree(&self.machine, self.worktree_check.as_ref(), &path, cx) {
            self.problem(error, cx);
            cx.emit(SessionEvent::Close(self.row_id.clone()));
            return false;
        }
        true
    }

    pub(crate) fn workspace_preparing(&self) -> bool {
        self.preparing_workspace.is_some()
    }

    pub(super) fn dispatch_with_workspace(
        &mut self,
        text: String,
        attachments: Vec<Attachment>,
        follow_up: FollowUpBehavior,
        method: FollowUpMethod,
        draft_block_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.preparing_workspace.is_some() {
            self.delivery.next_app_written = false;
            return;
        }
        if let Some(path) = self
            .live
            .value()
            .map(|host| crate::session_review::work_cwd(host).to_owned())
            && let Err(error) =
                check_worktree(&self.machine, self.worktree_check.as_ref(), &path, cx)
        {
            self.workspace_failed(error, cx);
            return;
        }
        let preparation = self.composer.read(cx).workspace_preparation();
        let pending = self
            .live
            .value()
            .filter(|host| {
                host.session.workspace_mode == Some(WorkspaceMode::Worktree)
                    && host.session.worktree_cwd.is_none()
                    && !host
                        .session
                        .blocks
                        .iter()
                        .any(|block| matches!(block.as_ref(), Block::User(user) if !user.draft))
            })
            .map(|host| {
                (
                    host.project_id.clone(),
                    host.session.cwd.clone(),
                    QuickWorkspace {
                        mode: WorkspaceMode::Worktree,
                        base: host.session.worktree_base.clone(),
                        tree: None,
                    },
                )
            })
            .or_else(|| {
                let (project, cwd, choice, path) = preparation.uncertain_context()?;
                self.live
                    .value()
                    .filter(|host| host.session.worktree_cwd.as_deref() == Some(path.as_str()))
                    .map(|_| (project, cwd, choice))
            });
        let Some((project_id, cwd, choice)) = pending else {
            preparation.clear();
            self.dispatch_prepared(text, attachments, follow_up, method, draft_block_id, cx);
            return;
        };
        self.composer
            .update(cx, |composer, cx| composer.set_loading(true, cx));
        let machine = self.machine.clone();
        let check = self.worktree_check.clone();
        let session_id = self.key.session_id.clone();
        let prepared = preparation.prepare(machine.clone(), project_id, cwd, choice, cx);
        self.preparing_workspace = Some(cx.spawn(async move |view, cx| {
            let result = async {
                let launch = prepared.await?;
                if let Some(path) = &launch.worktree_cwd {
                    cx.update(|cx| check_worktree(&machine, check.as_ref(), path, cx))?;
                }
                let path = launch.worktree_cwd.clone();
                preparation.select(&machine, session_id, cx).await?;
                Ok::<_, String>(path)
            }
            .await;
            let _ = view.update(cx, |view, cx| {
                view.preparing_workspace = None;
                view.composer
                    .update(cx, |composer, cx| composer.set_loading(false, cx));
                let result = result.and_then(|path| {
                    if let Some(path) = path {
                        check_worktree(&view.machine, view.worktree_check.as_ref(), &path, cx)?;
                    }
                    Ok(())
                });
                match result {
                    Ok(()) => {
                        view.composer.read(cx).workspace_preparation().clear();
                        view.dispatch_prepared(
                            text,
                            attachments,
                            follow_up,
                            method,
                            draft_block_id,
                            cx,
                        )
                    }
                    Err(error) => view.workspace_failed(error, cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

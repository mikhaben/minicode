use super::*;
use crate::composer_files::SendNotice;
use crate::quick_composer::workspace::{WorktreeCheck, check_worktree};

#[derive(Clone)]
pub(super) struct Kept {
    pub session_id: String,
    pub project_id: String,
    pub draft: crate::quick_composer::workspace::DraftPreparation,
}

impl NewSession {
    pub(super) fn report_send_failure(
        &mut self,
        first: First,
        failure: SendFailure,
        cx: &mut Context<Self>,
    ) {
        if first == First::Send
            && let SendFailure::Command(error) = &failure
            && SendNotice::is_definite(error)
        {
            cx.emit(NewSessionEvent::SendNotice(SendNotice::command(
                "send-first-message".into(),
                "Message not sent",
                crate::project_picker::project_label(&self.cwd),
                error,
            )));
        } else {
            self.error = Some(failure.into_message());
        }
    }

    pub fn work_in(&mut self, worktree_cwd: Option<String>) {
        self.work_in = worktree_cwd;
    }

    pub fn restore_new_worktree(&mut self, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.restore_new_worktree(cx));
    }

    pub(crate) fn check_worktrees_with(&mut self, check: WorktreeCheck, cx: &mut Context<Self>) {
        self.worktree_check = Some(check.clone());
        self.composer
            .update(cx, |composer, _| composer.check_worktrees_with(check));
    }

    pub(super) fn admit_worktree(
        &mut self,
        path: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let result = check_worktree(&self.machine, self.worktree_check.as_ref(), path, cx);
        if let Err(error) = &result {
            self.error = Some(error.clone());
            cx.notify();
        }
        result
    }
}

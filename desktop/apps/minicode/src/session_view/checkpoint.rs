use super::*;
use crate::session_review::work_cwd;
use minicode_connection::minicode_protocol::checkpoints::{CheckpointLocation, CheckpointsStatus};

impl SessionView {
    pub(super) fn refresh_checkpoint(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.live.value() else {
            return;
        };
        let cwd = work_cwd(host).to_owned();
        if host.session.busy || host.session.worktree_removed || cwd.is_empty() || cwd == "~" {
            return;
        }
        let read = self.machine.request::<CheckpointsStatus>(
            CheckpointLocation {
                session_id: self.key.session_id.clone(),
                cwd: cwd.clone(),
                app: None,
            },
            cx,
        );
        self.checkpoint_read = Some(cx.spawn(async move |view, cx| {
            let result = read.await;
            let _ = view.update(cx, |view, cx| {
                if !view.live.value().is_some_and(|host| {
                    !host.session.busy && !host.session.worktree_removed && work_cwd(host) == cwd
                }) {
                    return;
                }
                match result {
                    Ok(status) => {
                        crate::overview::store_changes(
                            view.row_id.clone(),
                            status.files.clone(),
                            cx,
                        );
                        view.review
                            .update(cx, |review, cx| review.refreshed(status, cx));
                        cx.notify();
                    }
                    Err(error) => {
                        view.problem(format!("Couldn't read this session's changes: {error}"), cx)
                    }
                }
            });
        }));
    }
}

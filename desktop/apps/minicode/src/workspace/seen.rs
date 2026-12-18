use minicode_app_client::rules::session_list::is_unseen;
use minicode_app_client::rules::session_seen::{SeenFocus, seen_marks};
use minicode_connection::minicode_protocol::sessions::{SessionMarkSeenParams, SessionsMarkSeen};

use super::*;

impl Workspace {
    pub(super) fn mark_focus_seen(&mut self, row: Option<String>, cx: &mut Context<Self>) {
        let unseen = row
            .as_deref()
            .and_then(|row| self.summary_of(row))
            .is_some_and(|summary| is_unseen(&summary));
        let now = SeenFocus { row, unseen };
        for row in seen_marks(&self.seen_focus, &now) {
            let Some((machine, project_id, session_id)) = self.target_of(&row) else {
                continue;
            };
            machine
                .request::<SessionsMarkSeen>(
                    SessionMarkSeenParams {
                        project_id,
                        session_id,
                        app: None,
                    },
                    cx,
                )
                .detach();
        }
        self.seen_focus = now;
    }
}

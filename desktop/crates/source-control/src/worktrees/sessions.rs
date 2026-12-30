use gpui::Context;
use minicode_app_client::rules::session_sync::{ListApplied, apply_session_list_event};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::{
    sessions::{SessionStatus, SessionsListParams, SessionsListSnapshot, SessionsListTopic},
    worktrees::Worktree,
};

use super::{WorktreesPage, project_id};

impl WorktreesPage {
    pub(super) fn session_running(&self, tree: &Worktree) -> bool {
        tree.session_ids
            .iter()
            .any(|id| self.running_sessions.contains(id))
    }

    pub(super) fn session_status_unknown(&self, tree: &Worktree) -> bool {
        tree.session_ids
            .iter()
            .any(|id| !self.known_sessions.contains(id))
    }

    pub(super) fn follow_running_sessions(&mut self, cx: &mut Context<Self>) {
        if self.session_feed.is_some()
            || !self.can_manage(cx)
            || self.data.as_ref().is_none_or(|list| {
                !list
                    .worktrees
                    .iter()
                    .any(|tree| !tree.is_main && !tree.session_ids.is_empty())
            })
        {
            return;
        }
        let (machine, cwd) = (self.machine.clone(), self.project.clone());
        self.session_feed = Some(cx.spawn(async move |page, cx| {
            if let Ok(project_id) = project_id(&machine, cwd, cx).await
                && let Ok(mut feed) = cx.update(|cx| {
                    machine.subscribe::<SessionsListTopic>(
                        SessionsListParams {
                            project_id,
                            ..Default::default()
                        },
                        cx,
                    )
                })
            {
                let mut sessions = Vec::new();
                while let Some(step) = feed.next().await {
                    match step {
                        Ok(Step::Snapshot {
                            data: SessionsListSnapshot::List(rows),
                            ..
                        }) => sessions = rows,
                        Ok(Step::Event { data, .. }) => {
                            if apply_session_list_event(&mut sessions, data)
                                == ListApplied::Resubscribe
                            {
                                break;
                            }
                        }
                        _ => break,
                    }
                    let known = sessions.iter().map(|session| session.id.clone()).collect();
                    let running = sessions
                        .iter()
                        .filter(|session| {
                            session.status == SessionStatus::Running
                                || session.background_tasks.is_some_and(|count| count > 0)
                                || session.background_agents.is_some_and(|count| count > 0)
                        })
                        .map(|session| session.id.clone())
                        .collect();
                    if page
                        .update(cx, |page, cx| {
                            if page.running_sessions != running || page.known_sessions != known {
                                page.running_sessions = running;
                                page.known_sessions = known;
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            }
            let _ = page.update(cx, |page, cx| {
                page.running_sessions.clear();
                page.known_sessions.clear();
                page.session_feed = None;
                cx.notify();
            });
        }));
    }
}

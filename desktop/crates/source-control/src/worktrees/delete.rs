use std::rc::Rc;

use gpui::{App, AsyncApp, Context, WeakEntity};
use minicode_app_client::rules::editor_preflight::is_equal_or_inside;
use minicode_connection::minicode_protocol::sessions::{SessionDeleteParams, SessionsDelete};
use minicode_connection::minicode_protocol::worktrees::{WorktreeRemoval, WorktreeRemovalReview};

use super::{
    Deleting, WorktreesPage, check_remove, project_id, project_key, remove, remove_reviewed,
};
use crate::problem;
use minicode_app_core::background::{self, Work};
use minicode_app_core::machine::Machine;

pub const SESSIONS_KEPT_WORKTREE: &str =
    "Some sessions could not be deleted, so the worktree was kept.";
pub const SESSIONS_DELETED_WORKTREE_KEPT: &str =
    "The sessions were deleted, but the worktree was kept.";

async fn delete_sessions(
    machine: &Machine,
    cwd: String,
    sessions: Vec<String>,
    cx: &AsyncApp,
) -> Result<(), String> {
    let project_id = project_id(machine, cwd, cx).await?;
    for session_id in sessions {
        let request = cx.update(|cx| {
            machine.request::<SessionsDelete>(
                SessionDeleteParams {
                    project_id: project_id.clone(),
                    session_id,
                    app: None,
                },
                cx,
            )
        });
        let deleted = request.await.map_err(problem)?;
        if !deleted.deleted {
            return Err(SESSIONS_KEPT_WORKTREE.to_owned());
        }
    }
    Ok(())
}

struct Deletion {
    machine: Machine,
    project: String,
    path: String,
    review: Option<WorktreeRemovalReview>,
    sessions: Vec<String>,
    keep_sessions: bool,
    name: String,
    main: Option<String>,
}

fn begin(deletion: Rc<Deletion>, page: WeakEntity<WorktreesPage>, cx: &mut App) {
    let name = &deletion.name;
    let mut work = Work::new(format!("Deleting {name}"))
        .targets([project_key(&deletion.machine, &deletion.path)]);
    if deletion.sessions.is_empty() {
        let (again, page) = (deletion.clone(), page.clone());
        work = work.retry(move |cx| begin(again.clone(), page.clone(), cx));
    }
    let work = background::start(work, cx);
    cx.spawn(async move |cx| {
        let result = deletion.run(cx).await;
        let name = &deletion.name;
        cx.update(|cx| {
            let next_project = match result {
                Ok(removal) => {
                    background::finish(work, format!("Deleted {name}"), cx);
                    removal
                        .project_cwd
                        .or(deletion.main.clone())
                        .filter(|_| is_equal_or_inside(&deletion.project, &deletion.path))
                }
                Err(error) => {
                    background::fail(work, format!("Couldn’t delete {name}"), error, cx);
                    None
                }
            };
            let _ = page.update(cx, |page, cx| {
                page.left(&deletion.machine, &deletion.project, next_project, cx)
            });
            crate::resource::refresh(&deletion.machine, &deletion.project, false, cx);
        });
    })
    .detach();
}

impl Deletion {
    async fn run(&self, cx: &AsyncApp) -> Result<WorktreeRemoval, String> {
        let (machine, project, path) = (&self.machine, &self.project, &self.path);
        if let Some(review) = &self.review {
            let id = project_id(machine, project.clone(), cx).await?;
            return remove_reviewed(machine, id, path.clone(), review.clone(), cx).await;
        }
        cx.update(|cx| check_remove(machine.clone(), project.clone(), path.clone(), true, cx))
            .await?;
        delete_sessions(machine, project.clone(), self.sessions.clone(), cx).await?;
        cx.update(|cx| {
            remove(
                machine.clone(),
                project.clone(),
                path.clone(),
                true,
                self.keep_sessions,
                cx,
            )
        })
        .await
        .map_err(|error| match self.sessions.is_empty() {
            true => error,
            false => format!("{SESSIONS_DELETED_WORKTREE_KEPT} {error}"),
        })
    }
}

impl WorktreesPage {
    pub fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        if !self.can_manage(cx) {
            return;
        }
        let Some(Deleting {
            tree,
            delete_sessions,
        }) = self.deleting.take()
        else {
            return;
        };
        let name = tree.branch.clone().unwrap_or_else(|| tree.path.clone());
        let main = self
            .data
            .as_ref()
            .and_then(|data| data.worktrees.iter().find(|tree| tree.is_main))
            .map(|tree| tree.path.clone());
        let deletion = Deletion {
            machine: self.machine.clone(),
            project: self.project.clone(),
            review: tree.branch.filter(|_| tree.missing).map(|branch| {
                WorktreeRemovalReview::Missing {
                    branch,
                    head: tree.head,
                }
            }),
            sessions: if delete_sessions && !tree.missing {
                tree.session_ids
            } else {
                Vec::new()
            },
            keep_sessions: !delete_sessions,
            path: tree.path,
            name,
            main,
        };
        begin(Rc::new(deletion), cx.weak_entity(), cx);
        cx.notify();
    }
}

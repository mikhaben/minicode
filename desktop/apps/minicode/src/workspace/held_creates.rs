use std::time::{Duration, Instant};

use gpui::{Context, Entity, Window};
use minicode_app_client::rules::pending_send::UNDO_SEND_DELAY_MS;
use minicode_connection::minicode_protocol::worktrees::{WorktreesRemove, WorktreesRemoveParams};

use super::Workspace;
use crate::composer::Composer;
use crate::drafts::DraftStart;
use crate::scope::unscoped;
use minicode_app_core::problem::problem;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldCreate {
    pub row_id: String,
    pub command_id: String,
    pub env: Option<String>,
    pub project_id: String,
    pub cwd: String,
    pub auto_worktree: Option<String>,
    pub start: DraftStart,
    pub picks: Vec<crate::new_session::Start>,
}

pub(super) struct Held {
    create: HeldCreate,
    until: Instant,
}

impl Workspace {
    pub fn undo_window(&self) -> Option<u32> {
        self.settings.undo_send().then_some(UNDO_SEND_DELAY_MS)
    }

    pub fn hold_created(&mut self, create: HeldCreate, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.held_creates.retain(|_, held| held.until > now);
        let until = now + Duration::from_millis(u64::from(UNDO_SEND_DELAY_MS));
        let row_id = create.row_id.clone();
        self.held_creates
            .insert(row_id.clone(), Held { create, until });
        if let Some(view) = self.views.get(&row_id).map(|(view, _)| view.clone()) {
            let composer = view.read(cx).composer().clone();
            self.own_held_create(&row_id, &composer, cx);
        }
    }

    pub(super) fn own_held_create(
        &self,
        row_id: &str,
        composer: &Entity<Composer>,
        cx: &mut Context<Self>,
    ) {
        if let Some(held) = self.held_creates.get(row_id) {
            let command_id = held.create.command_id.clone();
            composer.update(cx, |composer, cx| composer.sent(command_id, cx));
        }
    }

    pub(super) fn took_back(
        &mut self,
        row_id: &str,
        command_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .held_creates
            .get(row_id)
            .is_none_or(|held| held.create.command_id != command_id)
        {
            return;
        }
        let Some(Held { create, .. }) = self.held_creates.remove(row_id) else {
            return;
        };
        let draft = self
            .views
            .remove(row_id)
            .and_then(|(view, _)| view.read(cx).composer().read(cx).draft(cx));
        if let Some(fresh) = self.start_draft(
            create.env.clone(),
            &create.project_id,
            create.cwd.clone(),
            Some(row_id),
            window,
            cx,
        ) {
            fresh.update(cx, |fresh, cx| {
                fresh.restore_start(create.start.clone(), cx);
                fresh.restore_model_picks(create.picks.clone(), cx);
                if let Some(draft) = draft {
                    fresh.restore(draft, cx);
                }
                if create.auto_worktree.is_some() {
                    fresh.restore_new_worktree(cx);
                }
            });
        }
        if let Some(path) = create.auto_worktree.clone() {
            self.remove_undone_worktree(&create, path, cx);
        }
    }

    fn remove_undone_worktree(
        &mut self,
        create: &HeldCreate,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = self.machine_of(create.env.as_deref()) else {
            return;
        };
        let removal = machine.request::<WorktreesRemove>(
            WorktreesRemoveParams {
                project_id: unscoped(&create.project_id).1,
                path: path.clone(),
                force: Some(false),
                keep_sessions: Some(false),
                app: None,
            },
            cx,
        );
        cx.spawn(async move |workspace, cx| {
            let stayed = match removal.await {
                Ok(removal) if removal.removed => None,
                Ok(removal) => Some(removal.detail.unwrap_or_default()),
                Err(error) => Some(problem(error)),
            };
            if let Some(detail) = stayed {
                let _gone = workspace.update(cx, |workspace, cx| {
                    workspace.report(format!("The worktree at {path} stayed: {detail}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

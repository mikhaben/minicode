use super::*;
use minicode_app_client::rules::worktree_reservations::{
    REMOVING_MESSAGE, ReservationState, reserved_worktree,
};
use minicode_connection::minicode_protocol::worktrees::{
    WorktreeReservation, WorktreeReservationsParams, WorktreesReservations,
};

#[derive(Default)]
pub(super) struct Reservations {
    state: ReservationState,
    follows: HashMap<Option<String>, (bool, Task<()>)>,
    restored: Vec<WorktreeReservation>,
}

impl Workspace {
    pub(super) fn worktree_check(
        cx: &Context<Self>,
    ) -> crate::quick_composer::workspace::WorktreeCheck {
        let workspace = cx.weak_entity();
        std::rc::Rc::new(move |path, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    if workspace.worktree_held(path, cx) {
                        Err(REMOVING_MESSAGE.into())
                    } else {
                        Ok(())
                    }
                })
                .unwrap_or_else(|_| Err("The workspace is no longer available.".into()))
        })
    }

    pub(super) fn sync_reservations(&mut self, cx: &mut Context<Self>) {
        let mut machines = self
            .remotes
            .iter()
            .map(|(env, remote)| (Some(env.clone()), remote.machine.clone()))
            .collect::<Vec<_>>();
        if let Some(machine) = self.machine.clone() {
            machines.insert(0, (None, machine));
        }
        let gone = self
            .reservations
            .follows
            .iter()
            .filter(|(key, (bridged, _))| {
                !machines.iter().any(|(env, machine)| {
                    env == *key
                        && machine.machines.read(cx).bridged(&machine.id).is_some() == *bridged
                })
            })
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for key in gone {
            self.reservations.follows.remove(&key);
            self.reservations.state.remove(&key);
        }
        self.decks.set_reservations(self.reservations.state.rows());
        for (env, machine) in machines {
            if self.reservations.follows.contains_key(&env) {
                continue;
            }
            let bridged = machine.machines.read(cx).bridged(&machine.id).is_some();
            let subscribed = machine
                .subscribe::<WorktreesReservations>(WorktreeReservationsParams::default(), cx);
            let key = env.clone();
            let task = cx.spawn(async move |workspace, cx| {
                let mut subscription = match subscribed {
                    Ok(subscription) => subscription,
                    Err(error) => {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.end_reservations(&env, &error.to_string(), cx)
                        });
                        return;
                    }
                };
                while let Some(step) = subscription.next().await {
                    let ended = !matches!(step, Ok(Step::Snapshot { .. } | Step::Event { .. }));
                    if workspace
                        .update(cx, |workspace, cx| match step {
                            Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                                workspace.apply_reservations(env.clone(), data, cx)
                            }
                            Ok(Step::End { reason, .. }) => {
                                workspace.end_reservations(&env, reason.as_str(), cx)
                            }
                            Err(error) => workspace.end_reservations(&env, &error.to_string(), cx),
                            _ => {}
                        })
                        .is_err()
                        || ended
                    {
                        return;
                    }
                }
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.end_reservations(&env, "subscription closed", cx)
                });
            });
            self.reservations.follows.insert(key, (bridged, task));
        }
    }

    pub(super) fn apply_reservations(
        &mut self,
        env: Option<String>,
        rows: Vec<WorktreeReservation>,
        cx: &mut Context<Self>,
    ) {
        let scope = Scope { env: env.clone() };
        let rows = rows
            .into_iter()
            .map(|row| WorktreeReservation {
                path: scope.path(&row.path),
                ..row
            })
            .collect();
        let restored = self.reservations.state.update(env, rows);
        self.decks.set_reservations(self.reservations.state.rows());
        self.reservations.restored.extend(restored);
        cx.notify();
    }

    pub(super) fn reconcile_reservations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.decks.set_reservations(self.reservations.state.rows());
        if self.restore != Restore::Applied || self.reservations.restored.is_empty() {
            return;
        }
        let rows = std::mem::take(&mut self.reservations.restored);
        cx.defer_in(window, move |workspace, window, cx| {
            let held = workspace.reservations.state.rows();
            let rows = rows
                .into_iter()
                .filter(|row| held.contains(row))
                .collect::<Vec<_>>();
            if rows.is_empty() {
                return;
            }
            let dirty = files_in_workspace_tabs(workspace.decks.tabs())
                .into_iter()
                .filter(|file| workspace.file_dirty(&file.id, cx))
                .map(|file| file.id.clone())
                .collect();
            workspace.decks.restore_reservations(&rows, &dirty);
            if workspace.decks.tabs().is_empty() {
                workspace.open_home_draft(window, cx);
            } else {
                workspace.show_active(window, cx);
            }
            cx.notify();
        });
    }

    fn end_reservations(&mut self, env: &Option<String>, reason: &str, cx: &mut Context<Self>) {
        self.reservations.state.remove(env);
        self.reservations.follows.remove(env);
        self.decks.set_reservations(self.reservations.state.rows());
        if reason != "unsubscribed" {
            self.report(format!("Worktree reservations unavailable: {reason}"));
        }
        cx.notify();
    }

    pub fn worktree_reservation(&self, path: &str) -> Option<String> {
        reserved_worktree(path, &self.reservations.state.rows()).map(str::to_owned)
    }

    pub fn worktree_held(&mut self, path: &str, cx: &mut Context<Self>) -> bool {
        if self.worktree_reservation(path).is_none() {
            return false;
        }
        self.report(REMOVING_MESSAGE.to_owned());
        cx.notify();
        true
    }
}

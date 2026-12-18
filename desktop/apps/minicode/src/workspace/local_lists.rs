use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use gpui::{App, AppContext, Context, Global};
use minicode_connection::link::{HeldSessions, MachineStatus};

use super::Workspace;
use super::remote_lists::{
    Fingerprint, SavedLists, SavedListsIndex, directory_in, local_file, read_kept_with_fingerprint,
};
use crate::scope::{Scope, unscoped};
use crate::sessions::{CachedList, ProjectLook, ProjectRef};

const SETTINGS_CACHE_DIR: &str = "cache";

type Read = Result<Option<SavedLists>, String>;
type AheadRead = (PathBuf, Result<Option<(SavedLists, Fingerprint)>, String>);

pub struct LocalListsAhead(mpsc::Receiver<AheadRead>);

impl Global for LocalListsAhead {}

pub fn read_ahead(data_root: &Path) -> Option<LocalListsAhead> {
    let path = local_file(&directory_in(&data_root.join(SETTINGS_CACHE_DIR))?);
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let read = read_kept_with_fingerprint(&path);
        let _ = sender.send((path, read));
    });
    Some(LocalListsAhead(receiver))
}

pub(super) struct LocalSeeds {
    environment_id: Option<String>,
    held: HashMap<String, HeldSessions>,
}

impl Workspace {
    pub(super) fn take_local_lists_ahead(&mut self, cx: &mut Context<Self>) {
        if !cx.has_global::<LocalListsAhead>() {
            return;
        }
        let LocalListsAhead(receiver) = cx.remove_global::<LocalListsAhead>();
        match receiver.try_recv() {
            Ok((path, read)) => self.restore_local_lists_ahead(path, read, cx),
            Err(mpsc::TryRecvError::Disconnected) => {}
            Err(mpsc::TryRecvError::Empty) => {
                let read = cx.background_spawn(async move { receiver.recv().ok() });
                self._loading.push(cx.spawn(async move |workspace, cx| {
                    if let Some((path, read)) = read.await {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.restore_local_lists_ahead(path, read, cx)
                        });
                    }
                }));
            }
        }
    }

    fn restore_local_lists_ahead(
        &mut self,
        path: PathBuf,
        read: Result<Option<(SavedLists, Fingerprint)>, String>,
        cx: &mut Context<Self>,
    ) {
        let read = match read {
            Ok(Some((saved, fp))) => {
                cx.default_global::<SavedListsIndex>().note_read(path, fp);
                Ok(Some(saved))
            }
            Ok(None) => Ok(None),
            Err(problem) => Err(problem),
        };
        self.restore_local_lists(read, cx);
    }

    pub(super) fn restore_local_lists(&mut self, read: Read, cx: &mut Context<Self>) {
        let saved = match read {
            Ok(Some(saved)) => saved,
            Ok(None) => return,
            Err(problem) => {
                eprintln!("{problem}");
                return;
            }
        };
        if self.sessions.projects_listed() {
            return;
        }
        let scope = Scope { env: None };
        for project in &saved.projects {
            if let Some(key) = &project.repository_key {
                self.sessions
                    .repository_keys
                    .insert(scope.path(&project.cwd), key.clone());
            }
        }
        self.remote_lists
            .note_local_restored(saved.environment_id.clone(), saved.projects);
        let projects = self
            .remote_lists
            .local_projects()
            .iter()
            .map(|project| ProjectRef {
                look: ProjectLook::of(project),
                id: scope.id(&project.id),
                cwd: scope.path(&project.cwd),
                listed: !project.unlisted && !project.archived,
            })
            .collect();
        let mut held = HashMap::new();
        let lists = saved
            .lists
            .into_iter()
            .filter(|list| unscoped(&list.project_id).0.is_none())
            .map(|list| {
                let revisions = list.rows.iter().map(|row| (row.id.clone(), row.revision));
                held.insert(
                    list.project_id.clone(),
                    HeldSessions::seeded(saved.environment_id.clone(), list.build, revisions),
                );
                CachedList {
                    project_id: list.project_id,
                    rows: list.rows,
                    folders: list.folders,
                    pins: list.pins,
                }
            })
            .collect();
        self.sessions.seed_cached(projects, lists);
        self.remote_lists.local_seeds = Some(LocalSeeds {
            environment_id: saved.environment_id,
            held,
        });
        self.place_restored_session(cx);
        self.refresh_rail(cx);
        cx.notify();
    }

    pub(super) fn local_draft_environment_id(&self) -> String {
        self.environment_id
            .clone()
            .unwrap_or_else(|| minicode_connection::machines::MachineId::local().0)
    }

    pub(super) fn reconcile_local_environment(
        &mut self,
        previous_env: Option<&str>,
        live_env: &str,
        cx: &mut Context<Self>,
    ) {
        let local_placeholder = minicode_connection::machines::MachineId::local().0;
        if previous_env.is_none() {
            self.drafts.rekey_environment(&local_placeholder, live_env);
            let views: Vec<_> = self
                .views
                .iter()
                .filter(|(row_id, _)| unscoped(row_id).0.is_none())
                .map(|(_, (view, _))| view.clone())
                .collect();
            for view in views {
                if view.read(cx).key().environment_id == local_placeholder {
                    view.update(cx, |view, _| view.set_environment_id(live_env.to_owned()));
                }
            }
            return;
        }
        if previous_env == Some(live_env) {
            return;
        }
        let prev = previous_env.expect("confirmed previous environment");
        self.invalidate_local_lists(cx);
        let local_new: Vec<(String, gpui::Entity<crate::new_session::NewSession>)> = self
            .new_sessions
            .iter()
            .filter(|(_, (draft, _))| crate::scope::host_path(draft.read(cx).cwd()).0.is_none())
            .map(|(shell, (draft, _))| (shell.clone(), draft.clone()))
            .collect();
        for (shell, draft) in &local_new {
            let current = draft.read(cx).composer().read(cx).draft(cx);
            self.drafts.keep(
                crate::drafts::DraftKey {
                    environment_id: prev.to_owned(),
                    session_id: shell.clone(),
                },
                current,
            );
            let replacement = self
                .drafts
                .get(&crate::drafts::DraftKey {
                    environment_id: live_env.to_owned(),
                    session_id: shell.clone(),
                })
                .cloned();
            let composer = draft.read(cx).composer().clone();
            composer.update(cx, |composer, cx| composer.replace_draft(replacement, cx));
        }
        let evicted: Vec<String> = self
            .views
            .keys()
            .filter(|row_id| unscoped(row_id).0.is_none())
            .cloned()
            .collect();
        if evicted.is_empty() {
            if !local_new.is_empty() {
                cx.notify();
            }
            return;
        }
        let open_evicted = self.open.as_ref().is_some_and(|open| {
            evicted.iter().any(|row_id| {
                self.views
                    .get(row_id)
                    .is_some_and(|(view, _)| view.entity_id() == open.entity_id())
            })
        });
        self.drop_views(evicted, cx);
        if open_evicted {
            self.open = None;
        }
        cx.notify();
    }

    pub(super) fn remount_active_local_session(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self.restore != super::Restore::Applied || self.open.is_some() || !self.deck_shown() {
            return;
        }
        let Some(id) = self.decks.active_session().map(str::to_owned) else {
            return;
        };
        if unscoped(&id).0.is_some()
            || self.views.contains_key(&id)
            || self.new_sessions.contains_key(&id)
        {
            return;
        }
        if self.sessions.rows().any(|row| row.id == id) {
            self.show_active(window, cx);
        }
    }

    pub(super) fn adopt_local_seeds(&mut self, cx: &App) {
        let Some(seeds) = self.remote_lists.local_seeds.take() else {
            return;
        };
        let serving = match self.machine.as_ref() {
            Some(machine) => match machine.status(cx) {
                Some(MachineStatus::Open { welcome }) => Some(welcome.environment_id.clone()),
                _ => None,
            },
            None => self.environment_id.clone(),
        };
        if seeds.environment_id.is_none() || seeds.environment_id != serving {
            self.sessions.clear_local();
            self.remote_lists.clear_local_cache_state();
            return;
        }
        for (project_id, held) in seeds.held {
            self.remote_lists.held.entry(project_id).or_insert(held);
        }
    }
}

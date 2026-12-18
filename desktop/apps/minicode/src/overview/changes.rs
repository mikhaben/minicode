use std::collections::{HashMap, HashSet};

use gpui::{App, Context, Entity, EntityId, Global, Task};
use minicode_connection::minicode_protocol::checkpoints::{
    CheckpointFile, CheckpointLocation, CheckpointStatus, CheckpointsStatus,
};

use super::SessionOverview;
use crate::scope::unscoped;
use crate::session_review::work_cwd;
use crate::session_view::SessionView;

#[derive(Default)]
struct Entry {
    owners: HashSet<EntityId>,
    files: Option<Vec<CheckpointFile>>,
}

#[derive(Default)]
struct ReadChanges(HashMap<String, Entry>);

impl Global for ReadChanges {}

pub(crate) fn retain(row_id: String, owner: EntityId, cx: &mut App) {
    cx.default_global::<ReadChanges>()
        .0
        .entry(row_id)
        .or_default()
        .owners
        .insert(owner);
}

pub(crate) fn release(row_id: &str, owner: EntityId, cx: &mut App) {
    if !cx.has_global::<ReadChanges>() {
        return;
    }
    let read = cx.global_mut::<ReadChanges>();
    let remove = read.0.get_mut(row_id).is_some_and(|entry| {
        entry.owners.remove(&owner);
        entry.owners.is_empty()
    });
    if remove {
        read.0.remove(row_id);
    }
}

pub(crate) fn store_changes(row_id: String, files: Vec<CheckpointFile>, cx: &mut App) {
    if !cx.has_global::<ReadChanges>() {
        return;
    }
    let read = cx.global_mut::<ReadChanges>();
    let Some(entry) = read.0.get_mut(&row_id) else {
        return;
    };
    if entry.owners.is_empty() {
        read.0.remove(&row_id);
        return;
    }
    entry.files = Some(files);
}

pub fn changed_files(view: &SessionView, cx: &App) -> (String, Vec<CheckpointFile>) {
    let Some(host) = view.live().value() else {
        return (String::new(), Vec::new());
    };
    let cwd = work_cwd(host).to_owned();
    if unscoped(view.row_id()).0.is_some() {
        return (cwd, Vec::new());
    }
    let files = cx
        .try_global::<ReadChanges>()
        .and_then(|read| read.0.get(view.row_id()))
        .and_then(|entry| entry.files.clone())
        .or_else(|| host.checkpoint.as_ref().map(|status| status.files.clone()))
        .unwrap_or_default();
    (cwd, files)
}

#[derive(PartialEq)]
struct Wanted {
    row_id: String,
    cwd: String,
    checkpoint: Option<CheckpointStatus>,
}

#[derive(Default)]
pub struct ChangesRead {
    wanted: Option<Wanted>,
    _reading: Option<Task<()>>,
}

impl ChangesRead {
    pub fn clear(&mut self) {
        self.wanted = None;
        self._reading = None;
    }

    pub fn sync(&mut self, view: &Entity<SessionView>, cx: &mut Context<SessionOverview>) {
        let session = view.read(cx);
        let Some(host) = session.live().value() else {
            return;
        };
        let (env, session_id) = unscoped(session.row_id());
        let cwd = work_cwd(host).to_owned();
        if env.is_some() || cwd.is_empty() || cwd == "~" {
            return;
        }
        let wanted = Wanted {
            row_id: session.row_id().to_owned(),
            cwd: cwd.clone(),
            checkpoint: host.checkpoint.clone(),
        };
        if self.wanted.as_ref() == Some(&wanted) {
            return;
        }
        let request = session.machine().request::<CheckpointsStatus>(
            CheckpointLocation {
                session_id,
                cwd,
                app: None,
            },
            cx,
        );
        let row_id = wanted.row_id.clone();
        self.wanted = Some(wanted);
        let view = view.downgrade();
        self._reading = Some(cx.spawn(async move |overview, cx| {
            let result = request.await;
            let _closed = overview.update(cx, |overview, cx| {
                match result {
                    Ok(status) => {
                        store_changes(row_id, status.files, cx);
                    }
                    Err(error) => {
                        if view.upgrade().is_some() {
                            overview.error =
                                Some(format!("Couldn't read this session's changes: {error}"));
                        }
                    }
                }
                if overview.open {
                    cx.notify();
                }
            });
            let _closed = view.update(cx, |_, cx| cx.notify());
        }));
    }
}

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{App, AppContext, Context, Task};
use minicode_connection::link::HeldSessions;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_peer_store::dev_namespace;
use minicode_connection::minicode_protocol::history::SessionFolder;
use minicode_connection::minicode_protocol::organization::PinsView;
use minicode_connection::minicode_protocol::sessions::{
    HostProject, HostSessionSummary, SessionsListEvent, SessionsListResume, SessionsListSnapshot,
};
use minicode_connection::peers::Peer;

use crate::device::WriteFailure;
use serde::{Deserialize, Serialize};

use super::Workspace;
use crate::scope::unscoped;
use crate::sessions::{Feed, Project};

#[path = "remote_lists_index.rs"]
mod index;

pub(super) use index::{Fingerprint, SavedListsIndex, fingerprint};
use index::{HashingWriter, SlotClaim, write_bytes};

pub(super) const SAVED_LISTS_VERSION: u32 = 1;
const DISK_WRITE_DELAY: std::time::Duration = std::time::Duration::from_millis(2_000);
pub(super) const LOCAL_KEY: &str = ".local";
const LOCAL_FILE: &str = ".local.json";

#[derive(Default)]
pub(super) struct RemoteLists {
    pub(super) held: HashMap<String, HeldSessions>,
    pub(super) peers_listed: bool,
    pub(super) machines_listed: bool,
    pub(super) local_seeds: Option<super::local_lists::LocalSeeds>,
    pub(super) live: HashSet<String>,
    pub(super) listing: HashSet<String>,
    projects: HashMap<String, Vec<HostProject>>,
    local_projects: Vec<HostProject>,
    local_projects_seeded: bool,
    local_list_owner: Option<String>,
    local_environment_id: Option<String>,
    read: HashSet<String>,
    dirty_gen: HashMap<String, u64>,
    due: HashMap<String, Task<()>>,
    writing: HashMap<String, (u64, u64)>,
    swept: bool,
}

impl RemoteLists {
    pub(super) fn note_local_restored(
        &mut self,
        environment_id: Option<String>,
        projects: Vec<HostProject>,
    ) {
        self.local_environment_id = environment_id;
        self.local_projects = projects;
        self.local_projects_seeded = true;
    }

    pub(super) fn note_local_live(&mut self, environment_id: Option<String>) {
        self.local_list_owner = environment_id;
    }

    pub(super) fn local_owned_by(&self, live_env: Option<&str>) -> bool {
        live_env.is_some() && self.local_list_owner.as_deref() == live_env
    }

    pub(super) fn clear_local_cache_state(&mut self) {
        self.local_projects.clear();
        self.local_projects_seeded = false;
        self.local_environment_id = None;
    }

    pub(super) fn local_projects(&self) -> &[HostProject] {
        &self.local_projects
    }

    pub(super) fn local_environment_changed(&self, live_env: Option<&str>) -> bool {
        self.local_owned_by(live_env) && self.local_environment_id.as_deref() != live_env
    }

    pub(super) fn projects_would_change(
        &self,
        env: Option<&str>,
        next: &[HostProject],
        live_env: Option<&str>,
    ) -> bool {
        match env {
            Some(env) => self.projects.get(env).map(Vec::as_slice) != Some(next),
            None => {
                !self.local_projects_seeded
                    || self.local_projects.as_slice() != next
                    || self.local_environment_id.as_deref() != live_env
            }
        }
    }

    pub(super) fn projects_listed(&mut self, env: Option<&str>, projects: &[HostProject]) {
        match env {
            Some(env) => {
                self.projects.insert(env.to_owned(), projects.to_vec());
            }
            None => {
                self.local_projects = projects.to_vec();
                self.local_projects_seeded = true;
            }
        }
    }

    pub(super) fn applied(&mut self, item: &Feed) {
        match item {
            Feed::Projects { env: Some(env), .. } => {
                self.live.insert(env.clone());
            }
            Feed::Sessions { project_id, step } => {
                if !matches!(step, Ok(Step::Event { .. })) {
                    self.listing.remove(project_id);
                }
                if matches!(step, Ok(Step::Snapshot { .. } | Step::Event { .. }))
                    && let Some(held) = self.held.get(project_id)
                {
                    held.applied();
                }
            }
            Feed::Closed {
                source: crate::sessions::Source::Sessions,
                project_id,
            } => {
                self.listing.remove(project_id);
            }
            _ => {}
        }
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavedLists {
    pub(super) version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) environment_id: Option<String>,
    pub(super) projects: Vec<HostProject>,
    pub(super) lists: Vec<SavedList>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavedList {
    pub(super) project_id: String,
    pub(super) build: Option<String>,
    pub(super) rows: Vec<HostSessionSummary>,
    pub(super) folders: Vec<SessionFolder>,
    pub(super) pins: Vec<String>,
}

pub(super) fn machine_key(env: Option<String>) -> String {
    env.unwrap_or_else(|| LOCAL_KEY.to_owned())
}

pub(super) fn sessions_snapshot_changes(
    project: Option<&Project>,
    snapshot: &SessionsListSnapshot,
) -> bool {
    let Some(project) = project else {
        return false;
    };
    match snapshot {
        SessionsListSnapshot::List(rows) => project.rows != *rows,
        SessionsListSnapshot::Resume(SessionsListResume::Unchanged) => false,
        SessionsListSnapshot::Resume(SessionsListResume::Changed { sessions, removed }) => {
            removed
                .iter()
                .any(|id| project.rows.iter().any(|row| &row.id == id))
                || sessions.iter().any(|next| {
                    project
                        .rows
                        .iter()
                        .find(|existing| existing.id == next.id)
                        .is_none_or(|existing| existing != next)
                })
        }
        SessionsListSnapshot::Resume(SessionsListResume::Unknown) => false,
    }
}

pub(super) fn sessions_event_changes(project: Option<&Project>, event: &SessionsListEvent) -> bool {
    let Some(project) = project else {
        return false;
    };
    match event {
        SessionsListEvent::Upsert { session } => project
            .rows
            .iter()
            .find(|existing| existing.id == session.id)
            .is_none_or(|existing| existing != session.as_ref()),
        SessionsListEvent::Remove { session_id } => {
            project.rows.iter().any(|row| &row.id == session_id)
        }
        SessionsListEvent::Unknown => false,
    }
}

pub(super) fn folders_change(project: Option<&Project>, folders: &[SessionFolder]) -> bool {
    project.is_some_and(|project| project.daemon_folders() != folders)
}

pub(super) fn pins_change(project: Option<&Project>, pins: &[String]) -> bool {
    project.is_some_and(|project| project.pins.as_slice() != pins)
}

fn saved_lists_directory(cache: &Path, dev: bool) -> PathBuf {
    cache.join(if dev {
        "remote-lists-dev"
    } else {
        "remote-lists"
    })
}

pub(super) fn directory_in(cache: &Path) -> Option<PathBuf> {
    let chosen = std::env::var("MINICODE_NAMESPACE").ok();
    let dev = dev_namespace(cfg!(debug_assertions), chosen.as_deref()).ok()?;
    Some(saved_lists_directory(cache, dev))
}

fn directory(cx: &App) -> Option<PathBuf> {
    cx.try_global::<crate::settings::runtime::SettingsRuntime>()
        .and_then(|runtime| directory_in(&runtime.cache))
}

pub(super) fn local_file(directory: &Path) -> PathBuf {
    directory.join(LOCAL_FILE)
}

fn file(directory: &Path, env: &str) -> Result<PathBuf, String> {
    let plain = !env.is_empty()
        && !env.starts_with('.')
        && env
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
    if plain {
        Ok(directory.join(format!("{env}.json")))
    } else {
        Err(format!(
            "Machine {env:?} has an environment id that cannot name a file, so its lists are not saved on this computer"
        ))
    }
}

fn remote_lists_key(env: &str) -> String {
    format!("save-remote-lists-{env}")
}

#[cfg(test)]
fn write(directory: &Path, path: &Path, saved: &SavedLists) -> Result<(), WriteFailure> {
    let text = serde_json::to_vec(saved).map_err(|error| WriteFailure::other(error.to_string()))?;
    write_bytes(directory, path, &text).map(|_| ())
}

fn read_text(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Reading {} failed: {error}", path.display())),
    }
}

fn parse(text: &[u8]) -> Result<SavedLists, String> {
    match serde_json::from_slice::<SavedLists>(text) {
        Ok(saved) if saved.version == SAVED_LISTS_VERSION => Ok(saved),
        Ok(saved) => Err(format!(
            "it is version {}, not {SAVED_LISTS_VERSION}",
            saved.version
        )),
        Err(error) => Err(error.to_string()),
    }
}

pub(super) fn read_kept_with_fingerprint(
    path: &Path,
) -> Result<Option<(SavedLists, Fingerprint)>, String> {
    let Some(text) = read_text(path)? else {
        return Ok(None);
    };
    let fp = fingerprint(&text);
    parse(&text)
        .map(|saved| Some((saved, fp)))
        .map_err(|problem| {
            format!(
                "The saved lists in {} could not be read and are not shown ({problem})",
                path.display()
            )
        })
}

#[cfg(test)]
pub(super) fn read_kept(path: &Path) -> Result<Option<SavedLists>, String> {
    read_kept_with_fingerprint(path).map(|found| found.map(|(saved, _)| saved))
}

fn read_with_fingerprint(path: &Path) -> Result<Option<(SavedLists, Fingerprint)>, String> {
    let Some(text) = read_text(path)? else {
        return Ok(None);
    };
    let fp = fingerprint(&text);
    let problem = match parse(&text) {
        Ok(saved) => return Ok(Some((saved, fp))),
        Err(problem) => problem,
    };
    let removed = std::fs::remove_file(path).map_or_else(
        |error| format!("; removing it failed: {error}"),
        |_| String::new(),
    );
    Err(format!(
        "The saved lists in {} could not be read and were dropped ({problem}){removed}",
        path.display()
    ))
}

#[cfg(test)]
fn read(path: &Path) -> Result<Option<SavedLists>, String> {
    read_with_fingerprint(path).map(|found| found.map(|(saved, _)| saved))
}

fn sweep(directory: &Path, kept: &HashSet<String>) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .filter(|name| *name != LOCAL_FILE)
                .and_then(|name| name.split(".json").next())
                .is_some_and(|env| !kept.contains(env))
        })
        .filter_map(|path| remove(&path).err())
        .collect()
}

fn remove(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!(
            "Deleting a removed machine's lists at {} failed: {error}",
            path.display()
        )),
        _ => Ok(()),
    }
}

impl Workspace {
    pub(super) fn held_build_for(&self, item: &Feed) -> Option<String> {
        match item {
            Feed::Sessions { project_id, .. } => self
                .remote_lists
                .held
                .get(project_id)
                .and_then(HeldSessions::build),
            _ => None,
        }
    }

    fn project_by_id(&self, project_id: &str) -> Option<&Project> {
        self.sessions
            .projects()
            .iter()
            .find(|project| project.id == project_id)
    }

    pub(super) fn session_snapshot_dirty(
        &self,
        project_id: &str,
        build_before: Option<&str>,
        data: &SessionsListSnapshot,
    ) -> Option<String> {
        let build_after = self
            .remote_lists
            .held
            .get(project_id)
            .and_then(HeldSessions::build);
        let env = unscoped(project_id).0;
        let changed = sessions_snapshot_changes(self.project_by_id(project_id), data)
            || build_before != build_after.as_deref()
            || (env.is_none()
                && self
                    .remote_lists
                    .local_environment_changed(self.environment_id.as_deref()));
        changed.then(|| machine_key(env))
    }

    pub(super) fn session_event_dirty(
        &self,
        project_id: &str,
        build_before: Option<&str>,
        data: &SessionsListEvent,
    ) -> Option<String> {
        let build_after = self
            .remote_lists
            .held
            .get(project_id)
            .and_then(HeldSessions::build);
        let env = unscoped(project_id).0;
        let changed = sessions_event_changes(self.project_by_id(project_id), data)
            || build_before != build_after.as_deref()
            || (env.is_none()
                && self
                    .remote_lists
                    .local_environment_changed(self.environment_id.as_deref()));
        changed.then(|| machine_key(env))
    }

    pub(super) fn folders_dirty(
        &self,
        project_id: &str,
        folders: &[SessionFolder],
    ) -> Option<String> {
        folders_change(self.project_by_id(project_id), folders)
            .then(|| machine_key(unscoped(project_id).0))
    }

    pub(super) fn pins_dirty(&self, project_id: &str, pins: &[String]) -> Option<String> {
        pins_change(self.project_by_id(project_id), pins)
            .then(|| machine_key(unscoped(project_id).0))
    }

    pub(super) fn machine_unreachable(&self, env: Option<&str>) -> bool {
        env.is_some_and(|env| !self.remotes.contains_key(env))
    }

    pub(super) fn item_unreachable(&self, item: &crate::rail::Item) -> bool {
        use crate::rail::{Item, SectionKind};
        let env = match item {
            Item::Session(card) => unscoped(&card.id).0,
            Item::Header {
                kind: SectionKind::Project { project, .. } | SectionKind::Folder { project, .. },
                ..
            }
            | Item::NewSession { project, .. } => self
                .sessions
                .projects()
                .iter()
                .find(|owner| minicode_app_client::rules::paths::path_key(&owner.cwd) == *project)
                .and_then(|owner| owner.env.clone()),
            Item::Header { .. } => None,
        };
        self.machine_unreachable(env.as_deref())
    }

    fn shows_machine(&self, env: &str) -> bool {
        self.sessions
            .projects()
            .iter()
            .any(|project| project.env.as_deref() == Some(env))
    }

    pub(super) fn saved_lists(&self, env: &str) -> SavedLists {
        let local = env == LOCAL_KEY;
        let lists = self
            .sessions
            .projects()
            .iter()
            .filter(|project| match &project.env {
                Some(owner) => owner == env,
                None => local,
            })
            .map(|project| SavedList {
                project_id: project.id.clone(),
                build: self
                    .remote_lists
                    .held
                    .get(&project.id)
                    .and_then(HeldSessions::build),
                rows: project.rows.clone(),
                folders: project.daemon_folders().to_vec(),
                pins: project.pins.clone(),
            })
            .collect();
        let (environment_id, projects) = if local {
            (
                self.environment_id.clone(),
                self.remote_lists.local_projects.clone(),
            )
        } else {
            (
                None,
                self.remote_lists
                    .projects
                    .get(env)
                    .cloned()
                    .unwrap_or_default(),
            )
        };
        SavedLists {
            version: SAVED_LISTS_VERSION,
            environment_id,
            projects,
            lists,
        }
    }

    pub(super) fn invalidate_local_lists(&mut self, cx: &mut Context<Self>) {
        self.sessions.clear_local();
        self.project_feeds.retain(|id, _| unscoped(id).0.is_some());
        self.remote_lists
            .held
            .retain(|id, _| unscoped(id).0.is_some());
        self.remote_lists
            .listing
            .retain(|id| unscoped(id).0.is_some());
        self.remote_lists.local_seeds = None;
        self.remote_lists.local_list_owner = None;
        self.remote_lists.clear_local_cache_state();
        self.remote_lists.dirty_gen.remove(LOCAL_KEY);
        self.remote_lists.due.remove(LOCAL_KEY);
        self.remote_lists.writing.remove(LOCAL_KEY);
        self.refresh_rail(cx);
    }

    pub(super) fn save_remote_lists(&mut self, env: &str, cx: &mut Context<Self>) {
        if env == LOCAL_KEY
            && !self
                .remote_lists
                .local_owned_by(self.environment_id.as_deref())
        {
            return;
        }
        let Some(directory) = directory(cx) else {
            return;
        };
        let generation = self
            .remote_lists
            .dirty_gen
            .entry(env.to_owned())
            .or_default();
        *generation = generation.wrapping_add(1);
        if self.remote_lists.due.contains_key(env) || self.remote_lists.writing.contains_key(env) {
            return;
        }
        self.schedule_remote_lists(env.to_owned(), directory, cx);
    }

    fn schedule_remote_lists(&mut self, saved: String, directory: PathBuf, cx: &mut Context<Self>) {
        if self.remote_lists.due.contains_key(&saved) {
            return;
        }
        let key = saved.clone();
        let due = cx.spawn(async move |workspace, cx| {
            cx.background_executor().timer(DISK_WRITE_DELAY).await;
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.remote_lists.due.remove(&saved);
                if workspace.remote_lists.writing.contains_key(&saved) {
                    return;
                }
                if saved == LOCAL_KEY
                    && !workspace
                        .remote_lists
                        .local_owned_by(workspace.environment_id.as_deref())
                {
                    return;
                }
                let snap_gen = workspace
                    .remote_lists
                    .dirty_gen
                    .get(&saved)
                    .copied()
                    .unwrap_or(0);
                workspace.write_remote_lists(saved, directory, snap_gen, cx);
            });
        });
        self.remote_lists.due.insert(key, due);
    }

    fn write_remote_lists(
        &mut self,
        env: String,
        directory: PathBuf,
        snap_gen: u64,
        cx: &mut Context<Self>,
    ) {
        if env == LOCAL_KEY
            && !self
                .remote_lists
                .local_owned_by(self.environment_id.as_deref())
        {
            return;
        }
        let path = if env == LOCAL_KEY {
            Ok(local_file(&directory))
        } else {
            file(&directory, &env)
        };
        let path = match path {
            Ok(path) => path,
            Err(problem) => {
                return self.report(problem);
            }
        };
        let (write_id, last_written, capacity) = match cx
            .default_global::<SavedListsIndex>()
            .claim_slot(path.clone())
        {
            SlotClaim::DeferOtherInFlight => {
                self.schedule_remote_lists(env, directory, cx);
                return;
            }
            SlotClaim::Claimed {
                write_id,
                last_written,
                capacity,
            } => (write_id, last_written, capacity),
        };
        self.remote_lists
            .writing
            .insert(env.clone(), (write_id, snap_gen));
        let saved = self.saved_lists(&env);
        let written_env_id = (env == LOCAL_KEY).then(|| self.environment_id.clone());
        let written = cx.background_spawn(async move {
            let mut writer = HashingWriter::with_capacity(capacity);
            let encoded = serde_json::to_writer(&mut writer, &saved)
                .map_err(|error| WriteFailure::other(error.to_string()));
            drop(saved);
            match encoded {
                Err(failure) => (directory, path, None, Err(failure)),
                Ok(()) => {
                    let (text, fp) = writer.finish();
                    if last_written == Some(fp) {
                        return (directory, path, Some(fp), Ok(()));
                    }
                    let outcome = write_bytes(&directory, &path, &text).map(|_| ());
                    (directory, path, Some(fp), outcome)
                }
            }
        });
        cx.spawn(async move |workspace, cx| {
            let (directory, path, fp, written) = written.await;
            let ok = written.is_ok();
            let still_valid = cx.update(|cx| {
                cx.default_global::<SavedListsIndex>()
                    .finish_write(&path, write_id, fp, ok)
            });
            let is_local = env == LOCAL_KEY;
            let updated = workspace.update(cx, |workspace, cx| {
                let active_matches = workspace
                    .remote_lists
                    .writing
                    .get(&env)
                    .is_some_and(|(active_id, _)| *active_id == write_id);
                let removed = active_matches
                    .then(|| workspace.remote_lists.writing.remove(&env))
                    .flatten();
                match removed {
                    Some((_, written_gen)) if still_valid => {
                        if ok && let Some(env_id) = written_env_id {
                            workspace.remote_lists.local_environment_id = env_id;
                        }
                        workspace.wrote_remote_lists(&env, &path, written, cx);
                        if ok
                            && workspace
                                .remote_lists
                                .dirty_gen
                                .get(&env)
                                .copied()
                                .unwrap_or(0)
                                != written_gen
                        {
                            workspace.schedule_remote_lists(env, directory, cx);
                        }
                    }
                    _ if is_local => {}
                    _ => workspace.delete_remote_lists(path.clone(), cx),
                }
            });
            if updated.is_err() && !still_valid && !is_local {
                cx.background_spawn(async move {
                    let _ = remove(&path);
                })
                .detach();
            }
        })
        .detach();
    }

    pub(super) fn wrote_remote_lists(
        &mut self,
        env: &str,
        path: &Path,
        written: Result<(), WriteFailure>,
        cx: &mut Context<Self>,
    ) {
        let key = remote_lists_key(env);
        match written {
            Ok(()) => self.saved(&key, cx),
            Err(failure) => self.save_failed(
                super::machine_states::storage::SaveFailure {
                    key,
                    title: "Couldn’t save machine lists".into(),
                    name: "Saved machine lists".into(),
                    reason: failure.reason,
                    path: Some(path.display().to_string()),
                    storage_full: failure.storage_full,
                },
                cx,
            ),
        }
    }

    fn delete_remote_lists(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let removed = cx.background_spawn(async move { remove(&path) });
        cx.spawn(async move |workspace, cx| {
            if let Err(problem) = removed.await {
                let _ = workspace.update(cx, |workspace, _| workspace.report(problem));
            }
        })
        .detach();
    }

    pub(super) fn sync_remote_lists(&mut self, peers: &[Peer], cx: &mut Context<Self>) {
        let Some(directory) = directory(cx) else {
            return;
        };
        let kept = peers
            .iter()
            .filter(|peer| peer.paired())
            .map(|peer| peer.environment_id.clone())
            .chain(
                self.machine_rows
                    .iter()
                    .map(|row| row.environment_id.clone()),
            )
            .collect::<HashSet<_>>();
        for env in &kept {
            if self.remotes.contains_key(env)
                || self.remote_lists.read.contains(env)
                || self.shows_machine(env)
            {
                continue;
            }
            self.remote_lists.read.insert(env.clone());
            self.read_remote_lists(env.clone(), &directory, cx);
        }
        let peers_listed = self.remote_lists.peers_listed
            || cx
                .try_global::<crate::machine_services::MachineServices>()
                .is_none();
        if !peers_listed || !self.remote_lists.machines_listed {
            return;
        }
        let shown = self
            .sessions
            .projects()
            .iter()
            .filter_map(|project| project.env.clone())
            .chain(self.remote_lists.read.iter().cloned())
            .chain(self.remote_lists.projects.keys().cloned())
            .filter(|env| !kept.contains(env))
            .collect::<HashSet<_>>();
        for env in shown {
            self.forget_remote_lists(&env, &directory, cx);
        }
        if !std::mem::replace(&mut self.remote_lists.swept, true) {
            self.sweep_remote_lists(directory, kept, cx);
        }
    }

    fn read_remote_lists(&mut self, env: String, directory: &Path, cx: &mut Context<Self>) {
        let path = match file(directory, &env) {
            Ok(path) => path,
            Err(problem) => return self.report(problem),
        };
        let read = cx.background_spawn(async move {
            let result = read_with_fingerprint(&path);
            (path, result)
        });
        cx.spawn(async move |workspace, cx| {
            let (path, read) = read.await;
            let _ = workspace.update(cx, |workspace, cx| match read {
                Ok(Some((saved, fp))) => {
                    cx.default_global::<SavedListsIndex>().note_read(path, fp);
                    workspace.restore_remote_lists(&env, saved, cx);
                }
                Ok(None) => {}
                Err(problem) => workspace.report(problem),
            });
        })
        .detach();
    }

    fn restore_remote_lists(&mut self, env: &str, saved: SavedLists, cx: &mut Context<Self>) {
        if !self.remote_lists.read.contains(env)
            || self.remotes.contains_key(env)
            || self.shows_machine(env)
        {
            return;
        }
        self.set_projects(Some(env), saved.projects, cx);
        for list in saved.lists {
            let id = list.project_id;
            let held = list
                .rows
                .iter()
                .map(|row| (unscoped(&row.id).1, row.revision));
            self.remote_lists.held.insert(
                id.clone(),
                HeldSessions::seeded(Some(env.to_owned()), list.build, held),
            );
            let restored = self
                .sessions
                .apply_snapshot(&id, SessionsListSnapshot::List(list.rows))
                .and_then(|()| self.sessions.seed_folders(&id, list.folders))
                .and_then(|()| {
                    self.sessions.apply_pins(
                        &id,
                        PinsView {
                            project_id: id.clone(),
                            session_ids: list.pins,
                        },
                    )
                });
            if let Err(problem) = restored {
                self.report(problem);
            }
        }
        self.refresh_rail(cx);
        cx.notify();
    }

    pub(super) fn forget_remote_lists(
        &mut self,
        env: &str,
        directory: &Path,
        cx: &mut Context<Self>,
    ) {
        self.saved(&remote_lists_key(env), cx);
        if self.shows_machine(env) {
            self.set_projects(Some(env), Vec::new(), cx);
        }
        self.remote_lists.read.remove(env);
        self.remote_lists.projects.remove(env);
        self.remote_lists.dirty_gen.remove(env);
        self.remote_lists.due.remove(env);
        self.remote_lists.writing.remove(env);
        self.remote_lists
            .held
            .retain(|id, _| unscoped(id).0.as_deref() != Some(env));
        match file(directory, env) {
            Ok(path) => {
                cx.default_global::<SavedListsIndex>().forget(&path);
                self.delete_remote_lists(path, cx);
            }
            Err(problem) => self.report(problem),
        }
        self.refresh_rail(cx);
    }

    fn sweep_remote_lists(
        &mut self,
        directory: PathBuf,
        kept: HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        let swept = cx.background_spawn(async move { sweep(&directory, &kept) });
        cx.spawn(async move |workspace, cx| {
            let problems = swept.await;
            let _ = workspace.update(cx, |workspace, _| {
                for problem in problems {
                    workspace.report(problem);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
#[path = "remote_lists_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "remote_lists_perf_tests.rs"]
mod perf_tests;

#[cfg(test)]
#[path = "remote_lists_ownership_tests.rs"]
mod ownership_tests;

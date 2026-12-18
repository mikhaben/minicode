use std::collections::{BTreeSet, HashSet};
use std::panic;

use async_trait::async_trait;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::Value;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use super::error::OrganizationError;
use super::projects::NEW_SORT;
use super::{read, write};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{LimitExceeded, LogCause};
use minicode_platform::store::Store;
use minicode_protocol::history::{
    FoldersReorderParams, FoldersState, FoldersTopic, FoldersTopicParams, SessionFolder,
};
use minicode_protocol::{AppId, EndReason};
use minicode_runtime::{
    CallContext, Events, TopicHandler, TopicItem, TopicStep, TopicStream, topic_params,
};
use minicode_sessions::ports::SessionDeletions;

const COLORS: u32 = 8;
const SAFE_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FoldersWake(pub Option<String>);

#[derive(Clone)]
pub struct Folders {
    store: Store,
    wakes: Events<FoldersWake>,
}

impl Folders {
    pub(crate) fn new(store: Store) -> Folders {
        Folders {
            store,
            wakes: Events::new(),
        }
    }

    pub(crate) fn wake(&self, project_id: Option<String>) {
        self.wakes.publish(FoldersWake(project_id));
    }

    pub async fn list(
        &self,
        app: AppId,
        project_id: &str,
    ) -> Result<Vec<SessionFolder>, BackendError> {
        Ok(self.state(app, project_id).await?.folders)
    }

    async fn state(&self, app: AppId, project_id: &str) -> Result<FoldersState, OrganizationError> {
        let project_id = project_id.to_owned();
        read(&self.store, move |conn| {
            state(conn, app.as_str(), &project_id)
        })
        .await
    }

    pub async fn upsert(
        &self,
        app: AppId,
        folder: SessionFolder,
    ) -> Result<FoldersState, BackendError> {
        let folder = valid(folder)?;
        let project_id = folder.project_id.clone();
        let state = self
            .change(project_id, move |tx| {
                upsert_in(tx, app.as_str(), &folder)?;
                Ok((changed(tx, app.as_str(), &folder.project_id)?, true))
            })
            .await?;
        Ok(state)
    }

    pub async fn delete(
        &self,
        app: AppId,
        project_id: &str,
        folder_id: &str,
    ) -> Result<FoldersState, BackendError> {
        let (project, folder) = (project_id.to_owned(), folder_id.to_owned());
        let state = self
            .change(project_id.to_owned(), move |tx| {
                check_project(tx, &project)?;
                let app = app.as_str();
                match folder_project(tx, app, &folder)? {
                    None => Ok((state(tx, app, &project)?, false)),
                    Some(owner) if owner != project => {
                        Err(OrganizationError::FolderInOtherProject(folder))
                    }
                    Some(_) => {
                        tx.prepare_cached(
                            "DELETE FROM organization_folders WHERE app = ?1 AND id = ?2",
                        )?
                        .execute([app, &folder])?;
                        Ok((changed(tx, app, &project)?, true))
                    }
                }
            })
            .await?;
        Ok(state)
    }

    pub(crate) async fn reorder(
        &self,
        app: AppId,
        params: FoldersReorderParams,
    ) -> Result<FoldersState, BackendError> {
        let FoldersReorderParams {
            project_id,
            folder_id,
            session_ids,
            expected_revision,
            ..
        } = params;
        Ok(self
            .change(project_id.clone(), move |tx| {
                let app = app.as_str();
                let current = state(tx, app, &project_id)?;
                let folder = match current.folders.iter().find(|folder| folder.id == folder_id) {
                    Some(folder) => folder,
                    None if folder_project(tx, app, &folder_id)?.is_some() => {
                        return Err(OrganizationError::FolderInOtherProject(folder_id));
                    }
                    None => return Err(OrganizationError::FolderNotFound(folder_id)),
                };
                if current.revision != expected_revision {
                    return Err(OrganizationError::StaleFolderRevision {
                        expected: expected_revision,
                        current: current.revision,
                    });
                }
                if folder.session_ids == session_ids {
                    return Ok((current, false));
                }
                let requested: HashSet<&str> = session_ids.iter().map(String::as_str).collect();
                if requested.len() != session_ids.len()
                    || requested.len() != folder.session_ids.len()
                    || folder
                        .session_ids
                        .iter()
                        .any(|id| !requested.contains(id.as_str()))
                {
                    return Err(OrganizationError::InvalidParams(
                        "folder reorder requires each existing member exactly once".to_owned(),
                    ));
                }
                let mut update = tx.prepare_cached(
                    "UPDATE organization_folder_members SET sort = ?1 \
                     WHERE app = ?2 AND folder_id = ?3 AND session_id = ?4",
                )?;
                for (sort, session_id) in session_ids.iter().enumerate() {
                    update.execute(params![sort as i64, app, folder_id, session_id])?;
                }
                Ok((changed(tx, app, &project_id)?, true))
            })
            .await?)
    }

    pub async fn assign(
        &self,
        app: AppId,
        project_id: &str,
        session_id: &str,
        folder_id: Option<&str>,
        sort: Option<i64>,
    ) -> Result<(), BackendError> {
        if session_id.is_empty() {
            return Err(OrganizationError::InvalidParams(
                "a session needs an id to be assigned".to_owned(),
            )
            .into());
        }
        if let Some(sort) = sort
            && !(-SAFE_INTEGER..=SAFE_INTEGER).contains(&sort)
        {
            return Err(OrganizationError::InvalidParams(format!(
                "a member's sort is an integer from -{SAFE_INTEGER} to {SAFE_INTEGER}"
            ))
            .into());
        }
        let (project, session) = (project_id.to_owned(), session_id.to_owned());
        let folder = folder_id.map(str::to_owned);
        self.change(project_id.to_owned(), move |tx| {
            check_project(tx, &project)?;
            let moved = assign_in(
                tx,
                app.as_str(),
                &project,
                &session,
                folder.as_deref(),
                sort,
            )?;
            Ok(((), moved))
        })
        .await?;
        Ok(())
    }

    async fn change<T, F>(&self, project_id: String, job: F) -> Result<T, OrganizationError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<(T, bool), OrganizationError> + Send + 'static,
        T: Send + 'static,
    {
        let (store, folders) = (self.store.clone(), self.clone());
        let task = tokio::spawn(async move {
            let (value, changed) = write(&store, job).await?;
            if changed {
                folders.wake(Some(project_id));
            }
            Ok(value)
        });
        match task.await {
            Ok(result) => result,
            Err(error) if error.is_panic() => panic::resume_unwind(error.into_panic()),
            Err(_) => Err(OrganizationError::Stopping),
        }
    }
}

impl SessionDeletions for Folders {
    fn deleted(&self, tx: &Transaction<'_>, members: &[String]) -> Result<(), rusqlite::Error> {
        let mut touched = BTreeSet::new();
        let mut held = tx.prepare_cached(
            "SELECT m.app, f.project_id FROM organization_folder_members m \
             JOIN organization_folders f ON f.app = m.app AND f.id = m.folder_id \
             WHERE m.session_id = ?1",
        )?;
        for member in members {
            let rows = held.query_map([member], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                touched.insert(row?);
            }
            tx.prepare_cached("DELETE FROM organization_folder_members WHERE session_id = ?1")?
                .execute([member])?;
        }
        for (app, project_id) in &touched {
            prune(tx, app, project_id)?;
            bump(tx, app, project_id)?;
        }
        Ok(())
    }
}

fn state(
    conn: &Connection,
    app: &str,
    project_id: &str,
) -> Result<FoldersState, OrganizationError> {
    check_project(conn, project_id)?;
    let revision: i64 = conn
        .prepare_cached(
            "SELECT folders_revision FROM organization_projects WHERE app = ?1 AND project_id = ?2",
        )?
        .query_row([app, project_id], |row| row.get(0))
        .optional()?
        .unwrap_or(0);
    let mut folders: Vec<SessionFolder> = conn
        .prepare_cached(
            "SELECT id, name, color_index, custom_color, collapsed, sort FROM organization_folders \
             WHERE app = ?1 AND project_id = ?2 ORDER BY sort, id",
        )?
        .query_map([app, project_id], |row| {
            Ok(SessionFolder {
                id: row.get(0)?,
                project_id: project_id.to_owned(),
                name: row.get(1)?,
                color_index: row.get(2)?,
                custom_color: row.get(3)?,
                collapsed: row.get(4)?,
                sort: row.get(5)?,
                session_ids: Vec::new(),
            })
        })?
        .collect::<Result<_, _>>()?;
    let mut members = conn.prepare_cached(
        "SELECT session_id FROM organization_folder_members WHERE app = ?1 AND folder_id = ?2 \
         ORDER BY sort, session_id",
    )?;
    for folder in &mut folders {
        folder.session_ids = members
            .query_map([app, &folder.id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
    }
    Ok(FoldersState {
        revision: revision as u64,
        folders,
    })
}

fn changed(
    tx: &Transaction<'_>,
    app: &str,
    project_id: &str,
) -> Result<FoldersState, OrganizationError> {
    bump(tx, app, project_id)?;
    state(tx, app, project_id)
}

fn bump(tx: &Transaction<'_>, app: &str, project_id: &str) -> Result<(), rusqlite::Error> {
    tx.prepare_cached(&format!(
        "INSERT INTO organization_projects (app, project_id, listed, sort, folders_revision) \
         SELECT ?1, id, 0, {NEW_SORT}, 1 FROM projects WHERE id = ?2 \
         ON CONFLICT (app, project_id) DO UPDATE SET folders_revision = folders_revision + 1"
    ))?
    .execute([app, project_id])?;
    Ok(())
}

fn assign_in(
    tx: &Transaction<'_>,
    app: &str,
    project_id: &str,
    session_id: &str,
    folder_id: Option<&str>,
    sort: Option<i64>,
) -> Result<bool, OrganizationError> {
    check_session(tx, app, project_id, session_id)?;
    if let Some(folder_id) = folder_id {
        match folder_project(tx, app, folder_id)? {
            None => return Err(OrganizationError::FolderNotFound(folder_id.to_owned())),
            Some(owner) if owner != project_id => {
                return Err(OrganizationError::FolderInOtherProject(
                    folder_id.to_owned(),
                ));
            }
            Some(_) => {}
        }
        let member = tx
            .prepare_cached(
                "SELECT 1 FROM organization_folder_members \
                 WHERE app = ?1 AND folder_id = ?2 AND session_id = ?3",
            )?
            .exists(params![app, folder_id, session_id])?;
        if member && sort.is_none() {
            return Ok(false);
        }
    }
    let placed = place(tx, app, project_id, session_id, folder_id, sort)?;
    let pruned = prune(tx, app, project_id)?;
    let moved = placed || pruned;
    if moved {
        bump(tx, app, project_id)?;
    }
    Ok(moved)
}

fn upsert_in(
    tx: &Transaction<'_>,
    app: &str,
    folder: &SessionFolder,
) -> Result<(), OrganizationError> {
    let project_id = folder.project_id.as_str();
    check_project(tx, project_id)?;
    if folder_project(tx, app, &folder.id)?.is_some_and(|owner| owner != project_id) {
        return Err(OrganizationError::FolderInOtherProject(folder.id.clone()));
    }
    for session_id in &folder.session_ids {
        check_session(tx, app, project_id, session_id)?;
    }
    tx.prepare_cached(
        "INSERT INTO organization_folders (app, id, project_id, name, color_index, \
         custom_color, collapsed, sort) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
         ON CONFLICT (app, id) DO UPDATE SET name = excluded.name, \
         color_index = excluded.color_index, custom_color = excluded.custom_color, \
         collapsed = excluded.collapsed, sort = excluded.sort",
    )?
    .execute(params![
        app,
        folder.id,
        project_id,
        folder.name,
        folder.color_index,
        folder.custom_color,
        folder.collapsed,
        folder.sort
    ])?;
    tx.prepare_cached("DELETE FROM organization_folder_members WHERE app = ?1 AND folder_id = ?2")?
        .execute([app, &folder.id])?;
    let mut seen = HashSet::new();
    let members = folder
        .session_ids
        .iter()
        .filter(|session_id| seen.insert(session_id.as_str()));
    for (sort, session_id) in members.enumerate() {
        place(
            tx,
            app,
            project_id,
            session_id,
            Some(&folder.id),
            Some(sort as i64),
        )?;
    }
    prune(tx, app, project_id)?;
    Ok(())
}

fn place(
    tx: &Transaction<'_>,
    app: &str,
    project_id: &str,
    session_id: &str,
    folder_id: Option<&str>,
    sort: Option<i64>,
) -> Result<bool, OrganizationError> {
    let removed = tx
        .prepare_cached(
            "DELETE FROM organization_folder_members WHERE app = ?1 AND session_id = ?2 \
             AND folder_id IN \
             (SELECT id FROM organization_folders WHERE app = ?1 AND project_id = ?3)",
        )?
        .execute(params![app, session_id, project_id])?;
    let Some(folder_id) = folder_id else {
        return Ok(removed > 0);
    };
    let sort = match sort {
        Some(sort) => sort,
        None => {
            let next: i64 = tx
                .prepare_cached(
                    "SELECT COALESCE(MAX(sort), -1) + 1 FROM organization_folder_members \
                     WHERE app = ?1 AND folder_id = ?2",
                )?
                .query_row([app, folder_id], |row| row.get(0))?;
            if next > SAFE_INTEGER {
                return Err(OrganizationError::Limit {
                    sentence: "The folder has no room after its last member.".to_owned(),
                    limit: LimitExceeded {
                        name: "folder_member_sort",
                        limit: SAFE_INTEGER as u64,
                        actual: next as u64,
                    },
                });
            }
            next
        }
    };
    tx.prepare_cached(
        "INSERT INTO organization_folder_members (app, folder_id, session_id, sort) \
         VALUES (?1, ?2, ?3, ?4)",
    )?
    .execute(params![app, folder_id, session_id, sort])?;
    Ok(true)
}

fn prune(tx: &Transaction<'_>, app: &str, project_id: &str) -> Result<bool, rusqlite::Error> {
    let pruned = tx
        .prepare_cached(
            "DELETE FROM organization_folders AS f WHERE app = ?1 AND project_id = ?2 \
             AND NOT EXISTS (SELECT 1 FROM organization_folder_members m \
             WHERE m.app = f.app AND m.folder_id = f.id)",
        )?
        .execute([app, project_id])?;
    Ok(pruned > 0)
}

fn folder_project(
    conn: &Connection,
    app: &str,
    folder_id: &str,
) -> Result<Option<String>, OrganizationError> {
    Ok(conn
        .prepare_cached("SELECT project_id FROM organization_folders WHERE app = ?1 AND id = ?2")?
        .query_row([app, folder_id], |row| row.get(0))
        .optional()?)
}

pub(crate) fn check_project(conn: &Connection, project_id: &str) -> Result<(), OrganizationError> {
    let known = conn
        .prepare_cached("SELECT 1 FROM projects WHERE id = ?1")?
        .exists([project_id])?;
    if known {
        Ok(())
    } else {
        Err(OrganizationError::ProjectNotFound(project_id.to_owned()))
    }
}

fn check_session(
    conn: &Connection,
    app: &str,
    project_id: &str,
    session_id: &str,
) -> Result<(), OrganizationError> {
    let owner: Option<String> = conn
        .prepare_cached("SELECT project_id FROM sessions WHERE id = ?1 AND app = ?2")?
        .query_row([session_id, app], |row| row.get(0))
        .optional()?;
    match owner {
        Some(owner) if owner != project_id => Err(OrganizationError::SessionInOtherProject(
            session_id.to_owned(),
        )),
        _ => Ok(()),
    }
}

fn valid(mut folder: SessionFolder) -> Result<SessionFolder, OrganizationError> {
    let invalid = |message: String| Err(OrganizationError::InvalidParams(message));
    if folder.id.is_empty() || folder.project_id.is_empty() {
        return invalid("a folder needs an id and a projectId".to_owned());
    }
    folder.name = folder.name.trim().to_owned();
    if folder.name.is_empty() {
        return Err(OrganizationError::BlankFolderName);
    }
    if !(-SAFE_INTEGER..=SAFE_INTEGER).contains(&folder.sort) {
        return invalid(format!(
            "a folder's sort is an integer from -{SAFE_INTEGER} to {SAFE_INTEGER}"
        ));
    }
    if let Some(color) = folder.color_index
        && !(1..=COLORS).contains(&color)
    {
        return invalid(format!("colorIndex is 1 to {COLORS}, not {color}"));
    }
    if let Some(color) = &folder.custom_color {
        let hex = color.strip_prefix('#').unwrap_or_default();
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return invalid(format!("customColor is #rrggbb, not {color:?}"));
        }
        folder.custom_color = Some(color.to_ascii_lowercase());
        folder.color_index = None;
    }
    if folder.session_ids.iter().any(String::is_empty) {
        return invalid("a folder's sessionIds holds an empty id".to_owned());
    }
    Ok(folder)
}

pub(crate) struct FoldersHandler {
    pub folders: Folders,
}

#[async_trait]
impl TopicHandler for FoldersHandler {
    async fn open(
        &self,
        ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let FoldersTopicParams { project_id, app } = topic_params::<FoldersTopic>(params)?;
        let app = ctx.owner(app.as_ref())?;
        let wakes = self.folders.wakes.subscribe();
        let state = self.folders.state(app, &project_id).await?;
        let first = item(&state)?;
        let stream = FoldersStream {
            folders: self.folders.clone(),
            wakes,
            app,
            project_id,
            revision: state.revision,
        };
        Ok((first, Box::new(stream)))
    }
}

struct FoldersStream {
    folders: Folders,
    wakes: Receiver<FoldersWake>,
    app: AppId,
    project_id: String,
    revision: u64,
}

#[async_trait]
impl TopicStream for FoldersStream {
    async fn next(&mut self) -> Option<TopicStep> {
        loop {
            if !self.changed().await {
                return None;
            }
            match self.folders.state(self.app, &self.project_id).await {
                Ok(state) if state.revision > self.revision => {
                    self.revision = state.revision;
                    return Some(match item(&state) {
                        Ok(item) => TopicStep::Event(item),
                        Err(error) => failed(&self.project_id, &error),
                    });
                }
                Ok(_) => {}
                Err(OrganizationError::ProjectNotFound(_)) => {
                    return Some(TopicStep::End {
                        reason: EndReason::NotFound,
                        resume_cursor: None,
                    });
                }
                Err(error) => return Some(failed(&self.project_id, &error)),
            }
        }
    }
}

impl FoldersStream {
    async fn changed(&mut self) -> bool {
        loop {
            match self.wakes.recv().await {
                Ok(FoldersWake(Some(project_id))) if project_id != self.project_id => {}
                Ok(_) | Err(RecvError::Lagged(_)) => break,
                Err(RecvError::Closed) => return false,
            }
        }
        loop {
            match self.wakes.try_recv() {
                Ok(_) | Err(TryRecvError::Lagged(_)) => {}
                Err(TryRecvError::Empty | TryRecvError::Closed) => return true,
            }
        }
    }
}

fn item(state: &FoldersState) -> Result<TopicItem, BackendError> {
    let data = serde_json::to_value(state).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode the folders: {error}"),
        )
    })?;
    Ok(TopicItem {
        data: data.into(),
        cursor: state.revision.to_string(),
    })
}

fn failed(project_id: &str, error: &dyn LogCause) -> TopicStep {
    tracing::warn!(
        event = "organization.subscription_failed",
        subject = project_id,
        error_kind = %error.cause(),
        "a folders subscription failed"
    );
    TopicStep::End {
        reason: EndReason::Failed,
        resume_cursor: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> SessionFolder {
        SessionFolder {
            id: "f".to_owned(),
            project_id: "p".to_owned(),
            name: " Red ".to_owned(),
            collapsed: false,
            sort: 0,
            color_index: Some(3),
            custom_color: Some("#AA00ff".to_owned()),
            session_ids: vec!["a".to_owned()],
        }
    }

    #[test]
    fn a_folder_is_stored_trimmed_with_one_lowercase_color() {
        let stored = valid(folder()).unwrap();
        assert_eq!(stored.name, "Red");
        assert_eq!(
            (stored.color_index, stored.custom_color.as_deref()),
            (None, Some("#aa00ff"))
        );
        let palette = valid(SessionFolder {
            custom_color: None,
            ..folder()
        })
        .unwrap();
        assert_eq!(palette.color_index, Some(3));
        for bad in [
            SessionFolder {
                name: " \n".to_owned(),
                ..folder()
            },
            SessionFolder {
                custom_color: None,
                color_index: Some(9),
                ..folder()
            },
            SessionFolder {
                custom_color: None,
                color_index: Some(0),
                ..folder()
            },
            SessionFolder {
                custom_color: Some("#12345".to_owned()),
                ..folder()
            },
            SessionFolder {
                custom_color: Some("red".to_owned()),
                ..folder()
            },
            SessionFolder {
                sort: SAFE_INTEGER + 1,
                ..folder()
            },
            SessionFolder {
                session_ids: vec![String::new()],
                ..folder()
            },
        ] {
            let error = valid(bad.clone()).unwrap_err();
            assert_eq!(error.code(), ErrorCode::BadRequest, "{bad:?}: {error}");
        }
    }
}

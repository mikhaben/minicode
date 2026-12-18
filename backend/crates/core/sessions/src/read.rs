use super::history;
use super::store::SessionStore;
use minicode_kernel::SessionId;
use minicode_kernel::error::BackendError;
use minicode_platform::store::Store;
use minicode_protocol::AppId;
use minicode_protocol::sessions::{HostProject, HostSession, HostSessionSummary, LinkedWorkItem};

pub async fn session(
    store: &Store,
    owner: AppId,
    id: &SessionId,
) -> Result<Option<HostSession>, BackendError> {
    Ok(session_any_app(store, id)
        .await?
        .filter(|session| session.app == owner))
}

pub async fn session_any_app(
    store: &Store,
    id: &SessionId,
) -> Result<Option<HostSession>, BackendError> {
    let id = id.0.clone();
    Ok(SessionStore::read(store, move |conn| SessionStore::find(conn, &id)).await?)
}

pub async fn summary(
    store: &Store,
    owner: AppId,
    id: &SessionId,
) -> Result<Option<HostSessionSummary>, BackendError> {
    let id = id.0.clone();
    Ok(SessionStore::read(store, move |conn| {
        if SessionStore::app(conn, &id)? != Some(owner) {
            return Ok(None);
        }
        SessionStore::summary(conn, &id)
    })
    .await?)
}

pub async fn app(store: &Store, id: &SessionId) -> Result<Option<AppId>, BackendError> {
    let id = id.0.clone();
    Ok(SessionStore::read(store, move |conn| SessionStore::app(conn, &id)).await?)
}

pub async fn summary_any_app(
    store: &Store,
    id: &SessionId,
) -> Result<Option<HostSessionSummary>, BackendError> {
    let id = id.0.clone();
    Ok(SessionStore::read(store, move |conn| SessionStore::summary(conn, &id)).await?)
}

pub async fn project(store: &Store, id: &str) -> Result<HostProject, BackendError> {
    let id = id.to_owned();
    Ok(SessionStore::read(store, move |conn| SessionStore::project(conn, &id)).await?)
}

pub async fn linked(
    store: &Store,
    owner: AppId,
    item: Option<LinkedWorkItem>,
) -> Result<Vec<HostSessionSummary>, BackendError> {
    Ok(history::linked(store, owner, item).await?)
}

pub async fn waiting_any_app(store: &Store) -> Result<Vec<String>, BackendError> {
    Ok(SessionStore::read(store, |conn| {
        let mut waiting = Vec::new();
        for project in SessionStore::projects(conn)? {
            for summary in SessionStore::summaries_any_app(conn, &project.id)? {
                if summary.needs_input {
                    waiting.push(summary.id);
                }
            }
        }
        Ok(waiting)
    })
    .await?)
}

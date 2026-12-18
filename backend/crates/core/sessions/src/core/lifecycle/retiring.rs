use std::collections::HashSet;
use std::sync::PoisonError;

use super::super::super::delete::subtree;
use super::super::super::errors::SessionError;
use super::super::super::ports::AgentLedger;
use super::super::super::store::SessionStore;
use super::super::SessionCoreHandle;
use super::{Receipt, Retired, Retiring};
use minicode_kernel::SessionId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::AppId;
use minicode_protocol::automations::{AUTOMATION_ATTRIBUTES, RUN_AUTOMATION_ID};
use minicode_runtime::receipts;

#[derive(Debug, Default)]
pub(crate) struct Ids {
    members: HashSet<String>,
    unannounced: HashSet<String>,
}

impl Retiring {
    pub(crate) fn contains(&self, id: &str) -> bool {
        self.lock().members.contains(id)
    }

    pub(super) fn insert(&self, ids: &[String]) {
        self.lock().members.extend(ids.iter().cloned());
    }

    pub(super) fn remove(&self, ids: &[String]) {
        let mut retiring = self.lock();
        for id in ids {
            retiring.members.remove(id);
        }
    }

    pub(super) fn unannounced(&self, id: &str) -> bool {
        self.lock().unannounced.contains(id)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Ids> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SessionCoreHandle {
    pub async fn delete_unannounced(&self, id: &SessionId) -> Result<(), BackendError> {
        self.retiring.lock().unannounced.insert(id.0.clone());
        let deleted = self.delete_session(id).await;
        self.retiring.lock().unannounced.remove(&id.0);
        deleted
    }

    pub async fn discard_unstarted_session(
        &self,
        id: &SessionId,
        automation_id: &str,
    ) -> Result<(), BackendError> {
        let (session, automation) = (id.0.clone(), automation_id.to_owned());
        let unstarted = SessionStore::read(&self.store, move |conn| {
            unstarted_run_session(conn, &session, &automation)
        })
        .await?;
        if !unstarted {
            tracing::warn!(
                event = "sessions.delete", subsystem = "sessions", outcome = "refused",
                session = %id.0, automation = automation_id,
                "a session that is not an unstarted run session of this automation is not discarded"
            );
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!(
                    "Session {} is not an unstarted run session of automation {automation_id}",
                    id.0
                ),
            )
            .with_reason("not_an_unstarted_run_session"));
        }
        self.delete_unannounced(id).await
    }
}

fn unstarted_run_session(
    conn: &rusqlite::Connection,
    session: &str,
    automation: &str,
) -> Result<bool, SessionError> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM sessions JOIN session_attributes \
             ON session_attributes.session_id = sessions.id WHERE sessions.id = ?1 \
             AND sessions.has_user_message = 0 AND sessions.turn_block_id IS NULL \
             AND session_attributes.namespace = ?2 AND session_attributes.key = ?3 \
             AND session_attributes.value = ?4",
        )?
        .exists(rusqlite::params![
            session,
            AUTOMATION_ATTRIBUTES,
            RUN_AUTOMATION_ID,
            automation
        ])?)
}

pub(super) fn admit_deletion(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
    owner: Option<AppId>,
    project_id: Option<&str>,
    receipt: Option<&Receipt>,
    agents: Option<&dyn AgentLedger>,
) -> Result<Retired, SessionError> {
    if let Some(receipt) = receipt
        && let Some(result) = receipts::lookup(tx, &receipt.command_id, &receipt.signature)?
    {
        return Ok(Retired::Replayed(result));
    }
    let row: Option<(String, String)> = rusqlite::OptionalExtension::optional(tx.query_row(
        "SELECT project_id, app FROM sessions WHERE id = ?1",
        [session_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ))?;
    let project = row
        .filter(|(_, app)| owner.is_none_or(|owner| owner.as_str() == app))
        .map(|(project, _)| project)
        .ok_or_else(|| SessionError::SessionNotFound(session_id.to_owned()))?;
    if project_id.is_some_and(|expected| expected != project) {
        return Err(SessionError::SessionInOtherProject(session_id.to_owned()));
    }
    Ok(Retired::Members(subtree(tx, session_id, agents)?))
}

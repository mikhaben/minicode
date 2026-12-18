use minicode_kernel::LogCause;
use minicode_kernel::error::BackendError;
use minicode_protocol::AppId;
use minicode_protocol::settings::FallbackModel;
use rusqlite::Transaction;

use super::super::{SessionCore, SessionCoreHandle};
use crate::delete::subtree;
use crate::ports::{AfterCommit, AutomationDeliveries, PausedDeliveries};
use crate::store::SessionStore;

impl SessionCoreHandle {
    pub(crate) async fn subtree(&self, id: &str) -> Result<Vec<String>, BackendError> {
        let (root, agents) = (id.to_owned(), self.deps.agents.clone());
        let members = SessionStore::read(&self.store, move |conn| {
            subtree(conn, &root, agents.as_deref())
        })
        .await?;
        Ok(members)
    }
}

impl SessionCoreHandle {
    pub(crate) async fn retire_failed(&self, members: &[String]) {
        let Some(deliveries) = self.deps.deliveries.clone() else {
            return;
        };
        let members = members.to_vec();
        let ended = SessionStore::write(&self.store, move |tx| {
            Ok(deliveries.retire_failed(tx, &members)?)
        })
        .await;
        match ended {
            Ok(wake) => woken(wake),
            Err(error) => tracing::warn!(
                error_kind = %BackendError::from(error).cause(),
                event = "sessions.delete",
                subsystem = "sessions",
                outcome = "error",
                "the runs of a retire that did not commit stay running"
            ),
        }
    }
}

impl SessionCore {
    pub(in crate::core) async fn session_fallbacks(&self, session_id: &str) -> Vec<FallbackModel> {
        let own = self
            .state
            .sessions
            .get(session_id)
            .map(|state| state.value.session.fallback_models.clone())
            .unwrap_or_default();
        match own.is_empty() {
            true => self.machine_fallbacks(session_id).await,
            false => own,
        }
    }
}

pub(super) fn pause(
    deliveries: Option<&dyn AutomationDeliveries>,
    tx: &Transaction<'_>,
    app: AppId,
    sessions: &[String],
    confirmed: bool,
) -> Result<PausedDeliveries, rusqlite::Error> {
    match deliveries {
        Some(deliveries) => deliveries.pause_into(tx, app, sessions, confirmed),
        None => Ok((Vec::new(), None)),
    }
}

pub(super) fn woken(wake: Option<AfterCommit>) {
    if let Some(wake) = wake {
        wake();
    }
}

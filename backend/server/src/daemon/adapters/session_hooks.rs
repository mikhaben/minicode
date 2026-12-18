use std::sync::Arc;

use rusqlite::{Connection, Transaction};

use minicode_protocol::AppId;
use minicode_sessions::errors::SessionError;
use minicode_sessions::ports::{AutoArchiveKeep, SessionDeletions};

pub(crate) struct KeptByAny(pub Vec<Arc<dyn AutoArchiveKeep>>);

impl AutoArchiveKeep for KeptByAny {
    fn kept(
        &self,
        conn: &Connection,
        app: AppId,
        session_ids: &[String],
    ) -> Result<bool, SessionError> {
        for keep in &self.0 {
            if keep.kept(conn, app, session_ids)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

pub(crate) struct EveryDeletion(pub Vec<Arc<dyn SessionDeletions>>);

impl SessionDeletions for EveryDeletion {
    fn deleting(&self, tx: &Transaction<'_>, members: &[String]) -> Result<(), rusqlite::Error> {
        self.0
            .iter()
            .try_for_each(|deletions| deletions.deleting(tx, members))
    }

    fn deleted(&self, tx: &Transaction<'_>, members: &[String]) -> Result<(), rusqlite::Error> {
        self.0
            .iter()
            .try_for_each(|deletions| deletions.deleted(tx, members))
    }
}

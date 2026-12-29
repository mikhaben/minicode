use std::collections::HashSet;

use futures::FutureExt;
use rusqlite::{Connection, OptionalExtension, Transaction};

use super::command::id;
use super::core::SessionCoreHandle;
use super::core::lifecycle::{Receipt, Retired};
use super::errors::SessionError;
use super::ports::{AgentLedger, Deletion, SessionDeletions};
use minicode_kernel::error::BackendError;
use minicode_kernel::{CommandId, SessionId};
use minicode_platform::store::StoreError;
use minicode_protocol::sessions::{SessionDeleteParams, SessionDeleteResult, SessionsDelete};
use minicode_protocol::{AppId, Method};
use minicode_runtime::Admitted;
use minicode_runtime::blobs::{BlobId, BlobOwner, BlobStore};
use minicode_runtime::receipts::signature;

pub(crate) fn subtree(
    conn: &Connection,
    id: &str,
    agents: Option<&dyn AgentLedger>,
) -> Result<Vec<String>, SessionError> {
    let Some(agents) = agents else {
        return Ok(vec![id.to_owned()]);
    };
    let mut members = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![id.to_owned()];
    while let Some(member) = stack.pop() {
        if !seen.insert(member.clone()) {
            continue;
        }
        let below = agents.children(conn, &member)?;
        stack.extend(below.into_iter().rev());
        members.push(member);
    }
    Ok(members)
}

pub(crate) struct Removed {
    pub id: String,
    pub project_id: String,
    pub app: AppId,
    pub revision: u64,
}

pub(crate) struct Deleted {
    pub removed: Vec<Removed>,
    pub orphans: Vec<BlobId>,
}

pub(crate) fn delete_rows(
    tx: &Transaction<'_>,
    members: &[String],
    blobs: &dyn BlobStore,
    agents: Option<&dyn AgentLedger>,
    deletions: Option<&dyn SessionDeletions>,
    deletion: Option<&Deletion>,
) -> Result<Deleted, SessionError> {
    let mut removed = Vec::new();
    let mut orphans = Vec::new();
    if let Some(deletions) = deletions {
        deletions.deleting(tx, members)?;
    }
    if let (Some(agents), Some(deletion)) = (agents, deletion) {
        agents.deleting(tx, members, deletion)?;
    }
    let mut affected = members.to_vec();
    for member in members {
        if let Some(agents) = agents
            && let Some(parent) = agents
                .creation(tx, member)?
                .and_then(|creation| creation.parent_id)
            && !affected.contains(&parent)
        {
            affected.push(parent);
        }
        let (project_id, app, revision): (String, String, i64) = tx
            .prepare_cached("SELECT project_id, app, revision FROM sessions WHERE id = ?1")?
            .query_row([member], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .optional()?
            .ok_or_else(|| SessionError::SessionNotFound(member.clone()))?;
        tx.prepare_cached("DELETE FROM sessions WHERE id = ?1")?
            .execute([member])?;
        let owner = BlobOwner::Session(SessionId(member.clone()));
        orphans.extend(blobs.unbind(tx, &owner, None)?);
        removed.push(Removed {
            id: member.clone(),
            project_id,
            app: app.parse().map_err(|error| {
                SessionError::Store(StoreError::Decode {
                    what: format!("the app of session {member}: {error}"),
                })
            })?,
            revision: revision as u64,
        });
    }
    if let Some(deletions) = deletions {
        deletions.deleted(tx, members)?;
    }
    if let Some(agents) = agents {
        agents.deleted(tx, &affected)?;
    }
    Ok(Deleted { removed, orphans })
}

pub(crate) async fn admit(
    core: &SessionCoreHandle,
    owner: AppId,
    command_id: CommandId,
    mut params: SessionDeleteParams,
) -> Result<Admitted<SessionDeleteResult>, BackendError> {
    params.app = Some(owner);
    id(&params.project_id, "project id", "project_id_chars")?;
    id(&params.session_id, "session id", "session_id_chars")?;
    let receipt = Receipt {
        command_id,
        signature: signature(SessionsDelete::NAME, &params),
    };
    let retired = core
        .retire(
            &params.session_id,
            Some(owner),
            Some(&params.project_id),
            Some(&receipt),
        )
        .await?;
    let members = match retired {
        Retired::Replayed(result) => return Ok(Admitted::Done(result)),
        Retired::Members(members) => members,
    };
    let core = core.clone();
    Ok(Admitted::Effect(
        async move {
            core.delete_retired(&params.session_id, members, Some(receipt))
                .await
        }
        .boxed(),
    ))
}

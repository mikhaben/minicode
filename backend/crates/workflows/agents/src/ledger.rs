use std::collections::HashMap;
use std::sync::Arc;

use rusqlite::{Connection, Transaction, params};
use tokio::sync::watch;

use crate::RemoteChildrenDb;
use crate::store::{AgentStore, BatchState, LatestTurn, now_ms};
use minicode_protocol::sessions::{
    AgentMessage, AgentMessageKind, DeliveryPolicy, HostSession, SessionAttention, TurnState,
};
use minicode_sessions::agents::AgentCreation;
use minicode_sessions::agents::interactions::PendingInteraction;
use minicode_sessions::ports::{
    ActionFact, AgentLedger, ClaimedReport, Deletion, NoticeChange, PendingReport,
};

pub fn tree_paused_tx(tx: &Transaction<'_>, session_id: &str) -> rusqlite::Result<bool> {
    AgentStore::new(tx).tree_paused(session_id)
}

pub fn enqueue_remote_outcome(
    tx: &Transaction<'_>,
    delivery_id: &str,
    parent_id: &str,
    child_id: &str,
    turn_id: &str,
    message: &AgentMessage,
) -> rusqlite::Result<bool> {
    let parent_exists = tx
        .prepare_cached("SELECT 1 FROM sessions WHERE id = ?1 LIMIT 1")?
        .exists([parent_id])?;
    if !parent_exists {
        return Ok(false);
    }
    let kind = if message.kind == AgentMessageKind::Attention {
        "attention"
    } else {
        "outcome"
    };
    let policy = match message.policy {
        Some(DeliveryPolicy::Passive) => "passive",
        _ => "wake",
    };
    let messages = serde_json::to_string(std::slice::from_ref(message)).map_err(|error| {
        rusqlite::Error::ToSqlConversionFailure(format!("remote outcome: {error}").into())
    })?;
    Ok(tx
        .prepare_cached(concat!(
            "INSERT OR IGNORE INTO agent_batches (delivery_id, watcher_id, target_id, \
             anchor_id, kind, messages, state, wake, policy, route, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', 0, ?7, 'remote', ",
            now_ms!(),
            ", ",
            now_ms!(),
            ")"
        ))?
        .execute(params![
            delivery_id,
            parent_id,
            child_id,
            turn_id,
            kind,
            messages,
            policy,
        ])?
        > 0)
}

pub struct Ledger {
    links: watch::Sender<u64>,
    remote: Option<Arc<dyn RemoteChildrenDb>>,
}

impl Ledger {
    pub fn new() -> Ledger {
        Ledger {
            links: watch::Sender::new(0),
            remote: None,
        }
    }

    pub fn with_remote(remote: Arc<dyn RemoteChildrenDb>) -> Ledger {
        Ledger {
            links: watch::Sender::new(0),
            remote: Some(remote),
        }
    }

    pub fn links(&self) -> watch::Receiver<u64> {
        self.links.subscribe()
    }

    pub fn links_sender(&self) -> watch::Sender<u64> {
        self.links.clone()
    }

    fn linked(&self) {
        self.links
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    fn store<'a>(&'a self, conn: &'a Connection) -> AgentStore<'a> {
        AgentStore::with_remote(conn, self.remote.as_deref())
    }
}

impl Default for Ledger {
    fn default() -> Ledger {
        Ledger::new()
    }
}

impl AgentLedger for Ledger {
    fn stopped(
        &self,
        tx: &Transaction<'_>,
        previous: &HostSession,
        next: &HostSession,
        request: &str,
    ) -> Result<(), rusqlite::Error> {
        AgentStore::new(tx).stop_committed(previous, next, request)
    }

    fn saved(
        &self,
        tx: &Transaction<'_>,
        saved: &HostSession,
        previous_anchor: Option<&str>,
        turn: Option<(&str, TurnState)>,
        wake: bool,
    ) -> Result<bool, rusqlite::Error> {
        let turn = turn.map(|(anchor, state)| LatestTurn {
            anchor: anchor.to_owned(),
            state,
        });
        AgentStore::new(tx).on_session_saved(saved, previous_anchor, turn.as_ref(), wake)
    }

    fn wake_ended(&self, tx: &Transaction<'_>, id: Option<&str>) -> Result<bool, rusqlite::Error> {
        AgentStore::new(tx).wake_ended(id)
    }

    fn reevaluate(&self, tx: &Transaction<'_>) -> Result<bool, rusqlite::Error> {
        AgentStore::new(tx).reevaluate()
    }

    fn archive_changed(
        &self,
        tx: &Transaction<'_>,
        id: &str,
        archived: bool,
    ) -> Result<(), rusqlite::Error> {
        self.linked();
        if archived && let Some(remote) = &self.remote {
            remote.on_parent_archived(tx, id)?;
        }
        self.store(tx).archive_changed(id, archived)
    }

    fn stop_remote(
        &self,
        tx: &Transaction<'_>,
        parents: &[String],
        command: &str,
    ) -> Result<Vec<(String, String)>, rusqlite::Error> {
        self.remote.as_deref().map_or_else(
            || Ok(Vec::new()),
            |remote| remote.stop_children(tx, parents, command),
        )
    }

    fn created(
        &self,
        tx: &Transaction<'_>,
        creation: &AgentCreation,
    ) -> Result<(), rusqlite::Error> {
        self.linked();
        AgentStore::new(tx).record_creation(creation)
    }

    fn creation(
        &self,
        conn: &Connection,
        id: &str,
    ) -> Result<Option<AgentCreation>, rusqlite::Error> {
        AgentStore::new(conn).creation(id)
    }

    fn reported_latest(&self, conn: &Connection, id: &str) -> Result<bool, rusqlite::Error> {
        AgentStore::new(conn).reported_latest(id)
    }

    fn children(&self, conn: &Connection, id: &str) -> Result<Vec<String>, rusqlite::Error> {
        AgentStore::new(conn).children(id)
    }

    fn subtree_settled(&self, conn: &Connection, id: &str) -> Result<bool, rusqlite::Error> {
        self.store(conn).subtree_settled(id)
    }

    fn watched_by(&self, conn: &Connection, id: &str) -> Result<Vec<String>, rusqlite::Error> {
        Ok(AgentStore::new(conn)
            .watched_by(id)?
            .into_iter()
            .map(|watch| watch.session_id)
            .collect())
    }

    fn watch(
        &self,
        tx: &Transaction<'_>,
        watcher: &str,
        target: &str,
        creation: bool,
    ) -> Result<bool, rusqlite::Error> {
        self.linked();
        AgentStore::new(tx).set_watch(watcher, target, creation)
    }

    fn unwatch(
        &self,
        tx: &Transaction<'_>,
        watcher: &str,
        target: &str,
    ) -> Result<bool, rusqlite::Error> {
        self.linked();
        AgentStore::new(tx).unwatch(watcher, target)
    }

    fn refresh_attention(
        &self,
        tx: &Transaction<'_>,
        target: &HostSession,
        live: Option<(&str, &PendingInteraction)>,
    ) -> Result<bool, rusqlite::Error> {
        AgentStore::new(tx).refresh_attention(target, live)
    }

    fn pending_watchers(&self, conn: &Connection) -> Result<Vec<String>, rusqlite::Error> {
        self.store(conn).pending_watchers()
    }

    fn pending_addressed(
        &self,
        conn: &Connection,
        recipient: &str,
    ) -> rusqlite::Result<Vec<minicode_protocol::sessions::AgentMessage>> {
        AgentStore::new(conn).pending_addressed(recipient)
    }

    fn open_asks(
        &self,
        conn: &Connection,
        sessions: &[&str],
    ) -> Result<HashMap<String, SessionAttention>, rusqlite::Error> {
        AgentStore::new(conn).open_asks(sessions)
    }

    fn question_resolved(
        &self,
        conn: &Connection,
        recipient: &str,
        question: &str,
    ) -> Result<bool, rusqlite::Error> {
        AgentStore::new(conn).question_resolved(recipient, question)
    }

    fn uncertain_report(
        &self,
        tx: &Transaction<'_>,
        recipient: &str,
        message: &minicode_protocol::sessions::AgentMessage,
    ) -> rusqlite::Result<bool> {
        self.store(tx).uncertain_report(recipient, message)
    }

    fn resolve_report(
        &self,
        tx: &Transaction<'_>,
        recipient: &str,
        message: &minicode_protocol::sessions::AgentMessage,
        delivered: bool,
    ) -> rusqlite::Result<bool> {
        self.store(tx).resolve_report(recipient, message, delivered)
    }

    fn report_still_deliverable(
        &self,
        conn: &Connection,
        recipient: &str,
        message: &minicode_protocol::sessions::AgentMessage,
    ) -> Result<bool, rusqlite::Error> {
        let store = AgentStore::new(conn);
        if let Some(delivery) = message.delivery_id.as_deref() {
            if delivery.starts_with("close:") {
                return store.close_due(recipient, delivery);
            }
            if delivery.starts_with("uncertain:") {
                return store.pointer_current(recipient, delivery);
            }
        }
        store.report_still_deliverable(recipient, message)
    }

    fn deliverable(
        &self,
        conn: &Connection,
        watcher: &str,
        retiring: &dyn Fn(&str) -> bool,
    ) -> Result<Vec<PendingReport>, rusqlite::Error> {
        self.store(conn).deliverable(watcher, retiring)
    }

    fn action_committed(
        &self,
        tx: &Transaction<'_>,
        fact: &ActionFact,
    ) -> Result<Vec<NoticeChange>, rusqlite::Error> {
        AgentStore::new(tx).action_committed(fact)
    }

    fn claim(
        &self,
        tx: &Transaction<'_>,
        watcher: &str,
        ids: &[String],
        context_run: Option<&str>,
    ) -> Result<Vec<ClaimedReport>, rusqlite::Error> {
        AgentStore::new(tx).claim(watcher, ids, context_run)
    }

    fn unclaim(&self, tx: &Transaction<'_>, ids: &[String]) -> Result<bool, rusqlite::Error> {
        AgentStore::new(tx).unclaim(ids)
    }

    fn accepted(&self, tx: &Transaction<'_>, ids: &[String]) -> Result<bool, rusqlite::Error> {
        AgentStore::new(tx).set_state(ids, BatchState::Accepted)
    }

    fn returned(&self, tx: &Transaction<'_>, ids: &[String]) -> Result<bool, rusqlite::Error> {
        AgentStore::new(tx).returned(ids)
    }

    fn deleting(
        &self,
        tx: &Transaction<'_>,
        members: &[String],
        deletion: &Deletion,
    ) -> Result<(), rusqlite::Error> {
        AgentStore::new(tx).deleting(members, deletion)?;
        Ok(())
    }

    fn deleted(&self, tx: &Transaction<'_>, affected: &[String]) -> Result<(), rusqlite::Error> {
        self.linked();
        let mut store = AgentStore::new(tx);
        store.reevaluate()?;
        for id in affected {
            store.dependency_changed(id)?;
        }
        Ok(())
    }

    fn reconcile_boot(&self, tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
        AgentStore::new(tx).reconcile_boot()
    }
}

use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::Connection;

use super::api::SessionEvents;
use super::decide::{
    self, AUTO_CONTINUE_FRESH_MS, SessionState, can_auto_continue, continue_command_id,
    is_interrupt_notice,
};
use super::effects;
use super::errors::SessionError;
use super::ports::{Agents, SettledTurns};
use super::store::{SaveEvent, SessionStore};
use minicode_kernel::Clock;
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::sessions::SessionStatus;
use minicode_runtime::WorkFence;
use minicode_runtime::receipts::{self, RETENTION_MS};
use minicode_transcript::apply::end_open_tools;

pub(crate) const PRUNE_EVERY_MS: i64 = 24 * 60 * 60 * 1000;

pub(crate) struct Continue {
    pub session_id: String,
    pub command_id: String,
}

pub(crate) async fn recover(
    store: &Store,
    events: &SessionEvents,
    fence: &WorkFence,
    clock: &Clock,
    agents: &Agents,
    settled: &Arc<[Arc<dyn SettledTurns>]>,
) -> Result<Vec<Continue>, SessionError> {
    fence.release().await?;
    prune(store, clock).await?;
    if let Some(agents) = agents.clone() {
        SessionStore::write(store, move |tx| Ok(agents.reconcile_boot(tx)?)).await?;
    }
    log_invalid_bodies(store).await?;
    for id in SessionStore::read(store, crate::core::safe_input::pending_sessions).await? {
        let key = id.clone();
        let ledger = agents.clone();
        let now = clock.now_ms();
        let changed = SessionStore::write(store, move |tx| {
            let Some(mut value) = SessionStore::find(tx, &key)? else {
                return Ok(None);
            };
            let previous = value.clone();
            let changed =
                crate::core::safe_input::recover(tx, &key, &mut value, ledger.as_deref(), now)?;
            if changed.is_empty() {
                return Ok(None);
            }
            value.revision += 1;
            SessionStore::save(
                tx,
                &value,
                Some(&previous),
                &changed,
                &SaveEvent::Changed,
                None,
            )?;
            Ok(Some(value))
        })
        .await?;
        if let Some(value) = changed {
            effects::publish(events, &SessionState::saved(value));
        }
    }
    resolve_pending_edits(store, events, clock, agents).await?;
    for id in with_status(store, "running").await? {
        let found = find(store, &id).await;
        let undecodable = matches!(found, Err(SessionError::Store(StoreError::Decode { .. })));
        let Some(value) = decodable(&id, found)? else {
            if undecodable {
                interrupt_column(store, &id).await?;
            }
            continue;
        };
        let key = id.clone();
        let requeue =
            SessionStore::read(store, move |conn| SessionStore::turn_requeue(conn, &key)).await;
        let requeue = decodable(&id, requeue.map(Some))?.flatten();
        let key = id.clone();
        let run_id = value.run_id.clone();
        let (steers, stopped) = SessionStore::read(store, move |conn| {
            let stopped = match &run_id {
                Some(run_id) => SessionStore::user_stop_requested(conn, &key, run_id)?,
                None => false,
            };
            Ok((SessionStore::steer_envelopes(conn, &key)?, stopped))
        })
        .await?;
        let (interrupted, changed, save) =
            decide::interrupt_recovered(&value, requeue, steers, stopped);
        let mut state = SessionState::saved(value);
        let key = id.clone();
        state.objectives_delivered = SessionStore::read(store, move |conn| {
            SessionStore::objectives_delivered(conn, &key)
        })
        .await?;
        state.value = interrupted;
        let event = if stopped {
            SaveEvent::Settled {
                error: None,
                cancelled: true,
            }
        } else {
            SaveEvent::Changed
        };
        match save {
            Some(effects::Effect::PersistRequeued { anchor }) => {
                let settled = Arc::clone(settled);
                effects::persist_requeued(
                    store,
                    &mut state,
                    &changed,
                    clock.now_ms(),
                    agents,
                    settled,
                    anchor,
                )
                .await?
            }
            _ => {
                effects::persist(store, &mut state, &changed, &event, clock.now_ms(), agents)
                    .await?
            }
        }
        effects::publish(events, &state);
    }
    settle_uncertain_steers(store, events, clock, agents, settled).await?;
    SessionStore::write(store, SessionStore::discard_dispatched_steer_envelopes).await?;
    forget_background_work(store, events, agents).await?;
    forget_native_processes(store, events, clock, agents).await?;
    if let Some(ledger) = agents.clone() {
        SessionStore::write(store, move |tx| Ok(ledger.wake_ended(tx, None)?)).await?;
    }
    resolve_held_edits(store, events, clock, agents).await?;
    let mut continues = Vec::new();
    for id in with_status(store, "interrupted").await? {
        let key = id.clone();
        let tail = SessionStore::read(store, move |conn| SessionStore::find_tail(conn, &key)).await;
        let Some(tail) = decodable(&id, tail)? else {
            continue;
        };
        if tail.archived || clock.now_ms() - tail.updated_at >= AUTO_CONTINUE_FRESH_MS {
            continue;
        }
        let rotation_key = id.clone();
        if SessionStore::read(store, move |conn| {
            crate::core::rotation::read_continuation(conn, &rotation_key)
        })
        .await?
        .is_some()
        {
            continue;
        }
        if !tail
            .session
            .blocks
            .last()
            .is_some_and(|block| is_interrupt_notice(block))
        {
            continue;
        }
        let Some(value) = decodable(&id, find(store, &id).await)? else {
            continue;
        };
        if let Some(notice) = value.session.blocks.last()
            && can_auto_continue(&value, clock.now_ms())
        {
            continues.push(Continue {
                command_id: continue_command_id(&id, notice.id()),
                session_id: id,
            });
        }
    }
    Ok(continues)
}

const STEER_LOST_AT_BOOT: &str = "the backend stopped before the agent answered";

async fn settle_uncertain_steers(
    store: &Store,
    events: &SessionEvents,
    clock: &Clock,
    agents: &Agents,
    settled: &Arc<[Arc<dyn SettledTurns>]>,
) -> Result<(), SessionError> {
    let mut sessions: Vec<(String, Vec<String>)> = Vec::new();
    for (id, steer) in SessionStore::read(store, SessionStore::uncertain_steers).await? {
        match sessions.last_mut() {
            Some((session, steers)) if *session == id => steers.push(steer),
            _ => sessions.push((id, vec![steer])),
        }
    }
    for (id, steers) in sessions {
        let Some(value) = decodable(&id, find(store, &id).await)? else {
            continue;
        };
        let mut state = SessionState::saved(value);
        let key = id.clone();
        state.objectives_delivered = SessionStore::read(store, move |conn| {
            SessionStore::objectives_delivered(conn, &key)
        })
        .await?;
        let mut changed = decide::fields_changed();
        for _ in &steers {
            changed.merge(decide::steer_lost_notice(
                &mut state.value.session,
                STEER_LOST_AT_BOOT,
            ));
        }
        let (key, settled, now) = (id.clone(), Arc::clone(settled), clock.now_ms());
        let after = Arc::new(Mutex::new(Vec::new()));
        let committed = Arc::clone(&after);
        let also: effects::AlsoWrite = Box::new(move |tx| {
            for steer in &steers {
                SessionStore::delete_steer_envelope(tx, &key, steer)?;
                for projection in settled.iter() {
                    if let Some(run) = projection.steer_lost(tx, &key, steer, now)? {
                        committed
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(run);
                    }
                }
            }
            Ok(Vec::new())
        });
        let at = state.value.updated_at;
        effects::persist_with(store, &mut state, &changed, at, agents, also).await?;
        for run in std::mem::take(&mut *after.lock().unwrap_or_else(PoisonError::into_inner)) {
            run();
        }
        effects::publish(events, &state);
    }
    Ok(())
}

async fn resolve_pending_edits(
    store: &Store,
    events: &SessionEvents,
    clock: &Clock,
    agents: &Agents,
) -> Result<(), SessionError> {
    for id in SessionStore::read(store, SessionStore::with_pending_edit).await? {
        let Some(value) = decodable(&id, find(store, &id).await)? else {
            continue;
        };
        let key = id.clone();
        let pending =
            SessionStore::read(store, move |conn| SessionStore::pending_edit(conn, &key)).await;
        let live = matches!(
            value.status,
            SessionStatus::Running | SessionStatus::Interrupted
        );
        let pending = decodable(&id, pending)?
            .filter(|pending| live && value.run_id.as_deref() == Some(pending.run_id.as_str()));
        let (key, run_id) = (id.clone(), value.run_id.clone());
        let (steers, stopped, objectives) = SessionStore::read(store, move |conn| {
            let stopped = match &run_id {
                Some(run_id) => SessionStore::user_stop_requested(conn, &key, run_id)?,
                None => false,
            };
            Ok((
                SessionStore::steer_envelopes(conn, &key)?,
                stopped,
                SessionStore::objectives_delivered(conn, &key)?,
            ))
        })
        .await?;
        if stopped {
            continue;
        }
        let recovered = pending.and_then(|pending| decide::edit_recovered(&value, pending, steers));
        let Some((next, changed)) = recovered else {
            let key = id.clone();
            SessionStore::write(store, move |tx| {
                SessionStore::set_pending_edit(tx, &key, None)
            })
            .await?;
            continue;
        };
        let mut state = SessionState::saved(value);
        state.objectives_delivered = objectives;
        state.value = next;
        let key = id.clone();
        let also: effects::AlsoWrite = Box::new(move |tx| {
            SessionStore::set_pending_edit(tx, &key, None)?;
            Ok(Vec::new())
        });
        effects::persist_with(store, &mut state, &changed, clock.now_ms(), agents, also).await?;
        effects::publish(events, &state);
    }
    Ok(())
}

async fn resolve_held_edits(
    store: &Store,
    events: &SessionEvents,
    clock: &Clock,
    agents: &Agents,
) -> Result<(), SessionError> {
    let ids = SessionStore::read(store, |conn| {
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM sessions WHERE json_valid(body) \
             AND json_array_length(body, '$.session.sending') > 0 ORDER BY id",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })
    .await?;
    for id in ids {
        let Some(value) = decodable(&id, find(store, &id).await)? else {
            continue;
        };
        let Some((next, changed)) = decide::held_edit_recovered(&value) else {
            continue;
        };
        let mut state = SessionState::saved(value);
        let key = id.clone();
        state.objectives_delivered = SessionStore::read(store, move |conn| {
            SessionStore::objectives_delivered(conn, &key)
        })
        .await?;
        state.value = next;
        effects::persist(
            store,
            &mut state,
            &changed,
            &SaveEvent::Changed,
            clock.now_ms(),
            agents,
        )
        .await?;
        effects::publish(events, &state);
    }
    Ok(())
}

async fn forget_background_work(
    store: &Store,
    events: &SessionEvents,
    agents: &Agents,
) -> Result<(), SessionError> {
    let ids = SessionStore::read(store, |conn| {
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM sessions WHERE json_valid(body) \
             AND json_array_length(body, '$.session.backgroundTasks') > 0 ORDER BY id",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })
    .await?;
    for id in ids {
        let Some(value) = decodable(&id, find(store, &id).await)? else {
            continue;
        };
        let mut state = SessionState::saved(value);
        let key = id.clone();
        state.objectives_delivered = SessionStore::read(store, move |conn| {
            SessionStore::objectives_delivered(conn, &key)
        })
        .await?;
        state.value.session.background_tasks.clear();
        state.value.session.background_agents = 0;
        let mut changed = decide::fields_changed();
        changed.merge(end_open_tools(
            &mut state.value.session,
            0,
            "cancelled",
            true,
        ));
        let at = state.value.updated_at;
        effects::persist(store, &mut state, &changed, &SaveEvent::Changed, at, agents).await?;
        effects::publish(events, &state);
    }
    Ok(())
}

async fn forget_native_processes(
    store: &Store,
    events: &SessionEvents,
    clock: &Clock,
    agents: &Agents,
) -> Result<(), SessionError> {
    let ids = SessionStore::read(store, |conn| {
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM sessions WHERE json_valid(body) AND EXISTS (\
             SELECT 1 FROM json_each(body, '$.session.nativeAgents') \
             WHERE json_extract(value, '$.availability') != 'process_gone' \
             OR json_array_length(value, '$.interactions') > 0 \
             OR json_extract(value, '$.lastOperation.admission') = 'requested') ORDER BY id",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })
    .await?;
    for id in ids {
        let Some(value) = decodable(&id, find(store, &id).await)? else {
            continue;
        };
        let mut state = SessionState::saved(value);
        let key = id.clone();
        state.objectives_delivered = SessionStore::read(store, move |conn| {
            SessionStore::objectives_delivered(conn, &key)
        })
        .await?;
        if !crate::native::process_gone(&mut state.value.session, clock.now_ms()) {
            continue;
        }
        let at = state.value.updated_at;
        let changed = decide::fields_changed();
        effects::persist(store, &mut state, &changed, &SaveEvent::Changed, at, agents).await?;
        effects::publish(events, &state);
    }
    Ok(())
}

async fn log_invalid_bodies(store: &Store) -> Result<(), SessionError> {
    let ids = SessionStore::read(store, |conn| {
        let mut stmt =
            conn.prepare_cached("SELECT id FROM sessions WHERE NOT json_valid(body) ORDER BY id")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })
    .await?;
    for id in ids {
        tracing::error!(
            event = "sessions.recover",
            subsystem = "sessions",
            outcome = "skipped",
            session = %id,
            "a stored session body is invalid JSON; boot selectors skip it without changing its body"
        );
    }
    Ok(())
}

pub(crate) fn decodable<T>(
    id: &str,
    read: Result<Option<T>, SessionError>,
) -> Result<Option<T>, SessionError> {
    match read {
        Err(SessionError::Store(StoreError::Decode { what })) => {
            tracing::error!(
                event = "sessions.recover",
                subsystem = "sessions",
                outcome = "skipped",
                error_kind = "store.decode",
                session = %id,
                "a stored session doesn't decode, so boot leaves it as it is: {what}"
            );
            Ok(None)
        }
        read => read,
    }
}

async fn interrupt_column(store: &Store, id: &str) -> Result<(), SessionError> {
    let key = id.to_owned();
    SessionStore::write(store, move |tx| {
        tx.execute(
            "UPDATE sessions SET status = 'interrupted' WHERE id = ?1 AND status = 'running'",
            [&key],
        )?;
        Ok(())
    })
    .await?;
    tracing::warn!(
        event = "sessions.recover",
        subsystem = "sessions",
        outcome = "interrupted",
        session = %id,
        "a running session that doesn't decode is marked interrupted in its status column"
    );
    Ok(())
}

pub(crate) async fn prune(store: &Store, clock: &Clock) -> Result<u64, SessionError> {
    let older_than = clock.now_ms() - RETENTION_MS;
    SessionStore::write(store, move |tx| Ok(receipts::prune(tx, older_than)?)).await
}

async fn with_status(store: &Store, status: &'static str) -> Result<Vec<String>, SessionError> {
    Ok(store.read(move |conn| ids(conn, status)).await?)
}

fn ids(conn: &Connection, status: &str) -> Result<Vec<String>, StoreError> {
    let mut stmt = conn.prepare("SELECT id FROM sessions WHERE status = ?1 ORDER BY id")?;
    let rows = stmt.query_map([status], |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

async fn find(
    store: &Store,
    id: &str,
) -> Result<Option<minicode_protocol::sessions::HostSession>, SessionError> {
    let id = id.to_owned();
    SessionStore::read(store, move |conn| SessionStore::find(conn, &id)).await
}

pub(crate) fn running_sessions(conn: &Connection) -> Result<u32, StoreError> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM sessions WHERE status = 'running'",
        [],
        |row| row.get(0),
    )?)
}

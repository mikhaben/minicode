use super::*;

impl SessionStore {
    pub fn latest_turn_row(
        conn: &Connection,
        id: &str,
    ) -> Result<Option<(String, TurnState)>, SessionError> {
        let row: Option<(Option<String>, Option<String>)> = conn
            .prepare_cached("SELECT turn_block_id, turn_state FROM sessions WHERE id = ?1")?
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        match row {
            Some((Some(anchor), Some(state)))
                if !crate::core::idle_compaction::command_is_maintenance(&anchor) =>
            {
                Ok(Some((anchor, turn_state(state))))
            }
            Some((Some(_), Some(_))) => {
                let previous: Option<(String, String)> = conn
                    .prepare_cached(
                        "SELECT block_id, json_extract(body, '$.turn.state') FROM session_blocks \
                     WHERE session_id = ?1 AND json_extract(body, '$.role') = 'user' \
                     AND json_extract(body, '$.turn.state') IS NOT NULL \
                     AND block_id NOT LIKE 'idle-compact:%' ORDER BY ord DESC LIMIT 1",
                    )?
                    .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()?;
                Ok(previous.map(|(anchor, state)| (anchor, turn_state(state))))
            }
            _ => Ok(None),
        }
    }
}

pub(super) struct Turn {
    pub(super) block_id: String,
    pub(super) run_id: String,
    pub(super) state: TurnState,
    pub(super) error: Option<String>,
}

pub(super) fn latest_turn(
    conn: &Connection,
    value: &HostSession,
    event: &SaveEvent,
) -> Result<Option<Turn>, SessionError> {
    if idle_compaction::maintenance(value) {
        return Ok(None);
    }
    let Some(run_id) = &value.run_id else {
        return Ok(None);
    };
    let blocks = &value.session.blocks;
    let block_id = |index: usize| blocks[index].id().to_owned();
    let anchor = match recorded_turn_block(blocks, run_id) {
        Some(index) => Some(block_id(index)),
        None => recorded_anchor(conn, &value.session.id, run_id)?,
    };
    let Some(anchor) = anchor else {
        return Ok(None);
    };
    let ended = |interrupted: bool, cancelled: bool, error: Option<String>| {
        let turn = ended_turn(run_id, interrupted, cancelled, error);
        (turn.state, turn.error)
    };
    let (state, error) = match (value.status, event) {
        (SessionStatus::Running, _) => (TurnState::Running, None),
        (SessionStatus::Interrupted, _) => ended(true, false, None),
        (_, SaveEvent::Settled { error, cancelled }) => ended(false, *cancelled, error.clone()),
        (_, SaveEvent::Changed) => match recorded_turn(conn, &value.session.id, run_id)? {
            Some(recorded) => recorded,
            None => block_turn(blocks, run_id).unwrap_or((TurnState::Settled, None)),
        },
    };
    let error = error.filter(|_| state == TurnState::Failed);
    Ok(Some(Turn {
        block_id: anchor,
        run_id: run_id.clone(),
        state,
        error,
    }))
}

fn recorded_anchor(
    conn: &Connection,
    id: &str,
    run_id: &str,
) -> Result<Option<String>, SessionError> {
    let anchor: Option<Option<String>> = conn
        .prepare_cached("SELECT turn_block_id FROM sessions WHERE id = ?1 AND turn_run_id = ?2")?
        .query_row(params![id, run_id], |row| row.get(0))
        .optional()?;
    Ok(anchor.flatten())
}

fn recorded_turn(
    conn: &Connection,
    id: &str,
    run_id: &str,
) -> Result<Option<(TurnState, Option<String>)>, SessionError> {
    let recorded: Option<(Option<String>, Option<String>)> = conn
        .prepare_cached(
            "SELECT turn_state, turn_error FROM sessions WHERE id = ?1 AND turn_run_id = ?2",
        )?
        .query_row(params![id, run_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    Ok(recorded.and_then(|(state, error)| Some((turn_state(state?), error))))
}

fn block_turn(blocks: &[Arc<Block>], run_id: &str) -> Option<(TurnState, Option<String>)> {
    match &*blocks[recorded_turn_block(blocks, run_id)?] {
        Block::User(UserBlock {
            turn: Some(turn), ..
        }) => Some((turn.state, turn.error.clone())),
        _ => None,
    }
}

pub(super) fn turn_state_name(state: TurnState) -> &'static str {
    match state {
        TurnState::Idle => "idle",
        TurnState::Submitted => "submitted",
        TurnState::Running => "running",
        TurnState::Settled => "settled",
        TurnState::Failed => "failed",
        TurnState::Stopped => "stopped",
        TurnState::Interrupted => "interrupted",
        TurnState::Unknown => "unknown",
    }
}

pub(super) fn turn_state(name: String) -> TurnState {
    serde_json::from_value(Value::String(name)).unwrap_or(TurnState::Unknown)
}

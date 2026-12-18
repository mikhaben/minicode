use minicode_protocol::sessions::AgentMessage;

pub(crate) fn readable(delivery_id: &str, messages: &str) -> Option<Vec<AgentMessage>> {
    serde_json::from_str(messages)
        .inspect_err(|error| {
            tracing::error!(
                event = "agents.report_unreadable",
                subsystem = "agents",
                outcome = "error",
                delivery = delivery_id,
                "report {delivery_id} stays unread and in place: its messages don't decode: {error}"
            );
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use minicode_protocol::sessions::HostSession;
    use rusqlite::{Connection, params};
    use serde_json::json;

    use crate::store::AgentStore;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(minicode_sessions::SCHEMA).unwrap();
        conn.execute_batch(include_str!("schema.sql")).unwrap();
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        conn
    }

    fn held_outcome(conn: &Connection, delivery_id: &str, messages: &str) {
        conn.execute(
            "INSERT INTO agent_batches (delivery_id, watcher_id, target_id, anchor_id, kind, \
             messages, state, wake, policy, route) \
             VALUES (?1, 'parent', 'child', ?1, 'outcome', ?2, 'held', 0, 'wake', 'watch')",
            params![delivery_id, messages],
        )
        .unwrap();
    }

    fn row(conn: &Connection, delivery_id: &str) -> (String, String) {
        conn.query_row(
            "SELECT state, messages FROM agent_batches WHERE delivery_id = ?1",
            [delivery_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    }

    #[test]
    fn an_unreadable_report_leaves_other_saves_and_reports_alone() {
        let conn = conn();
        held_outcome(&conn, "broken", "{not json");
        let readable = json!([{"version": 1, "kind": "outcome", "from": "child",
            "to": "parent", "requestId": "task-1", "body": "Task done"}]);
        held_outcome(&conn, "readable", &readable.to_string());
        let unrelated: HostSession = serde_json::from_value(json!({
            "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
            "createdAt": 0, "updatedAt": 0,
            "session": {"id": "unrelated", "harness": "claude", "model": "claude:sonnet-5",
                "modelSettings": {}, "runtimeMode": "supervised", "title": "", "cwd": "/repo"},
        }))
        .unwrap();
        let saved = AgentStore::new(&conn).on_session_saved(&unrelated, None, None, false);
        assert_eq!(saved, Ok(true));
        assert_eq!(
            row(&conn, "broken"),
            ("held".to_owned(), "{not json".to_owned())
        );
        assert_eq!(row(&conn, "readable").0, "pending");
    }
}

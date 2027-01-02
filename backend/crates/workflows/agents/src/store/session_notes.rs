use super::*;
use minicode_protocol::AppId;
use minicode_protocol::session_notes::{
    SessionNote, SessionNoteKind, SessionNoteResolver, SessionNoteState,
};
use minicode_protocol::sessions::{SessionAttention, SessionAttentionKind};
use minicode_transcript::session::attention_title;

const COLUMNS: &str = "n.id, n.session_id, n.kind, n.text, n.choices, n.state, n.response, \
                       n.created_at, n.resolved_at, n.resolved_by, n.multi_select";

fn word<T: serde::de::DeserializeOwned>(text: String) -> rusqlite::Result<T> {
    serde_json::from_value(serde_json::Value::String(text.clone()))
        .map_err(|error| decode_failed(format!("session note field {text}"), error))
}

fn note_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionNote> {
    let choices: Option<String> = row.get(4)?;
    let choices = choices
        .map(|raw| {
            serde_json::from_str::<Vec<String>>(&raw)
                .map_err(|error| decode_failed("session note choices".to_owned(), error))
        })
        .transpose()?;
    Ok(SessionNote {
        id: row.get(0)?,
        session_id: row.get(1)?,
        kind: word::<SessionNoteKind>(row.get(2)?)?,
        text: row.get(3)?,
        choices,
        multi_select: row.get(10)?,
        state: word::<SessionNoteState>(row.get(5)?)?,
        response: row.get(6)?,
        created_at: row.get(7)?,
        resolved_at: row.get(8)?,
        resolved_by: row
            .get::<_, Option<String>>(9)?
            .map(word::<SessionNoteResolver>)
            .transpose()?,
    })
}

pub(crate) struct ChangedNote {
    pub note: SessionNote,
    pub project_id: String,
}

pub(crate) struct NewSessionNote<'a> {
    pub id: &'a str,
    pub session_id: &'a str,
    pub kind: SessionNoteKind,
    pub text: &'a str,
    pub choices: Option<&'a [String]>,
    pub multi_select: bool,
}

impl AgentStore<'_> {
    pub(crate) fn owns_session(&self, session: &str, app: AppId) -> rusqlite::Result<bool> {
        self.conn
            .prepare_cached("SELECT 1 FROM sessions WHERE id = ?1 AND app = ?2")?
            .exists(params![session, app.as_str()])
    }

    pub(crate) fn session_notes(
        &self,
        session: &str,
        open_only: bool,
    ) -> rusqlite::Result<Vec<SessionNote>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM agent_session_notes n WHERE n.session_id = ?1 \
             AND (?2 = 0 OR n.state IN ('open', 'postponed')) ORDER BY n.created_at, n.rowid"
        );
        self.conn
            .prepare_cached(&sql)?
            .query_map(params![session, open_only], note_row)?
            .collect()
    }

    pub(crate) fn open_asks(
        &self,
        sessions: &[&str],
    ) -> rusqlite::Result<HashMap<String, SessionAttention>> {
        let mut oldest = HashMap::new();
        let mut statement = self.conn.prepare_cached(
            "SELECT session_id, kind, text FROM agent_session_notes \
             WHERE session_id IN (SELECT value FROM json_each(?1)) \
             AND state IN ('open', 'postponed') \
             ORDER BY created_at, rowid",
        )?;
        let mut rows = statement.query([serde_json::Value::from(sessions.to_vec()).to_string()])?;
        while let Some(row) = rows.next()? {
            let kind = match word::<SessionNoteKind>(row.get(1)?)? {
                SessionNoteKind::Question => SessionAttentionKind::Question,
                SessionNoteKind::Unknown => continue,
            };
            let text: String = row.get(2)?;
            oldest
                .entry(row.get(0)?)
                .or_insert_with(|| SessionAttention {
                    kind,
                    title: attention_title(&text),
                });
        }
        Ok(oldest)
    }

    pub(crate) fn changed_note(
        &self,
        id: &str,
        app: AppId,
    ) -> rusqlite::Result<Option<ChangedNote>> {
        let Some(note) = self.session_note(id, app)? else {
            return Ok(None);
        };
        let project_id = self
            .conn
            .prepare_cached("SELECT project_id FROM sessions WHERE id = ?1")?
            .query_row([&note.session_id], |row| row.get(0))?;
        Ok(Some(ChangedNote { note, project_id }))
    }

    pub(crate) fn session_note(
        &self,
        id: &str,
        app: AppId,
    ) -> rusqlite::Result<Option<SessionNote>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM agent_session_notes n JOIN sessions s ON s.id = n.session_id \
             WHERE n.id = ?1 AND s.app = ?2"
        );
        self.conn
            .prepare_cached(&sql)?
            .query_row(params![id, app.as_str()], note_row)
            .optional()
    }

    pub(crate) fn open_session_notes(&self, session: &str) -> rusqlite::Result<u64> {
        self.conn
            .prepare_cached(
                "SELECT COUNT(*) FROM agent_session_notes WHERE session_id = ?1 \
                 AND state IN ('open', 'postponed')",
            )?
            .query_row([session], |row| {
                row.get::<_, i64>(0).map(|count| count as u64)
            })
    }

    pub(crate) fn add_session_note(&self, note: &NewSessionNote<'_>) -> rusqlite::Result<()> {
        let choices = note
            .choices
            .map(|choices| serde_json::Value::from(choices.to_vec()).to_string());
        self.conn
            .prepare_cached(concat!(
                "INSERT INTO agent_session_notes (id, session_id, kind, text, choices, \
                 multi_select, state, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'open', ",
                now_ms!(),
                ")"
            ))?
            .execute(params![
                note.id,
                note.session_id,
                note.kind.as_str(),
                note.text,
                choices,
                note.multi_select
            ])?;
        Ok(())
    }

    pub(crate) fn resolve_session_note(
        &self,
        id: &str,
        state: SessionNoteState,
        response: Option<&str>,
        by: SessionNoteResolver,
    ) -> rusqlite::Result<bool> {
        Ok(self
            .conn
            .prepare_cached(concat!(
                "UPDATE agent_session_notes SET state = ?2, response = ?3, resolved_by = ?4, \
                 resolved_at = ",
                now_ms!(),
                " WHERE id = ?1 AND state IN ('open', 'postponed')"
            ))?
            .execute(params![id, state.as_str(), response, by.as_str()])?
            > 0)
    }

    pub(crate) fn postpone_session_note(&self, id: &str) -> rusqlite::Result<bool> {
        Ok(self
            .conn
            .prepare_cached(
                "UPDATE agent_session_notes SET state = 'postponed' \
                 WHERE id = ?1 AND state = 'open'",
            )?
            .execute([id])?
            > 0)
    }

    pub(crate) fn enqueue_note_response(
        &mut self,
        session: &str,
        note: &str,
        body: String,
    ) -> rusqlite::Result<bool> {
        self.enqueue_note_notice(
            session,
            format!("sticky:{note}"),
            body,
            DeliveryPolicy::Wake,
        )
    }

    pub(crate) fn enqueue_note_postponed(
        &mut self,
        session: &str,
        note: &str,
        body: String,
    ) -> rusqlite::Result<bool> {
        self.enqueue_note_notice(
            session,
            format!("sticky:{note}:postponed"),
            body,
            DeliveryPolicy::Passive,
        )
    }

    fn enqueue_note_notice(
        &mut self,
        session: &str,
        delivery_id: String,
        body: String,
        policy: DeliveryPolicy,
    ) -> rusqlite::Result<bool> {
        let message = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Notice,
            from: session.to_owned(),
            to: session.to_owned(),
            delivery_id: Some(delivery_id.clone()),
            body,
            origin: Some(minicode_protocol::sessions::Actor::user()),
            policy: Some(policy),
            ..AgentMessage::default()
        };
        self.insert(ReportBatch {
            delivery_id: &delivery_id,
            watcher: session,
            target: session,
            anchor: None,
            kind: BatchKind::Notice,
            messages: &[message],
            state: BatchState::Pending,
            wake: false,
            route: Route::Native,
        })
    }
}

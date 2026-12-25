use rusqlite::{ErrorCode as SqliteCode, InterruptHandle, OptionalExtension, params};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

mod legacy;
mod search;
#[cfg(test)]
mod search_tests;

use super::errors::SessionError;
use super::ports::Agents;
use super::store::{SessionStore, decode_block, on_one_snapshot, with_open_asks};
use super::sync::in_view;
use minicode_kernel::LimitExceeded;
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::AppId;
use minicode_protocol::history::{
    SESSION_HISTORY_BLOCKS, SessionSearchParams, SessionSearchResult, SessionsHistoryParams,
    SessionsHistoryResult,
};
use minicode_protocol::sessions::{
    AttributeFilter, Block, HostSessionSummary, LinkedWorkItem, WorkItemKind,
};

pub(crate) const SEARCHED_IN_BODY: &str = "";
const TOOL_DETAIL_IN_BODY_PREFIX: char = '\n';
const _: () = assert!(TOOL_DETAIL_IN_BODY_PREFIX as u32 == 10);

fn block_texts(block: &Block, include_tool_detail: bool) -> Vec<&str> {
    let fields: Vec<Option<&str>> = match block {
        Block::User(block) => vec![Some(&block.text)],
        Block::Assistant(block) => vec![Some(&block.text)],
        Block::Tasks(block) => vec![Some(&block.text)],
        Block::Image(block) => vec![Some(&block.image.name), block.image.alt.as_deref()],
        Block::Tool(block) => {
            let preview = block.preview.as_ref();
            vec![
                Some(&block.title),
                include_tool_detail
                    .then_some(block.detail.as_deref())
                    .flatten(),
                preview.and_then(|preview| preview.query.as_deref()),
                preview.and_then(|preview| preview.path.as_deref()),
                preview.and_then(|preview| preview.output.as_deref()),
                preview.and_then(|preview| preview.title.as_deref()),
            ]
        }
        Block::Visual(block) => vec![Some(&block.title)],
        Block::Reasoning(_) | Block::Approval(_) | Block::System(_) | Block::Unknown(_) => {
            Vec::new()
        }
    };
    fields
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect()
}

pub(crate) fn texts(block: &Block) -> Vec<&str> {
    block_texts(block, true)
}

pub(crate) fn search_text(block: &Block) -> Option<String> {
    let fields = block_texts(block, false);
    if let Block::Tool(tool) = block
        && tool
            .detail
            .as_deref()
            .is_some_and(|detail| !detail.trim().is_empty())
    {
        let mut stored =
            String::with_capacity(1 + fields.iter().map(|text| text.len() + 1).sum::<usize>());
        stored.push(TOOL_DETAIL_IN_BODY_PREFIX);
        for (index, text) in fields.iter().enumerate() {
            if index > 0 {
                stored.push('\n');
            }
            stored.push_str(text);
        }
        return Some(stored);
    }
    (!fields.is_empty()).then(|| fields.join("\n"))
}

fn role(block: &Block) -> &str {
    match block {
        Block::User(_) => "user",
        Block::Assistant(_) => "assistant",
        Block::Image(_) => "image",
        Block::Reasoning(_) => "reasoning",
        Block::Tool(_) => "tool",
        Block::Approval(_) => "approval",
        Block::Tasks(_) => "tasks",
        Block::System(_) => "system",
        Block::Visual(_) => "visual",
        Block::Unknown(block) => &block.role,
    }
}

pub(crate) async fn list(
    store: &Store,
    agents: Agents,
    owner: AppId,
    project_id: String,
    filter: Option<AttributeFilter>,
) -> Result<Vec<HostSessionSummary>, SessionError> {
    SessionStore::read(store, move |conn| {
        SessionStore::project(conn, &project_id)?;
        let summaries = match &filter {
            Some(filter) => SessionStore::filtered(conn, owner, &project_id, filter),
            None => SessionStore::summaries(conn, owner, &project_id, true),
        }?;
        with_open_asks(conn, agents.as_deref(), summaries)
    })
    .await
}

pub(crate) async fn archive(
    store: &Store,
    owner: AppId,
    params: minicode_protocol::history::SessionsArchiveParams,
) -> Result<minicode_protocol::history::SessionsArchivePage, SessionError> {
    if params.limit > 500 {
        return Err(SessionError::Limit {
            sentence: "An archive page holds at most 500 sessions.".to_owned(),
            limit: LimitExceeded {
                name: "archive_sessions",
                limit: 500,
                actual: params.limit.into(),
            },
        });
    }
    SessionStore::read(store, move |conn| {
        if params.limit == 0 { return Err(SessionError::InvalidParams("limit must be at least 1, asked for 0".to_owned())); }
        let roots = "WITH RECURSIVE ancestors(child, parent) AS (SELECT id, json_extract(body, '$.session.parentSessionId') FROM sessions WHERE app = ?1 AND json_valid(body) UNION SELECT a.child, json_extract(s.body, '$.session.parentSessionId') FROM ancestors a JOIN sessions s ON s.id = a.parent WHERE s.app = ?1 AND json_valid(s.body)), roots AS (SELECT s.id, s.updated_at FROM sessions s WHERE s.app = ?1 AND s.inbox_ask = 0 AND s.archived = 1 AND s.has_user_message = 1 AND NOT EXISTS (SELECT 1 FROM ancestors a JOIN sessions p ON p.id = a.parent WHERE a.child = s.id AND p.app = ?1 AND p.archived = 1 AND p.inbox_ask = 0 AND p.has_user_message = 1))";
        let total = conn.query_row(
            &format!("{roots} SELECT COUNT(*) FROM roots"),
            [owner.as_str()], |row| row.get::<_, i64>(0),
        )?;
        let mut statement = conn.prepare(&format!("{roots} SELECT id FROM roots ORDER BY updated_at DESC, id LIMIT ?2 OFFSET ?3"))?;
        let ids = statement.query_map(params![owner.as_str(), params.limit, params.offset], |row| row.get::<_, String>(0))?;
        let mut sessions = Vec::new();
        for id in ids {
            if let Some(summary) = SessionStore::summary(conn, &id?)? { sessions.push(summary); }
        }
        Ok(minicode_protocol::history::SessionsArchivePage { sessions, total: total as u64 })
    }).await
}

pub(crate) async fn linked(
    store: &Store,
    owner: AppId,
    item: Option<LinkedWorkItem>,
) -> Result<Vec<HostSessionSummary>, SessionError> {
    if item
        .as_ref()
        .is_some_and(|item| item.kind == WorkItemKind::Unknown)
    {
        return Err(SessionError::InvalidParams(
            "workItem names a kind this daemon doesn't know".to_owned(),
        ));
    }
    SessionStore::read(store, move |conn| {
        SessionStore::linked(conn, owner, item.as_ref())
    })
    .await
}

pub(crate) async fn page(
    store: &Store,
    owner: AppId,
    params: SessionsHistoryParams,
) -> Result<SessionsHistoryResult, SessionError> {
    if params.limit == 0 {
        return Err(SessionError::InvalidParams(
            "A history page holds at least one block. The requested limit was 0.".to_owned(),
        ));
    }
    if params.limit > SESSION_HISTORY_BLOCKS {
        return Err(SessionError::Limit {
            sentence: format!(
                "A history page holds at most {SESSION_HISTORY_BLOCKS} blocks. Use the returned before cursor to ask for earlier blocks."
            ),
            limit: LimitExceeded {
                name: "session_history_blocks",
                limit: SESSION_HISTORY_BLOCKS.into(),
                actual: params.limit.into(),
            },
        });
    }
    SessionStore::read_interactive(store, move |conn| {
        on_one_snapshot(conn, |conn| {
            let id = params.session_id.as_str();
            if SessionStore::app(conn, id)? != Some(owner) {
                return Err(SessionError::SessionNotFound(id.to_owned()));
            }
            let anchor: Option<i64> = conn
                .prepare_cached(
                    "SELECT ord FROM session_blocks WHERE session_id = ?1 AND block_id = ?2",
                )?
                .query_row([id, params.before.as_str()], |row| row.get(0))
                .optional()?;
            let Some(anchor) = anchor else {
                return Err(SessionError::HistoryAnchorGone(params.before.clone()));
            };
            let mut stmt = conn.prepare_cached(
                "SELECT ord, block_id, body FROM session_blocks \
                 WHERE session_id = ?1 AND ord < ?2 ORDER BY ord DESC LIMIT ?3",
            )?;
            let mut rows = stmt.query(params![id, anchor, i64::from(params.limit)])?;
            let mut page = Vec::new();
            let mut first = None;
            while let Some(row) = rows.next()? {
                let (ord, block_id, body): (i64, String, String) =
                    (row.get(0)?, row.get(1)?, row.get(2)?);
                let block = decode_block(&body, || format!("block {block_id} of session {id}"))?;
                first = Some((ord, block_id));
                page.push(std::sync::Arc::new(block));
            }
            page.reverse();
            Ok(SessionsHistoryResult {
                blocks: in_view(params.view, page),
                before: first.filter(|(ord, _)| *ord > 0).map(|(_, id)| id),
            })
        })
    })
    .await
}

pub(crate) async fn search(
    store: &Store,
    owner: AppId,
    params: SessionSearchParams,
    cancel: CancellationToken,
) -> Result<SessionSearchResult, SessionError> {
    if params.limit == 0 {
        return Err(SessionError::InvalidParams(
            "a search returns at least one hit; limit is 0".to_owned(),
        ));
    }
    if u64::from(params.limit) > search::SEARCH_HITS {
        return Err(SessionError::Limit {
            sentence: "A search returns at most 80 hits.".to_owned(),
            limit: LimitExceeded {
                name: "search_hits",
                limit: search::SEARCH_HITS,
                actual: params.limit.into(),
            },
        });
    }
    let (handle_tx, handle_rx) = oneshot::channel::<InterruptHandle>();
    let stop = cancel.clone();
    let interrupter = tokio::spawn(async move {
        if let Ok(handle) = handle_rx.await {
            stop.cancelled().await;
            handle.interrupt();
        }
    });
    let scanning = cancel.clone();
    let searched = store
        .read(move |conn| {
            conn.execute_batch("PRAGMA query_only=ON")?;
            let _ = handle_tx.send(conn.get_interrupt_handle());
            Ok(on_one_snapshot(conn, |conn| {
                search::scan(conn, owner, &params, &scanning)
            }))
        })
        .await;
    interrupter.abort();
    searched?.map_err(|error| match error {
        SessionError::Store(StoreError::Sqlite(sqlite))
            if cancel.is_cancelled()
                && sqlite.sqlite_error_code() == Some(SqliteCode::OperationInterrupted) =>
        {
            SessionError::Cancelled
        }
        error => error,
    })
}

#[cfg(test)]
mod tests {
    use super::legacy::{ALL_CANDIDATES, PROJECT_CANDIDATES, json_like_pattern, like_pattern};
    use super::search::{preview, scan};
    use super::*;
    use crate::SCHEMA;
    use minicode_protocol::sessions::{
        ImageBlock, ImageRef, PreviewKind, ReasoningBlock, ToolBlock, ToolPreview,
    };
    use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
    use rusqlite::Connection;

    async fn titled_needle() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            &dir.path().join("host.db"),
            &[
                minicode_platform::store::ModuleSchema {
                    id: "backend",
                    schema: BACKEND_SCHEMA,
                    migrations: &[],
                },
                minicode_platform::store::ModuleSchema {
                    id: "sessions",
                    schema: SCHEMA,
                    migrations: &[],
                },
            ],
        )
        .unwrap();
        store
            .write(|tx| {
                tx.execute_batch(
                    "INSERT INTO projects (id, cwd, name) VALUES ('p', '/p', 'p');
                     INSERT INTO sessions (id, project_id, app, status, revision, created_at,
                         updated_at, title, harness, archived, has_user_message,
                         needs_input, body)
                     VALUES ('s', 'p', 'minicode', 'idle', 1, 1, 1, 'needle', 'claude', 0,
                         1, 0, '{}');",
                )?;
                Ok(())
            })
            .await
            .unwrap();
        (dir, store)
    }

    fn needle() -> SessionSearchParams {
        SessionSearchParams {
            app: None,
            query: "needle".to_owned(),
            project_id: None,
            include_archived: false,
            per_session: false,
            limit: 80,
        }
    }

    #[tokio::test]
    async fn a_cancelled_search_stops_at_its_next_candidate() {
        let (_dir, store) = titled_needle().await;
        let scanned = |cancel: CancellationToken| {
            store.read(move |conn| Ok(scan(conn, AppId::MINICODE, &needle(), &cancel)))
        };
        let cancel = CancellationToken::new();
        cancel.cancel();
        let stopped = scanned(cancel).await.unwrap();
        assert!(
            matches!(stopped, Err(SessionError::Cancelled)),
            "{stopped:?}"
        );
        let found = scanned(CancellationToken::new()).await.unwrap().unwrap();
        assert_eq!(found.hits.len(), 1);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let searched = search(&store, AppId::MINICODE, needle(), cancel).await;
        assert!(
            matches!(searched, Err(SessionError::Cancelled)),
            "{searched:?}"
        );
    }

    #[tokio::test]
    async fn a_search_that_misses_never_reads_a_block_body() {
        let (dir, store) = titled_needle().await;
        store
            .write(|tx| {
                tx.execute(
                    "INSERT INTO session_blocks (session_id, block_id, ord, revision, body, \
                     search_text) VALUES ('s', 'b', 0, 1, ?1, 'haystack')",
                    [&"x".repeat(64 * 1024)],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        store.close().await.unwrap();
        let path = dir.path().join("host.db");
        let page_size = rusqlite::Connection::open(&path)
            .unwrap()
            .query_row("PRAGMA page_size", [], |row| row.get::<_, i64>(0))
            .unwrap();
        let page_size = usize::try_from(page_size).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let past_the_file = u32::try_from(bytes.len() / page_size + 100).unwrap();
        let mut broken = 0;
        for page in bytes.chunks_mut(page_size).skip(1) {
            if page[4..].iter().all(|byte| *byte == b'x') {
                page[..4].copy_from_slice(&past_the_file.to_be_bytes());
                broken += 1;
            }
        }
        assert!(broken > 1, "the body spans overflow pages");
        std::fs::write(&path, bytes).unwrap();
        let conn = rusqlite::Connection::open(&path).unwrap();
        let params = SessionSearchParams {
            query: "absent".to_owned(),
            ..needle()
        };
        let missed = scan(&conn, AppId::MINICODE, &params, &CancellationToken::new());
        assert_eq!(missed.unwrap().hits.len(), 0);
    }

    #[tokio::test]
    async fn candidates_are_read_in_index_order() {
        let (_dir, store) = titled_needle().await;
        let plans = store
            .read(|conn| {
                let plan = |sql: &str, params: &[&dyn rusqlite::ToSql]| {
                    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    let detail: Vec<String> = stmt
                        .query_map(params, |row| row.get(3))?
                        .collect::<Result<_, _>>()?;
                    Ok::<_, rusqlite::Error>(detail.join("; "))
                };
                Ok(vec![
                    plan(
                        PROJECT_CANDIDATES,
                        params!["%needle%", "%needle%", false, "p", "minicode"],
                    )?,
                    plan(
                        ALL_CANDIDATES,
                        params!["%needle%", "%needle%", false, "minicode"],
                    )?,
                ])
            })
            .await
            .unwrap();
        for plan in plans {
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        }
    }

    #[test]
    fn the_pattern_takes_wildcards_literally_and_the_first_200_characters() {
        assert_eq!(like_pattern(r"100%_\x"), r"%100\%\_\\x%");
        let long = "é".repeat(250);
        assert_eq!(like_pattern(&long), format!("%{}%", "é".repeat(200)));
    }

    #[test]
    fn previews_cut_42_bytes_around_the_match_on_character_boundaries() {
        assert_eq!(
            preview("find  the\n\tneedle here", "needle"),
            "find the needle here"
        );
        let text = format!("{}needle{}", "a".repeat(50), "b".repeat(50));
        assert_eq!(
            preview(&text, "needle"),
            format!("…{}needle{}…", "a".repeat(42), "b".repeat(42))
        );
        let text = format!("a{}needle", "😀".repeat(11));
        assert_eq!(
            preview(&text, "needle"),
            format!("…{}needle", "😀".repeat(11))
        );
        let text = format!("needle{}", "😀".repeat(20));
        assert_eq!(
            preview(&text, "needle"),
            format!("needle{}…", "😀".repeat(11))
        );
    }

    #[test]
    fn a_preview_without_the_match_keeps_the_first_84_characters() {
        let text = format!("a  b {}", "é".repeat(100));
        assert_eq!(preview(&text, "a  b"), format!("a b {}…", "é".repeat(80)));
        assert_eq!(preview("a  b", "a  b"), "a b");
    }

    #[test]
    fn search_text_holds_the_searched_roles_texts_only() {
        let mut preview = ToolPreview::new(PreviewKind::Search);
        preview.query = Some(" needle query ".to_owned());
        preview.path = Some("src".to_owned());
        let tool = Block::Tool(ToolBlock {
            id: "t".to_owned(),
            call_id: None,
            title: "Grep".to_owned(),
            kind: None,
            status: None,
            detail: Some("   ".to_owned()),
            preview: Some(preview),
            background: false,
            streaming: false,
            approval: None,
            agent_run: None,
        });
        assert_eq!(
            search_text(&tool).as_deref(),
            Some("Grep\nneedle query\nsrc")
        );
        let image = Block::Image(ImageBlock {
            id: "i".to_owned(),
            image: ImageRef {
                blob_id: "b".to_owned(),
                name: "chart.png".to_owned(),
                mime_type: "image/png".to_owned(),
                size: 1,
                alt: Some("A needle chart".to_owned()),
            },
        });
        assert_eq!(
            search_text(&image).as_deref(),
            Some("chart.png\nA needle chart")
        );
        let reasoning = Block::Reasoning(ReasoningBlock {
            id: "r".to_owned(),
            text: "needle".to_owned(),
            streaming: false,
        });
        assert_eq!(search_text(&reasoning), None);
    }

    #[test]
    fn search_text_omits_tool_detail_and_marks_non_empty_detail() {
        let mut preview = ToolPreview::new(PreviewKind::Search);
        preview.query = Some(" needle query ".to_owned());
        preview.path = Some("src".to_owned());
        let with_detail = Block::Tool(ToolBlock {
            id: "t1".to_owned(),
            call_id: None,
            title: "Grep".to_owned(),
            kind: None,
            status: None,
            detail: Some("very long tool detail payload".to_owned()),
            preview: Some(preview),
            background: false,
            streaming: false,
            approval: None,
            agent_run: None,
        });
        assert_eq!(
            search_text(&with_detail).as_deref(),
            Some("\nGrep\nneedle query\nsrc")
        );
        let detail_only = Block::Tool(ToolBlock {
            id: "t2".to_owned(),
            call_id: None,
            title: "   ".to_owned(),
            kind: None,
            status: None,
            detail: Some("only detail".to_owned()),
            preview: None,
            background: false,
            streaming: false,
            approval: None,
            agent_run: None,
        });
        assert_eq!(search_text(&detail_only).as_deref(), Some("\n"));
        let blank_tool = Block::Tool(ToolBlock {
            id: "t3".to_owned(),
            call_id: None,
            title: "   ".to_owned(),
            kind: None,
            status: None,
            detail: Some("   ".to_owned()),
            preview: None,
            background: false,
            streaming: false,
            approval: None,
            agent_run: None,
        });
        assert_eq!(search_text(&blank_tool), None);
    }

    #[test]
    fn json_like_pattern_matches_serde_json_encoded_ascii_and_unicode() {
        let conn = Connection::open_in_memory().unwrap();
        let mut stmt = conn.prepare("SELECT ?1 LIKE ?2 ESCAPE '\\'").unwrap();
        for code in 1u8..=127u8 {
            let ch = code as char;
            let query = format!("p{ch}s");
            let detail = format!("before p{ch}s after");
            let encoded = serde_json::to_string(&detail).unwrap();
            let pattern = json_like_pattern(&query);
            let matched: bool = stmt
                .query_row(params![encoded, pattern], |row| row.get(0))
                .unwrap();
            assert!(matched, "ASCII byte {code:#04x} failed to match");
        }
        for (detail, query) in [
            ("UPPER CASE DETAIL", "upper case"),
            ("café 日本語 😀", "CAFé 日本語 😀"),
            (
                "100%_\\ \"quoted\"\n\t\r\x01",
                "100%_\\ \"quoted\"\n\t\r\x01",
            ),
            (
                &format!("{}tail", "é".repeat(250)),
                &format!("{}tail", "é".repeat(250)),
            ),
        ] {
            let encoded = serde_json::to_string(detail).unwrap();
            let pattern = json_like_pattern(query);
            let matched: bool = stmt
                .query_row(params![encoded, pattern], |row| row.get(0))
                .unwrap();
            assert!(matched, "failed for query {query:?}");
        }
    }
}

use rusqlite::{ErrorCode as SqliteCode, InterruptHandle, OptionalExtension, params};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

mod legacy;
mod search;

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
    use minicode_protocol::history::SearchHitKind;
    use minicode_protocol::sessions::{
        AssistantBlock, ImageBlock, ImageRef, PreviewKind, ReasoningBlock, ToolBlock, ToolPreview,
        UserBlock,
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

    #[tokio::test]
    async fn ranked_search_prefers_recent_exact_phrase_over_older_and_looser_sessions() {
        let (_dir, store) = titled_needle().await;
        let day = 24 * 60 * 60 * 1_000_i64;
        let now = 1_800_000_000_000_i64;
        store
            .write(move |tx| {
                let insert_session = |id: &str, title: &str, updated_at: i64, archived: i64, body: &str| -> rusqlite::Result<()> {
                    tx.execute(
                        "INSERT INTO sessions (id, project_id, app, status, revision, created_at, \
                         updated_at, title, harness, archived, has_user_message, needs_input, body) \
                         VALUES (?1, 'p', 'minicode', 'idle', 1, ?3, ?3, ?2, 'claude', ?4, 1, 0, ?5)",
                        params![id, title, updated_at, archived, body],
                    )?;
                    Ok(())
                };
                let insert_block = |session_id: &str, ord: i64, block: &Block| -> rusqlite::Result<()> {
                    let body = serde_json::to_string(block).unwrap();
                    let st = search_text(block);
                    tx.execute(
                        "INSERT INTO session_blocks (session_id, block_id, ord, revision, body, search_text) \
                         VALUES (?1, ?2, ?3, 1, ?4, ?5)",
                        params![session_id, block.id(), ord, body, st],
                    )?;
                    Ok(())
                };
                let user = |id: &str, text: &str| {
                    Block::User(UserBlock {
                        id: id.to_owned(),
                        text: text.to_owned(),
                        ..UserBlock::default()
                    })
                };
                let assistant = |id: &str, text: &str| {
                    Block::Assistant(AssistantBlock {
                        id: id.to_owned(),
                        text: text.to_owned(),
                        streaming: false,
                    })
                };
                let tool = |id: &str, title: &str, detail: &str| {
                    Block::Tool(ToolBlock {
                        id: id.to_owned(),
                        call_id: None,
                        title: title.to_owned(),
                        kind: None,
                        status: Some("completed".to_owned()),
                        detail: Some(detail.to_owned()),
                        preview: None,
                        background: false,
                        streaming: false,
                        approval: None,
                        agent_run: None,
                    })
                };

                insert_session("old-phrase", "Legacy refactor", now - 60 * day, 0, "{}")?;
                for n in 0..5 {
                    insert_block(
                        "old-phrase",
                        n,
                        &user(&format!("u{n}"), "please fix auth refresh token flow"),
                    )?;
                }
                insert_session("recent-phrase", "Work item", now - 2 * day, 0, "{}")?;
                insert_block("recent-phrase", 0, &tool("t0", "grep", "fix auth refresh token"))?;
                insert_block("recent-phrase", 1, &assistant("a1", "working on fix auth refresh token"))?;
                insert_block("recent-phrase", 2, &user("u2", "we need to fix auth refresh token now"))?;

                insert_session(
                    "recent-auto-archived",
                    "Auto archived chat",
                    now - day,
                    1,
                    r#"{"archivedBy":{"kind":"daemon"}}"#,
                )?;
                insert_block(
                    "recent-auto-archived",
                    0,
                    &user("u0", "fix auth refresh token before release"),
                )?;

                insert_session(
                    "recent-manual-archived",
                    "Manually shelved",
                    now - day / 2,
                    1,
                    r#"{"archivedBy":{"kind":"user"}}"#,
                )?;
                insert_block(
                    "recent-manual-archived",
                    0,
                    &user("u0", "fix auth refresh token experiment"),
                )?;

                insert_session("recent-tool-only", "Log grep", now, 0, "{}")?;
                insert_block("recent-tool-only", 0, &user("u0", "run grep"))?;
                insert_block("recent-tool-only", 1, &tool("t1", "Grep", "fix auth refresh token"))?;

                insert_session("recent-near", "Token work", now, 0, "{}")?;
                insert_block(
                    "recent-near",
                    0,
                    &user("u0", "fix the broken auth session token refresh quickly"),
                )?;

                insert_session("recent-cross", "Fix login flow", now, 0, "{}")?;
                insert_block("recent-cross", 0, &user("u0", "auth refresh token expired"))?;

                insert_session("old-unrelated", "Unrelated old chat", now - 30 * day, 0, "{}")?;
                insert_block("old-unrelated", 0, &user("u0", "only mentions auth here"))?;
                Ok(())
            })
            .await
            .unwrap();

        let ranked = search(
            &store,
            AppId::MINICODE,
            SessionSearchParams {
                app: None,
                query: "fix auth refresh token".to_owned(),
                project_id: None,
                include_archived: true,
                per_session: true,
                limit: 80,
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();

        let messages: Vec<(&str, Option<u8>, bool, Option<&str>)> = ranked
            .hits
            .iter()
            .filter(|hit| hit.kind == SearchHitKind::Message)
            .map(|hit| {
                (
                    hit.session_id.as_str(),
                    hit.match_tier,
                    hit.archived,
                    hit.role.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            messages,
            vec![
                ("recent-auto-archived", Some(1), true, Some("user")),
                ("recent-phrase", Some(1), false, Some("user")),
                ("old-phrase", Some(1), false, Some("user")),
                ("recent-manual-archived", Some(1), true, Some("user")),
                ("recent-near", Some(2), false, Some("user")),
                ("recent-cross", Some(4), false, Some("user")),
            ]
        );

        let live_only = search(
            &store,
            AppId::MINICODE,
            SessionSearchParams {
                app: None,
                query: "fix auth refresh token".to_owned(),
                project_id: None,
                include_archived: false,
                per_session: true,
                limit: 80,
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(live_only.hits.iter().all(|hit| !hit.archived));
        assert_eq!(
            live_only
                .hits
                .iter()
                .filter(|hit| hit.kind == SearchHitKind::Message)
                .map(|hit| hit.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["recent-phrase", "old-phrase", "recent-near", "recent-cross",]
        );
    }

    #[tokio::test]
    async fn fts_index_survives_vacuum_into_updates_and_deletes() {
        let (dir, store) = titled_needle().await;
        store
            .write(|tx| {
                for n in 1..=4 {
                    tx.execute(
                        "INSERT INTO sessions (id, project_id, app, status, revision, created_at, \
                         updated_at, title, harness, archived, has_user_message, needs_input, body) \
                         VALUES (?1, 'p', 'minicode', 'idle', 1, ?2, ?2, ?3, 'claude', 0, 1, 0, '{}')",
                        params![format!("s{n}"), n as i64 * 100, format!("Session {n} alpha")],
                    )?;
                    let block = Block::User(UserBlock {
                        id: "u1".to_owned(),
                        text: format!("body token number_{n}"),
                        ..UserBlock::default()
                    });
                    tx.execute(
                        "INSERT INTO session_blocks (session_id, block_id, ord, revision, body, search_text) \
                         VALUES (?1, 'u1', 0, 1, ?2, ?3)",
                        params![
                            format!("s{n}"),
                            serde_json::to_string(&block).unwrap(),
                            search_text(&block)
                        ],
                    )?;
                }
                tx.execute("DELETE FROM sessions WHERE id IN ('s1', 's2')", [])?;
                tx.execute("UPDATE sessions SET title = 'Renamed zebra title' WHERE id = 's3'", [])?;
                let updated = Block::User(UserBlock {
                    id: "u1".to_owned(),
                    text: "updated quartz phrase".to_owned(),
                    ..UserBlock::default()
                });
                tx.execute(
                    "UPDATE session_blocks SET body = ?1, search_text = ?2 WHERE session_id = 's4' AND block_id = 'u1'",
                    params![serde_json::to_string(&updated).unwrap(), search_text(&updated)],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let backup = dir.path().join("vacuumed.db");
        store.close().await.unwrap();
        Connection::open(dir.path().join("host.db"))
            .unwrap()
            .execute("VACUUM INTO ?1", [backup.to_str().unwrap()])
            .unwrap();

        let conn = Connection::open(&backup).unwrap();
        let query_backup = |q: &str| {
            scan(
                &conn,
                AppId::MINICODE,
                &SessionSearchParams {
                    app: None,
                    query: q.to_owned(),
                    project_id: None,
                    include_archived: true,
                    per_session: true,
                    limit: 80,
                },
                &CancellationToken::new(),
            )
            .unwrap()
        };
        assert!(query_backup("number_1").hits.is_empty());
        assert!(query_backup("number_4").hits.is_empty());
        assert_eq!(
            query_backup("Renamed zebra")
                .hits
                .iter()
                .map(|h| h.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["s3"]
        );
        assert_eq!(
            query_backup("updated quartz phrase")
                .hits
                .iter()
                .map(|h| h.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["s4"]
        );
    }

    #[tokio::test]
    #[ignore = "manual release benchmark comparing FTS5 search against full LIKE scan"]
    async fn fts_search_benchmark_500_sessions_10k_blocks() {
        let (_dir, store) = titled_needle().await;
        let now = 1_800_000_000_000_i64;
        store
            .write(move |tx| {
                let mut sess_stmt = tx.prepare(
                    "INSERT INTO sessions (id, project_id, app, status, revision, created_at, \
                     updated_at, title, harness, archived, has_user_message, needs_input, body) \
                     VALUES (?1, 'p', 'minicode', 'idle', 1, ?2, ?2, ?3, 'claude', 0, 1, 0, '{}')",
                )?;
                let mut block_stmt = tx.prepare(
                    "INSERT INTO session_blocks (session_id, block_id, ord, revision, body, search_text) \
                     VALUES (?1, ?2, ?3, 1, ?4, ?5)",
                )?;
                for s in 0..500usize {
                    let sid = format!("bench-{s:04}");
                    let ts = now - (s as i64) * 3_600_000;
                    sess_stmt.execute(params![sid, ts, format!("Session {s:04} module_{:02}", s % 40)])?;
                    for b in 0..20usize {
                        let text = if s == 250 && b == 10 {
                            "we should optimize minicode search latency significantly today".to_owned()
                        } else {
                            format!(
                                "ordinary conversation message {s} block {b} discussing build pipeline \
                                 and workspace state with padding {}",
                                "alpha beta gamma delta ".repeat(20)
                            )
                        };
                        let block = Block::User(UserBlock {
                            id: format!("b{b:02}"),
                            text: text.clone(),
                            ..UserBlock::default()
                        });
                        let body = serde_json::to_string(&block).unwrap();
                        block_stmt.execute(params![sid, format!("b{b:02}"), b as i64, body, text])?;
                    }
                }
                Ok(())
            })
            .await
            .unwrap();

        let params = SessionSearchParams {
            app: None,
            query: "optimize minicode search latency".to_owned(),
            project_id: None,
            include_archived: true,
            per_session: true,
            limit: 80,
        };
        let mut fts_us = Vec::new();
        for _ in 0..15 {
            let start = std::time::Instant::now();
            let res = search(
                &store,
                AppId::MINICODE,
                params.clone(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
            assert_eq!(res.hits.len(), 1);
            assert_eq!(res.hits[0].session_id, "bench-0250");
            fts_us.push(start.elapsed().as_micros());
        }
        fts_us.sort();
        let (like_us, single_fts_us, plans) = store
            .read(|conn| {
                let mut single = Vec::new();
                for _ in 0..15 {
                    let start = std::time::Instant::now();
                    let count: i64 = conn.query_row(
                        "SELECT count(*) FROM session_blocks_fts WHERE session_blocks_fts MATCH '\"optimize minicode search latency\"'",
                        [],
                        |row| row.get(0),
                    )?;
                    assert_eq!(count, 1);
                    single.push(start.elapsed().as_micros());
                }
                single.sort();
                let mut plan_stmt = conn.prepare(
                    "EXPLAIN QUERY PLAN WITH matched AS MATERIALIZED (
                        SELECT rowid AS doc_id FROM session_blocks_fts WHERE session_blocks_fts MATCH '\"optimize minicode search latency\"'
                    ) SELECT d.session_id FROM matched m JOIN search_block_docs d ON d.doc_id = m.doc_id",
                )?;
                let plans: Vec<String> = plan_stmt
                    .query_map([], |row| row.get(3))?
                    .collect::<Result<_, _>>()?;
                let mut times = Vec::new();
                for _ in 0..5 {
                    let start = std::time::Instant::now();
                    let mut stmt = conn.prepare(ALL_CANDIDATES)?;
                    let rows: Vec<String> = stmt
                        .query_map(
                            params![
                                "%optimize minicode search latency%",
                                "%optimize minicode search latency%",
                                true,
                                "minicode"
                            ],
                            |row| row.get(0),
                        )?
                        .collect::<Result<_, _>>()?;
                    assert_eq!(rows, vec!["bench-0250"]);
                    times.push(start.elapsed().as_micros());
                }
                Ok((times, single, plans))
            })
            .await
            .unwrap();
        let mut like_sorted = like_us;
        like_sorted.sort();
        eprintln!(
            "BENCH backend_10k_blocks: fts_full_ms={:.3} single_fts_ms={:.3} like_median_ms={:.3} plans={plans:?}",
            fts_us[fts_us.len() / 2] as f64 / 1000.0,
            single_fts_us[single_fts_us.len() / 2] as f64 / 1000.0,
            like_sorted[like_sorted.len() / 2] as f64 / 1000.0,
        );
    }
}

use rusqlite::{Connection, params};
use tokio_util::sync::CancellationToken;

use minicode_kernel::testing;
use minicode_protocol::AppId;
use minicode_protocol::history::{
    SearchHitKind, SessionSearchHit, SessionSearchParams, SessionSearchResult,
};
use minicode_protocol::sessions::Block;

use super::super::errors::SessionError;
use super::super::store::decode;
use super::search::{
    Candidate, SEARCH_CANDIDATE, SEARCH_CANDIDATES, SEARCH_MESSAGE_HITS, SEARCH_TITLE_HITS,
    all_prefix_expr, harness, preview,
};
use super::{role, texts};

const FTS_LEGACY_CANDIDATES: usize = 2_000;
const LIKE_PREFIX_CHARS: usize = 200;

macro_rules! block_matches {
    () => {
        "((b.search_text LIKE ?1 ESCAPE '\\' \
           AND (instr(?1, char(10)) = 0 OR unicode(b.search_text) <> 10 OR EXISTS ( \
               SELECT 1 FROM json_each(CASE WHEN json_valid(b.body) THEN \
                   json_extract(b.body, '$.title', '$.preview.query', '$.preview.path', \
                                '$.preview.output', '$.preview.title') END) \
               WHERE value LIKE ?1 ESCAPE '\\'))) \
         OR (b.search_text = '' \
             AND CASE WHEN json_valid(b.body) THEN json_extract(b.body, '$.text') END \
                 LIKE ?1 ESCAPE '\\') \
         OR (unicode(b.search_text) = 10 \
             AND b.body LIKE ?2 ESCAPE '\\' \
             AND CASE WHEN json_valid(b.body) THEN json_extract(b.body, '$.detail') END \
                 LIKE ?1 ESCAPE '\\'))"
    };
}

pub(super) const PROJECT_CANDIDATES: &str = concat!(
    "SELECT s.id, p.cwd, s.harness, s.title, s.updated_at, s.archived \
     FROM sessions s JOIN projects p ON p.id = s.project_id \
     WHERE s.project_id = ?4 AND s.app = ?5 AND s.has_user_message = 1 AND s.inbox_ask = 0 \
     AND (?3 OR s.archived = 0) \
     AND (s.title LIKE ?1 ESCAPE '\\' OR EXISTS (SELECT 1 FROM session_blocks b \
          WHERE b.session_id = s.id AND ",
    block_matches!(),
    ")) ORDER BY s.updated_at DESC, s.id"
);

pub(super) const ALL_CANDIDATES: &str = concat!(
    "SELECT s.id, p.cwd, s.harness, s.title, s.updated_at, s.archived \
     FROM sessions s JOIN projects p ON p.id = s.project_id \
     WHERE s.app = ?4 AND s.has_user_message = 1 AND s.inbox_ask = 0 \
     AND (?3 OR s.archived = 0) \
     AND (s.title LIKE ?1 ESCAPE '\\' OR EXISTS (SELECT 1 FROM session_blocks b \
          WHERE b.session_id = s.id AND ",
    block_matches!(),
    ")) ORDER BY s.updated_at DESC, s.id"
);

const CANDIDATE_BLOCKS: &str = concat!(
    "SELECT b.block_id, b.body FROM session_blocks b \
     WHERE b.session_id = ?3 AND ",
    block_matches!(),
    " ORDER BY b.ord"
);

const FTS_LEGACY_CANDIDATES_QUERY: &str = "
    WITH title_sessions AS (
        SELECT d.session_id
        FROM sessions_title_fts f
        CROSS JOIN search_session_docs d ON d.doc_id = f.rowid
        WHERE sessions_title_fts MATCH ?1
    ),
    block_sessions AS (
        SELECT DISTINCT d.session_id
        FROM session_blocks_fts f
        CROSS JOIN search_block_docs d ON d.doc_id = f.rowid
        WHERE session_blocks_fts MATCH ?1
    ),
    streaming_sessions AS (
        SELECT DISTINCT b.session_id
        FROM session_blocks b
        WHERE b.search_text = ''
    ),
    all_ids AS (
        SELECT session_id FROM title_sessions
        UNION
        SELECT session_id FROM block_sessions
        UNION
        SELECT session_id FROM streaming_sessions
    )
    SELECT s.id, p.cwd, s.harness, s.title, s.updated_at, s.archived
    FROM all_ids a
    CROSS JOIN sessions s ON s.id = a.session_id
    CROSS JOIN projects p ON p.id = s.project_id
    WHERE s.app = ?2
      AND s.has_user_message = 1
      AND s.inbox_ask = 0
      AND (?3 OR s.archived = 0)
      AND (?4 IS NULL OR s.project_id = ?4)
    ORDER BY s.updated_at DESC, s.id ASC
    LIMIT ?5
";

const FTS_LEGACY_SESSION_BLOCKS_QUERY: &str = "
    WITH matched AS (
        SELECT d.block_id
        FROM session_blocks_fts f
        CROSS JOIN search_block_docs d ON d.doc_id = f.rowid
        WHERE session_blocks_fts MATCH ?1
          AND d.session_id = ?2
        UNION
        SELECT b.block_id
        FROM session_blocks b
        WHERE b.session_id = ?2 AND b.search_text = ''
    )
    SELECT b.block_id, b.body
    FROM matched m
    CROSS JOIN session_blocks b ON b.session_id = ?2 AND b.block_id = m.block_id
    ORDER BY b.ord ASC
";

pub(super) fn scan_legacy_fts(
    conn: &Connection,
    owner: AppId,
    params: &SessionSearchParams,
    tokens: &[String],
    cancel: &CancellationToken,
) -> Result<SessionSearchResult, SessionError> {
    let query = params.query.trim();
    let needle = query.to_lowercase();
    let expr = all_prefix_expr(tokens);
    let mut candidates = conn.prepare_cached(FTS_LEGACY_CANDIDATES_QUERY)?;
    let mut rows = candidates.query(params![
        expr,
        owner.as_str(),
        params.include_archived,
        params.project_id.as_deref(),
        i64::try_from(FTS_LEGACY_CANDIDATES + 1).unwrap_or(2001)
    ])?;
    let mut blocks = conn.prepare_cached(FTS_LEGACY_SESSION_BLOCKS_QUERY)?;
    let (mut titles, mut messages) = (Vec::new(), Vec::new());
    let (mut tested, mut truncated) = (0, false);

    while let Some(row) = rows.next()? {
        testing::pause(SEARCH_CANDIDATE);
        if cancel.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        tested += 1;
        if tested > FTS_LEGACY_CANDIDATES {
            truncated = true;
            break;
        }
        let candidate = Candidate {
            id: row.get(0)?,
            cwd: row.get(1)?,
            harness: harness(&row.get::<_, String>(2)?)?,
            title: row.get(3)?,
            updated_at: row.get(4)?,
            archived: row.get::<_, i64>(5)? != 0,
        };
        let title_hit = candidate.title.to_lowercase().contains(&needle);
        if title_hit && titles.len() < SEARCH_TITLE_HITS {
            titles.push(candidate.hit(SearchHitKind::Conversation, None));
        }
        if messages.len() >= SEARCH_MESSAGE_HITS {
            if !title_hit && titles.len() >= SEARCH_TITLE_HITS {
                truncated = true;
                break;
            }
            continue;
        }
        let mut found = blocks.query(params![expr.as_str(), candidate.id.as_str()])?;
        while let Some(block) = found.next()? {
            let (block_id, body): (String, String) = (block.get(0)?, block.get(1)?);
            let block: Block = decode(&body, || {
                format!("block {block_id} of session {}", candidate.id)
            })?;
            let block_texts = texts(&block);
            let Some(text) = block_texts
                .iter()
                .find(|text| text.to_lowercase().contains(&needle))
            else {
                continue;
            };
            messages.push(SessionSearchHit {
                block_id: Some(block_id),
                role: Some(role(&block).to_owned()),
                preview: preview(text, &needle),
                ..candidate.hit(SearchHitKind::Message, None)
            });
            if messages.len() >= SEARCH_MESSAGE_HITS {
                truncated = true;
                break;
            }
        }
    }
    let titles_full = titles.len() >= SEARCH_TITLE_HITS;
    let mut hits = titles;
    hits.extend(messages);
    let limit = params.limit as usize;
    truncated = truncated || titles_full || hits.len() > limit;
    hits.truncate(limit);
    Ok(SessionSearchResult { hits, truncated })
}

pub(super) fn scan_like(
    conn: &Connection,
    owner: AppId,
    params: &SessionSearchParams,
    cancel: &CancellationToken,
    dedupe_sessions: bool,
) -> Result<SessionSearchResult, SessionError> {
    let query = params.query.trim();
    let needle = query.to_lowercase();
    let pattern = like_pattern(query);
    let json_pattern = json_like_pattern(query);
    let mut candidates = conn.prepare(if params.project_id.is_some() {
        PROJECT_CANDIDATES
    } else {
        ALL_CANDIDATES
    })?;
    let mut rows = match &params.project_id {
        Some(project) => candidates.query(params![
            pattern,
            json_pattern,
            params.include_archived,
            project,
            owner.as_str()
        ])?,
        None => candidates.query(params![
            pattern,
            json_pattern,
            params.include_archived,
            owner.as_str()
        ])?,
    };
    let mut blocks = conn.prepare(CANDIDATE_BLOCKS)?;
    let (mut titles, mut messages) = (Vec::new(), Vec::new());
    let (mut tested, mut truncated) = (0, false);
    while let Some(row) = rows.next()? {
        testing::pause(SEARCH_CANDIDATE);
        if cancel.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        tested += 1;
        if tested > SEARCH_CANDIDATES {
            truncated = true;
            break;
        }
        let candidate = Candidate {
            id: row.get(0)?,
            cwd: row.get(1)?,
            harness: harness(&row.get::<_, String>(2)?)?,
            title: row.get(3)?,
            updated_at: row.get(4)?,
            archived: row.get::<_, i64>(5)? != 0,
        };
        let title_hit = candidate.title.to_lowercase().contains(&needle);
        if title_hit && titles.len() < SEARCH_TITLE_HITS {
            titles.push(candidate.hit(SearchHitKind::Conversation, dedupe_sessions.then_some(0)));
        }
        if messages.len() >= SEARCH_MESSAGE_HITS {
            if !title_hit && titles.len() >= SEARCH_TITLE_HITS {
                truncated = true;
                break;
            }
            continue;
        }
        let mut found = blocks.query(params![pattern, json_pattern, candidate.id])?;
        while let Some(block) = found.next()? {
            let (block_id, body): (String, String) = (block.get(0)?, block.get(1)?);
            let block: Block = decode(&body, || {
                format!("block {block_id} of session {}", candidate.id)
            })?;
            if dedupe_sessions && matches!(block, Block::Tool(_)) {
                continue;
            }
            let block_texts = texts(&block);
            let Some(text) = block_texts
                .iter()
                .find(|text| text.to_lowercase().contains(&needle))
            else {
                continue;
            };
            messages.push(SessionSearchHit {
                block_id: Some(block_id),
                role: Some(role(&block).to_owned()),
                preview: preview(text, &needle),
                ..candidate.hit(SearchHitKind::Message, dedupe_sessions.then_some(1))
            });
            if dedupe_sessions {
                break;
            }
            if messages.len() >= SEARCH_MESSAGE_HITS {
                truncated = true;
                break;
            }
        }
    }
    let titles_full = titles.len() >= SEARCH_TITLE_HITS;
    let mut hits = titles;
    hits.extend(messages);
    let limit = params.limit as usize;
    truncated = truncated || titles_full || hits.len() > limit;
    hits.truncate(limit);
    Ok(SessionSearchResult { hits, truncated })
}

fn escape_like(text: &str) -> String {
    let mut pattern = String::with_capacity(text.len() + 2);
    pattern.push('%');
    for ch in text.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    pattern
}

pub(super) fn like_pattern(query: &str) -> String {
    let prefix: String = query.chars().take(LIKE_PREFIX_CHARS).collect();
    escape_like(&prefix)
}

pub(super) fn json_like_pattern(query: &str) -> String {
    let prefix: String = query.chars().take(LIKE_PREFIX_CHARS).collect();
    let encoded = serde_json::to_string(&prefix).expect("a string always encodes as JSON");
    escape_like(&encoded[1..encoded.len() - 1])
}

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use tokio_util::sync::CancellationToken;

use minicode_kernel::testing;
use minicode_protocol::history::{
    SearchHitKind, SessionSearchHit, SessionSearchParams, SessionSearchResult,
};
use minicode_protocol::sessions::Block;
use minicode_protocol::{AppId, HarnessId};

use super::super::errors::SessionError;
use super::super::store::{SessionStore, decode};
use super::legacy::scan_like;
use super::{role, texts};

pub(super) const SEARCH_CANDIDATES: usize = 400;
pub(super) const SEARCH_TITLE_HITS: usize = 40;
pub(super) const SEARCH_MESSAGE_HITS: usize = 40;
pub(super) const SEARCH_HITS: u64 = 80;
const FTS_MAX_TOKENS: usize = 24;
const NEAR_DISTANCE: usize = 12;
const CROSS_BLOCK_MAX_TOKENS: usize = 6;
const CROSS_BLOCK_TOKEN_CAP: i64 = 500;
const PREVIEW_RADIUS: usize = 42;
const RANKED_PREVIEW_RADIUS: usize = 56;
const PREVIEW_CHARS: usize = 84;
pub(super) const SEARCH_CANDIDATE: &str = "sessions.search.candidate";

pub(super) struct Candidate {
    pub(super) id: String,
    pub(super) cwd: String,
    pub(super) harness: HarnessId,
    pub(super) title: String,
    pub(super) updated_at: i64,
    pub(super) archived: bool,
}

impl Candidate {
    pub(super) fn hit(&self, kind: SearchHitKind, match_tier: Option<u8>) -> SessionSearchHit {
        SessionSearchHit {
            kind,
            session_id: self.id.clone(),
            cwd: self.cwd.clone(),
            harness: self.harness,
            title: self.title.clone(),
            updated_at: self.updated_at,
            block_id: None,
            role: None,
            preview: String::new(),
            archived: self.archived,
            match_tier,
        }
    }
}

const FTS_TITLE_QUERY: &str = "
    WITH matched AS MATERIALIZED (
        SELECT rowid AS doc_id
        FROM sessions_title_fts
        WHERE sessions_title_fts MATCH ?1
    )
    SELECT
        s.id,
        p.cwd,
        s.harness,
        s.title,
        s.updated_at,
        s.archived,
        CASE
            WHEN s.archived = 1
                AND COALESCE(
                    CASE WHEN json_valid(s.body) THEN json_extract(s.body, '$.archivedBy.kind') END,
                    ''
                ) != 'daemon'
            THEN 1
            ELSE 0
        END AS manual_archived
    FROM matched m
    CROSS JOIN search_session_docs d ON d.doc_id = m.doc_id
    CROSS JOIN sessions s ON s.id = d.session_id
    CROSS JOIN projects p ON p.id = s.project_id
    WHERE s.app = ?2
      AND s.has_user_message = 1
      AND s.inbox_ask = 0
      AND (?3 OR s.archived = 0)
      AND (?4 IS NULL OR s.project_id = ?4)
    ORDER BY manual_archived ASC, s.updated_at DESC, s.id ASC
    LIMIT ?5
";

const FTS_MESSAGE_PER_SESSION_QUERY: &str = "
    WITH per_session AS (
        SELECT
            d.session_id,
            d.block_id,
            d.role_rank,
            MIN((d.role_rank * 281474976710656) - d.doc_id) AS best_key
        FROM session_blocks_fts f
        CROSS JOIN search_block_docs d ON d.doc_id = f.rowid
        WHERE session_blocks_fts MATCH ?1
        GROUP BY d.session_id
    )
    SELECT
        s.id,
        p.cwd,
        s.harness,
        s.title,
        s.updated_at,
        s.archived,
        CASE
            WHEN s.archived = 1
                AND COALESCE(
                    CASE WHEN json_valid(s.body) THEN json_extract(s.body, '$.archivedBy.kind') END,
                    ''
                ) != 'daemon'
            THEN 1
            ELSE 0
        END AS manual_archived,
        ps.block_id,
        ps.role_rank
    FROM per_session ps
    CROSS JOIN sessions s ON s.id = ps.session_id
    CROSS JOIN projects p ON p.id = s.project_id
    WHERE s.app = ?2
      AND s.has_user_message = 1
      AND s.inbox_ask = 0
      AND (?3 OR s.archived = 0)
      AND (?4 IS NULL OR s.project_id = ?4)
    ORDER BY manual_archived ASC,
             s.updated_at DESC,
             ps.role_rank ASC,
             s.id ASC
    LIMIT ?5
";

const TOKEN_SESSIONS_QUERY: &str = "
    WITH block_per_session AS (
        SELECT
            d.session_id,
            d.block_id,
            d.role_rank,
            d.doc_id,
            MIN((d.role_rank * 281474976710656) - d.doc_id) AS best_key
        FROM session_blocks_fts f
        CROSS JOIN search_block_docs d ON d.doc_id = f.rowid
        WHERE session_blocks_fts MATCH ?1
        GROUP BY d.session_id
    ),
    title_hits AS (
        SELECT
            d.session_id,
            NULL AS block_id,
            9 AS role_rank,
            -1 AS doc_id,
            2533274790395904 AS best_key
        FROM sessions_title_fts f
        CROSS JOIN search_session_docs d ON d.doc_id = f.rowid
        WHERE sessions_title_fts MATCH ?1
    ),
    per_session AS (
        SELECT
            session_id,
            block_id,
            role_rank,
            doc_id,
            MIN(best_key) AS final_key
        FROM (
            SELECT session_id, block_id, role_rank, doc_id, best_key FROM block_per_session
            UNION ALL
            SELECT session_id, block_id, role_rank, doc_id, best_key FROM title_hits
        )
        GROUP BY session_id
    )
    SELECT
        s.id,
        p.cwd,
        s.harness,
        s.title,
        s.updated_at,
        s.archived,
        CASE
            WHEN s.archived = 1
                AND COALESCE(
                    CASE WHEN json_valid(s.body) THEN json_extract(s.body, '$.archivedBy.kind') END,
                    ''
                ) != 'daemon'
            THEN 1
            ELSE 0
        END AS manual_archived,
        ps.block_id,
        ps.role_rank,
        ps.doc_id
    FROM per_session ps
    CROSS JOIN sessions s ON s.id = ps.session_id
    CROSS JOIN projects p ON p.id = s.project_id
    WHERE s.app = ?2
      AND s.has_user_message = 1
      AND s.inbox_ask = 0
      AND (?3 OR s.archived = 0)
      AND (?4 IS NULL OR s.project_id = ?4)
    ORDER BY manual_archived ASC, s.updated_at DESC, s.id ASC
    LIMIT ?5
";

const STREAMING_BLOCKS_QUERY: &str = "
    SELECT
        s.id,
        p.cwd,
        s.harness,
        s.title,
        s.updated_at,
        s.archived,
        CASE
            WHEN s.archived = 1
                AND COALESCE(
                    CASE WHEN json_valid(s.body) THEN json_extract(s.body, '$.archivedBy.kind') END,
                    ''
                ) != 'daemon'
            THEN 1
            ELSE 0
        END AS manual_archived,
        b.block_id,
        b.body
    FROM session_blocks b
    CROSS JOIN sessions s ON s.id = b.session_id
    CROSS JOIN projects p ON p.id = s.project_id
    WHERE b.search_text = ''
      AND s.app = ?1
      AND s.has_user_message = 1
      AND s.inbox_ask = 0
      AND (?2 OR s.archived = 0)
      AND (?3 IS NULL OR s.project_id = ?3)
    ORDER BY s.updated_at DESC, s.id ASC, b.ord DESC
";

pub(super) fn scan(
    conn: &Connection,
    owner: AppId,
    params: &SessionSearchParams,
    cancel: &CancellationToken,
) -> Result<SessionSearchResult, SessionError> {
    let query = params.query.trim();
    if query.is_empty() {
        return Ok(SessionSearchResult::default());
    }
    if let Some(project_id) = &params.project_id {
        SessionStore::project(conn, project_id)?;
    }
    if !params.per_session {
        return scan_like(conn, owner, params, cancel, false);
    }
    let tokens = extract_tokens(query);
    if tokens.is_empty() {
        return scan_like(conn, owner, params, cancel, true);
    }
    scan_ranked_fts(conn, owner, params, &tokens, cancel)
}

fn extract_tokens(query: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut start = None;
    for (idx, ch) in query.char_indices() {
        if ch.is_alphanumeric() {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(begin) = start.take() {
            tokens.push(query[begin..idx].to_owned());
            if tokens.len() >= FTS_MAX_TOKENS {
                break;
            }
        }
    }
    if let Some(begin) = start
        && tokens.len() < FTS_MAX_TOKENS
    {
        tokens.push(query[begin..].to_owned());
    }
    tokens
}

fn fts_quote(token: &str) -> String {
    let escaped = token.replace('"', "\"\"");
    format!("\"{escaped}\"")
}

fn dedup_tokens(tokens: &[String]) -> Vec<&str> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for token in tokens {
        let lowered = token.to_lowercase();
        if seen.insert(lowered) {
            out.push(token.as_str());
        }
    }
    out
}

fn phrase_expr(tokens: &[String]) -> String {
    let joined = tokens.join(" ").replace('"', "\"\"");
    format!("\"{joined}\"")
}

fn near_expr(tokens: &[String], distance: usize) -> String {
    let terms = tokens
        .iter()
        .map(|token| fts_quote(token))
        .collect::<Vec<_>>()
        .join(" ");
    format!("NEAR({terms}, {distance})")
}

fn and_expr(tokens: &[String], prefix_last: bool) -> String {
    let unique = dedup_tokens(tokens);
    let last_idx = unique.len().saturating_sub(1);
    unique
        .into_iter()
        .enumerate()
        .map(|(index, token)| {
            if prefix_last && index == last_idx && token.chars().count() >= 2 {
                format!("{}*", fts_quote(token))
            } else {
                fts_quote(token)
            }
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

struct RankedTitle {
    tier: u8,
    manual_archived: i64,
    updated_at: i64,
    hit: SessionSearchHit,
}

struct RankedMessage {
    tier: u8,
    manual_archived: i64,
    updated_at: i64,
    role_rank: i64,
    hit: SessionSearchHit,
}

struct RankedEntry {
    tier: u8,
    manual_archived: i64,
    updated_at: i64,
    kind_rank: u8,
    role_rank: i64,
    hit: SessionSearchHit,
}

fn scan_ranked_fts(
    conn: &Connection,
    owner: AppId,
    params: &SessionSearchParams,
    tokens: &[String],
    cancel: &CancellationToken,
) -> Result<SessionSearchResult, SessionError> {
    if cancel.is_cancelled() {
        return Err(SessionError::Cancelled);
    }
    let query = params.query.trim();
    let needle = query.to_lowercase();
    let mut titles: Vec<RankedTitle> = Vec::new();
    let mut title_seen = HashSet::new();
    let mut truncated = false;

    let mut title_stmt = conn.prepare_cached(FTS_TITLE_QUERY)?;
    let title_passes: Vec<(u8, String)> = {
        let mut passes = vec![(0u8, phrase_expr(tokens))];
        if tokens.len() > 1 || tokens[0].chars().count() >= 2 {
            let prefix_pass = and_expr(tokens, true);
            if prefix_pass != passes[0].1 {
                passes.push((3u8, prefix_pass));
            }
        }
        passes
    };

    for (tier, expr) in title_passes {
        if cancel.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        if titles.len() >= SEARCH_TITLE_HITS {
            break;
        }
        let fetch_limit = i64::try_from(SEARCH_TITLE_HITS + title_seen.len() + 1).unwrap_or(100);
        let mut rows = title_stmt.query(params![
            expr,
            owner.as_str(),
            params.include_archived,
            params.project_id.as_deref(),
            fetch_limit
        ])?;
        while let Some(row) = rows.next()? {
            testing::pause(SEARCH_CANDIDATE);
            if cancel.is_cancelled() {
                return Err(SessionError::Cancelled);
            }
            let id: String = row.get(0)?;
            if !title_seen.insert(id.clone()) {
                continue;
            }
            if titles.len() >= SEARCH_TITLE_HITS {
                truncated = true;
                break;
            }
            let manual_archived: i64 = row.get(6)?;
            let candidate = Candidate {
                id,
                cwd: row.get(1)?,
                harness: harness(&row.get::<_, String>(2)?)?,
                title: row.get(3)?,
                updated_at: row.get(4)?,
                archived: row.get::<_, i64>(5)? != 0,
            };
            let updated_at = candidate.updated_at;
            titles.push(RankedTitle {
                tier,
                manual_archived,
                updated_at,
                hit: candidate.hit(SearchHitKind::Conversation, Some(tier)),
            });
        }
    }

    let mut msg_by_session: HashMap<String, RankedMessage> = HashMap::new();
    let mut msg_stmt = conn.prepare_cached(FTS_MESSAGE_PER_SESSION_QUERY)?;
    let mut body_stmt = conn.prepare_cached(
        "SELECT body FROM session_blocks WHERE session_id = ?1 AND block_id = ?2",
    )?;

    let message_passes: Vec<(u8, String)> = {
        let mut passes = vec![(1u8, phrase_expr(tokens))];
        if tokens.len() > 1 {
            passes.push((2u8, near_expr(tokens, NEAR_DISTANCE)));
        }
        if tokens.len() > 1 || tokens[0].chars().count() >= 2 {
            let and_pass = and_expr(tokens, true);
            if !passes.iter().any(|(_, expr)| expr == &and_pass) {
                passes.push((3u8, and_pass));
            }
        }
        passes
    };

    for (tier, expr) in message_passes {
        if cancel.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        if msg_by_session.len() >= SEARCH_MESSAGE_HITS {
            break;
        }
        let fetch_limit =
            i64::try_from(SEARCH_MESSAGE_HITS + msg_by_session.len() + 1).unwrap_or(100);
        let mut rows = msg_stmt.query(params![
            expr,
            owner.as_str(),
            params.include_archived,
            params.project_id.as_deref(),
            fetch_limit
        ])?;
        while let Some(row) = rows.next()? {
            testing::pause(SEARCH_CANDIDATE);
            if cancel.is_cancelled() {
                return Err(SessionError::Cancelled);
            }
            let id: String = row.get(0)?;
            if msg_by_session.contains_key(&id) {
                continue;
            }
            if msg_by_session.len() >= SEARCH_MESSAGE_HITS {
                truncated = true;
                break;
            }
            let block_id: String = row.get(7)?;
            let role_rank: i64 = row.get(8)?;
            let manual_archived: i64 = row.get(6)?;
            let Some(body): Option<String> = body_stmt
                .query_row(params![id.as_str(), block_id.as_str()], |row| row.get(0))
                .optional()?
            else {
                continue;
            };
            let block: Block = decode(&body, || format!("block {block_id} of session {id}"))?;
            let block_texts = texts(&block);
            let Some(text) = best_matching_text(&block_texts, &needle, tokens) else {
                continue;
            };
            let candidate = Candidate {
                id: id.clone(),
                cwd: row.get(1)?,
                harness: harness(&row.get::<_, String>(2)?)?,
                title: row.get(3)?,
                updated_at: row.get(4)?,
                archived: row.get::<_, i64>(5)? != 0,
            };
            let updated_at = candidate.updated_at;
            let hit = SessionSearchHit {
                block_id: Some(block_id),
                role: Some(role(&block).to_owned()),
                preview: smart_preview(text, &needle, tokens, RANKED_PREVIEW_RADIUS),
                ..candidate.hit(SearchHitKind::Message, Some(tier))
            };
            msg_by_session.insert(
                id,
                RankedMessage {
                    tier,
                    manual_archived,
                    updated_at,
                    role_rank,
                    hit,
                },
            );
        }
    }

    add_streaming_ranked_hits(
        conn,
        owner,
        params,
        tokens,
        &needle,
        &mut msg_by_session,
        cancel,
    )?;

    if msg_by_session.len() < SEARCH_MESSAGE_HITS
        && tokens.len() > 1
        && tokens.len() <= CROSS_BLOCK_MAX_TOKENS
    {
        add_cross_block_hits(
            conn,
            owner,
            params,
            tokens,
            &needle,
            &mut msg_by_session,
            &mut truncated,
            cancel,
        )?;
    }

    let mut ranked_messages: Vec<RankedMessage> = msg_by_session.into_values().collect();
    ranked_messages.sort_by(|a, b| {
        a.tier
            .cmp(&b.tier)
            .then_with(|| a.manual_archived.cmp(&b.manual_archived))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.role_rank.cmp(&b.role_rank))
            .then_with(|| a.hit.session_id.cmp(&b.hit.session_id))
    });
    if ranked_messages.len() > SEARCH_MESSAGE_HITS {
        truncated = true;
        ranked_messages.truncate(SEARCH_MESSAGE_HITS);
    }

    let mut combined: Vec<RankedEntry> = titles
        .into_iter()
        .map(|entry| RankedEntry {
            tier: entry.tier,
            manual_archived: entry.manual_archived,
            updated_at: entry.updated_at,
            kind_rank: 0,
            role_rank: 0,
            hit: entry.hit,
        })
        .chain(ranked_messages.into_iter().map(|entry| RankedEntry {
            tier: entry.tier,
            manual_archived: entry.manual_archived,
            updated_at: entry.updated_at,
            kind_rank: 1,
            role_rank: entry.role_rank,
            hit: entry.hit,
        }))
        .collect();
    combined.sort_by(|a, b| {
        a.tier
            .cmp(&b.tier)
            .then_with(|| a.manual_archived.cmp(&b.manual_archived))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.kind_rank.cmp(&b.kind_rank))
            .then_with(|| a.role_rank.cmp(&b.role_rank))
            .then_with(|| a.hit.session_id.cmp(&b.hit.session_id))
    });
    let mut hits: Vec<SessionSearchHit> = combined.into_iter().map(|entry| entry.hit).collect();
    let limit = params.limit as usize;
    truncated = truncated || hits.len() > limit;
    hits.truncate(limit);
    Ok(SessionSearchResult { hits, truncated })
}

struct CrossCandidate {
    candidate: Candidate,
    manual_archived: i64,
    best_block: Option<(i64, i64, String)>,
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal search helper sharing query state"
)]
fn add_cross_block_hits(
    conn: &Connection,
    owner: AppId,
    params: &SessionSearchParams,
    tokens: &[String],
    needle: &str,
    msg_by_session: &mut HashMap<String, RankedMessage>,
    truncated: &mut bool,
    cancel: &CancellationToken,
) -> Result<(), SessionError> {
    let unique = dedup_tokens(tokens);
    if unique.len() < 2 {
        return Ok(());
    }
    let mut token_stmt = conn.prepare_cached(TOKEN_SESSIONS_QUERY)?;
    let last_idx = unique.len() - 1;
    let mut common: Option<HashMap<String, CrossCandidate>> = None;

    for (index, token) in unique.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        let expr = if index == last_idx && token.chars().count() >= 2 {
            format!("{}*", fts_quote(token))
        } else {
            fts_quote(token)
        };
        let mut rows = token_stmt.query(params![
            expr,
            owner.as_str(),
            params.include_archived,
            params.project_id.as_deref(),
            CROSS_BLOCK_TOKEN_CAP
        ])?;
        let mut found = HashMap::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            if msg_by_session.contains_key(&id) {
                continue;
            }
            let manual_archived: i64 = row.get(6)?;
            let block_id: Option<String> = row.get(7)?;
            let role_rank: i64 = row.get(8)?;
            let ord: i64 = row.get(9)?;
            let best_block = block_id.map(|bid| (role_rank, ord, bid));
            found.insert(
                id.clone(),
                CrossCandidate {
                    candidate: Candidate {
                        id,
                        cwd: row.get(1)?,
                        harness: harness(&row.get::<_, String>(2)?)?,
                        title: row.get(3)?,
                        updated_at: row.get(4)?,
                        archived: row.get::<_, i64>(5)? != 0,
                    },
                    manual_archived,
                    best_block,
                },
            );
        }
        common = match common {
            None => Some(found),
            Some(mut existing) => {
                existing.retain(|id, entry| {
                    let Some(other) = found.get(id) else {
                        return false;
                    };
                    if let Some(candidate_block) = &other.best_block {
                        let replace = match &entry.best_block {
                            None => true,
                            Some((cur_role, cur_ord, _)) => {
                                candidate_block.0 < *cur_role
                                    || (candidate_block.0 == *cur_role
                                        && candidate_block.1 > *cur_ord)
                            }
                        };
                        if replace {
                            entry.best_block = Some(candidate_block.clone());
                        }
                    }
                    true
                });
                Some(existing)
            }
        };
        if common.as_ref().is_some_and(HashMap::is_empty) {
            return Ok(());
        }
    }

    let Some(common) = common else {
        return Ok(());
    };
    let mut ordered: Vec<CrossCandidate> = common.into_values().collect();
    ordered.sort_by(|a, b| {
        a.manual_archived
            .cmp(&b.manual_archived)
            .then_with(|| b.candidate.updated_at.cmp(&a.candidate.updated_at))
            .then_with(|| a.candidate.id.cmp(&b.candidate.id))
    });

    let mut body_stmt = conn.prepare_cached(
        "SELECT body FROM session_blocks WHERE session_id = ?1 AND block_id = ?2",
    )?;
    for entry in ordered {
        if cancel.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        if msg_by_session.len() >= SEARCH_MESSAGE_HITS {
            *truncated = true;
            break;
        }
        let Some((role_rank, _, block_id)) = entry.best_block else {
            continue;
        };
        let Some(body): Option<String> = body_stmt
            .query_row(
                params![entry.candidate.id.as_str(), block_id.as_str()],
                |row| row.get(0),
            )
            .optional()?
        else {
            continue;
        };
        let block: Block = decode(&body, || {
            format!("block {block_id} of session {}", entry.candidate.id)
        })?;
        let block_texts = texts(&block);
        let Some(text) = best_matching_text(&block_texts, needle, tokens) else {
            continue;
        };
        let session_id = entry.candidate.id.clone();
        let updated_at = entry.candidate.updated_at;
        let hit = SessionSearchHit {
            block_id: Some(block_id),
            role: Some(role(&block).to_owned()),
            preview: smart_preview(text, needle, tokens, RANKED_PREVIEW_RADIUS),
            ..entry.candidate.hit(SearchHitKind::Message, Some(4))
        };
        msg_by_session.insert(
            session_id,
            RankedMessage {
                tier: 4,
                manual_archived: entry.manual_archived,
                updated_at,
                role_rank,
                hit,
            },
        );
    }
    Ok(())
}

#[allow(
    clippy::too_many_arguments,
    reason = "internal streaming fallback sharing query state"
)]
fn add_streaming_ranked_hits(
    conn: &Connection,
    owner: AppId,
    params: &SessionSearchParams,
    tokens: &[String],
    needle: &str,
    msg_by_session: &mut HashMap<String, RankedMessage>,
    cancel: &CancellationToken,
) -> Result<(), SessionError> {
    let has_streaming: bool = conn
        .prepare_cached("SELECT 1 FROM session_blocks WHERE search_text = '' LIMIT 1")?
        .query_row([], |_| Ok(true))
        .optional()?
        .unwrap_or(false);
    if !has_streaming {
        return Ok(());
    }
    let lowered_tokens: Vec<String> = dedup_tokens(tokens)
        .into_iter()
        .map(str::to_lowercase)
        .collect();
    let mut stmt = conn.prepare_cached(STREAMING_BLOCKS_QUERY)?;
    let mut rows = stmt.query(params![
        owner.as_str(),
        params.include_archived,
        params.project_id.as_deref()
    ])?;
    while let Some(row) = rows.next()? {
        if cancel.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        let id: String = row.get(0)?;
        let manual_archived: i64 = row.get(6)?;
        let block_id: String = row.get(7)?;
        let body: String = row.get(8)?;
        let block: Block = decode(&body, || format!("block {block_id} of session {id}"))?;
        let block_texts = texts(&block);
        let matched = block_texts.iter().find_map(|text| {
            let lower = text.to_lowercase();
            if lower.contains(needle) {
                Some((*text, 1u8))
            } else if lowered_tokens.iter().all(|tok| lower.contains(tok)) {
                Some((*text, 3u8))
            } else {
                None
            }
        });
        let Some((text, tier)) = matched else {
            continue;
        };
        if msg_by_session
            .get(&id)
            .is_some_and(|existing| existing.tier <= tier)
        {
            continue;
        }
        let candidate = Candidate {
            id: id.clone(),
            cwd: row.get(1)?,
            harness: harness(&row.get::<_, String>(2)?)?,
            title: row.get(3)?,
            updated_at: row.get(4)?,
            archived: row.get::<_, i64>(5)? != 0,
        };
        let updated_at = candidate.updated_at;
        let hit = SessionSearchHit {
            block_id: Some(block_id),
            role: Some(role(&block).to_owned()),
            preview: smart_preview(text, needle, tokens, RANKED_PREVIEW_RADIUS),
            ..candidate.hit(SearchHitKind::Message, Some(tier))
        };
        msg_by_session.insert(
            id,
            RankedMessage {
                tier,
                manual_archived,
                updated_at,
                role_rank: 1,
                hit,
            },
        );
    }
    Ok(())
}

pub(super) fn harness(name: &str) -> rusqlite::Result<HarnessId> {
    name.parse().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })
}

fn best_matching_text<'a>(texts: &[&'a str], needle: &str, tokens: &[String]) -> Option<&'a str> {
    if texts.is_empty() {
        return None;
    }
    if texts.len() == 1 {
        return Some(texts[0]);
    }
    if let Some(exact) = texts
        .iter()
        .find(|text| text.to_lowercase().contains(needle))
    {
        return Some(*exact);
    }
    let lowered: Vec<String> = dedup_tokens(tokens)
        .into_iter()
        .map(str::to_lowercase)
        .collect();
    texts
        .iter()
        .copied()
        .max_by_key(|text| {
            let lower = text.to_lowercase();
            lowered
                .iter()
                .filter(|token| lower.contains(token.as_str()))
                .count()
        })
        .or_else(|| texts.first().copied())
}

fn smart_preview(text: &str, needle: &str, tokens: &[String], radius: usize) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let compact_lower = compact.to_lowercase();
    if let Some(at) = compact_lower.find(needle) {
        return slice_preview(&compact, at, needle.len(), radius);
    }
    let mut by_len: Vec<String> = dedup_tokens(tokens)
        .into_iter()
        .map(str::to_lowercase)
        .collect();
    by_len.sort_by_key(|a| std::cmp::Reverse(a.len()));
    for token in &by_len {
        if let Some(at) = compact_lower.find(token.as_str()) {
            return slice_preview(&compact, at, token.len(), radius);
        }
    }
    let mut chars = compact.chars();
    let head: String = chars.by_ref().take(PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

pub(super) fn preview(text: &str, needle: &str) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some(at) = compact.to_lowercase().find(needle) else {
        let mut chars = compact.chars();
        let head: String = chars.by_ref().take(PREVIEW_CHARS).collect();
        return if chars.next().is_some() {
            format!("{head}…")
        } else {
            head
        };
    };
    slice_preview(&compact, at, needle.len(), PREVIEW_RADIUS)
}

fn slice_preview(compact: &str, at: usize, match_len: usize, radius: usize) -> String {
    let len = compact.len();
    let mut start = at.saturating_sub(radius).min(len);
    let mut end = (at + match_len + radius).min(len);
    while !compact.is_char_boundary(start) {
        start -= 1;
    }
    while !compact.is_char_boundary(end) {
        end += 1;
    }
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        compact[start..end].trim(),
        if end < len { "…" } else { "" }
    )
}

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
use super::legacy::{scan_legacy_fts, scan_like};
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
        ORDER BY rowid DESC
        LIMIT 2000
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
    WITH matched AS MATERIALIZED (
        SELECT rowid AS doc_id
        FROM session_blocks_fts
        WHERE session_blocks_fts MATCH ?1
        ORDER BY rowid DESC
        LIMIT 2000
    ),
    ranked AS (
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
            d.block_id,
            d.role_rank,
            b.ord,
            ROW_NUMBER() OVER (PARTITION BY s.id ORDER BY d.role_rank ASC, b.ord DESC) AS rn
        FROM matched m
        CROSS JOIN search_block_docs d ON d.doc_id = m.doc_id
        CROSS JOIN sessions s ON s.id = d.session_id
        CROSS JOIN projects p ON p.id = s.project_id
        CROSS JOIN session_blocks b ON b.session_id = d.session_id AND b.block_id = d.block_id
        WHERE s.app = ?2
          AND s.has_user_message = 1
          AND s.inbox_ask = 0
          AND d.role_rank < 2
          AND (?3 OR s.archived = 0)
          AND (?4 IS NULL OR s.project_id = ?4)
    )
    SELECT id, cwd, harness, title, updated_at, archived, manual_archived, block_id, role_rank
    FROM ranked
    WHERE rn = 1
    ORDER BY manual_archived ASC,
             updated_at DESC,
             role_rank ASC,
             id ASC
    LIMIT ?5
";

const TOKEN_SESSIONS_QUERY: &str = "
    WITH ids AS (
        SELECT d.session_id
        FROM sessions_title_fts f
        CROSS JOIN search_session_docs d ON d.doc_id = f.rowid
        WHERE sessions_title_fts MATCH ?1
        UNION
        SELECT d.session_id
        FROM session_blocks_fts f
        CROSS JOIN search_block_docs d ON d.doc_id = f.rowid
        WHERE session_blocks_fts MATCH ?2
          AND d.role_rank < 2
    )
    SELECT s.id, p.cwd, s.harness, s.title, s.updated_at, s.archived,
        CASE
            WHEN s.archived = 1
                AND COALESCE(
                    CASE WHEN json_valid(s.body) THEN json_extract(s.body, '$.archivedBy.kind') END,
                    ''
                ) != 'daemon'
            THEN 1
            ELSE 0
        END AS manual_archived
    FROM ids i
    CROSS JOIN sessions s ON s.id = i.session_id
    CROSS JOIN projects p ON p.id = s.project_id
    WHERE s.app = ?3
      AND s.has_user_message = 1
      AND s.inbox_ask = 0
      AND (?4 OR s.archived = 0)
      AND (?5 IS NULL OR s.project_id = ?5)
    ORDER BY manual_archived ASC, s.updated_at DESC, s.id ASC
    LIMIT ?6
";

const BEST_BLOCK_FOR_SESSION_TOKEN_QUERY: &str = "
    SELECT d.block_id, d.role_rank, b.body
    FROM session_blocks_fts f
    CROSS JOIN search_block_docs d ON d.doc_id = f.rowid
    CROSS JOIN session_blocks b ON b.session_id = d.session_id AND b.block_id = d.block_id
    WHERE session_blocks_fts MATCH ?1
      AND d.session_id = ?2
      AND d.role_rank < 2
    ORDER BY d.role_rank ASC, b.ord DESC
    LIMIT 1
";

const STREAMING_BLOCKS_QUERY: &str = "
    SELECT s.id, p.cwd, s.harness, s.title, s.updated_at, s.archived, b.block_id, b.body
    FROM session_blocks b
    JOIN sessions s ON s.id = b.session_id
    JOIN projects p ON p.id = s.project_id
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
    let tokens = extract_tokens(query);
    if params.per_session {
        if tokens.is_empty() {
            return scan_like(conn, owner, params, cancel, true);
        }
        return scan_ranked_fts(conn, owner, params, &tokens, cancel);
    }
    if tokens.is_empty() {
        return scan_like(conn, owner, params, cancel, false);
    }
    let fts = scan_legacy_fts(conn, owner, params, &tokens, cancel)?;
    if fts.hits.is_empty() && !fts.truncated {
        return scan_like(conn, owner, params, cancel, false);
    }
    Ok(fts)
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

pub(super) fn all_prefix_expr(tokens: &[String]) -> String {
    dedup_tokens(tokens)
        .into_iter()
        .map(|token| format!("{}*", fts_quote(token)))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn conversation_expr(expr: &str) -> String {
    format!("{{user_text assistant_text}} : ({expr})")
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
    let mut titles = Vec::new();
    let mut title_seen = HashSet::new();
    let mut truncated = false;

    let mut title_stmt = conn.prepare_cached(FTS_TITLE_QUERY)?;
    let title_passes: Vec<(u8, String)> = {
        let mut passes = vec![(0u8, phrase_expr(tokens))];
        if tokens.len() > 1 || tokens[0].chars().count() >= 2 {
            let prefix_pass = and_expr(tokens, true);
            if prefix_pass != passes[0].1 {
                passes.push((2u8, prefix_pass));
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
            let candidate = Candidate {
                id,
                cwd: row.get(1)?,
                harness: harness(&row.get::<_, String>(2)?)?,
                title: row.get(3)?,
                updated_at: row.get(4)?,
                archived: row.get::<_, i64>(5)? != 0,
            };
            titles.push(candidate.hit(SearchHitKind::Conversation, Some(tier)));
        }
    }

    let mut messages = Vec::new();
    let mut msg_seen = HashSet::new();
    let mut msg_stmt = conn.prepare_cached(FTS_MESSAGE_PER_SESSION_QUERY)?;
    let mut body_stmt = conn.prepare_cached(
        "SELECT body FROM session_blocks WHERE session_id = ?1 AND block_id = ?2",
    )?;

    let message_passes: Vec<(u8, String)> = {
        let mut passes = vec![(1u8, conversation_expr(&phrase_expr(tokens)))];
        if tokens.len() > 1 {
            passes.push((2u8, conversation_expr(&near_expr(tokens, NEAR_DISTANCE))));
        }
        if tokens.len() > 1 || tokens[0].chars().count() >= 2 {
            let and_pass = conversation_expr(&and_expr(tokens, true));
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
        if messages.len() >= SEARCH_MESSAGE_HITS {
            break;
        }
        let fetch_limit = i64::try_from(SEARCH_MESSAGE_HITS + msg_seen.len() + 1).unwrap_or(100);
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
            if !msg_seen.insert(id.clone()) {
                continue;
            }
            if messages.len() >= SEARCH_MESSAGE_HITS {
                truncated = true;
                break;
            }
            let block_id: String = row.get(7)?;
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
                id,
                cwd: row.get(1)?,
                harness: harness(&row.get::<_, String>(2)?)?,
                title: row.get(3)?,
                updated_at: row.get(4)?,
                archived: row.get::<_, i64>(5)? != 0,
            };
            messages.push(SessionSearchHit {
                block_id: Some(block_id),
                role: Some(role(&block).to_owned()),
                preview: smart_preview(text, &needle, tokens, RANKED_PREVIEW_RADIUS),
                ..candidate.hit(SearchHitKind::Message, Some(tier))
            });
        }
    }

    if messages.len() < SEARCH_MESSAGE_HITS
        && tokens.len() > 1
        && tokens.len() <= CROSS_BLOCK_MAX_TOKENS
    {
        add_cross_block_hits(
            conn,
            owner,
            params,
            tokens,
            &needle,
            &mut msg_seen,
            &mut messages,
            &mut truncated,
            cancel,
        )?;
    }

    if messages.len() < SEARCH_MESSAGE_HITS {
        add_streaming_ranked_hits(
            conn,
            owner,
            params,
            tokens,
            &needle,
            &mut msg_seen,
            &mut messages,
            cancel,
        )?;
    }

    let titles_full = titles.len() >= SEARCH_TITLE_HITS;
    let mut hits = titles;
    hits.extend(messages);
    let limit = params.limit as usize;
    truncated = truncated || titles_full || hits.len() > limit;
    hits.truncate(limit);
    Ok(SessionSearchResult { hits, truncated })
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
    msg_seen: &mut HashSet<String>,
    messages: &mut Vec<SessionSearchHit>,
    truncated: &mut bool,
    cancel: &CancellationToken,
) -> Result<(), SessionError> {
    let unique = dedup_tokens(tokens);
    if unique.len() < 2 {
        return Ok(());
    }
    let mut token_stmt = conn.prepare_cached(TOKEN_SESSIONS_QUERY)?;
    let last_idx = unique.len() - 1;
    let mut common: Option<HashMap<String, (Candidate, i64)>> = None;

    for (index, token) in unique.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        let expr = if index == last_idx && token.chars().count() >= 2 {
            format!("{}*", fts_quote(token))
        } else {
            fts_quote(token)
        };
        let block_expr = conversation_expr(&expr);
        let mut rows = token_stmt.query(params![
            expr,
            block_expr,
            owner.as_str(),
            params.include_archived,
            params.project_id.as_deref(),
            CROSS_BLOCK_TOKEN_CAP
        ])?;
        let mut found = HashMap::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            if msg_seen.contains(&id) {
                continue;
            }
            let manual_archived: i64 = row.get(6)?;
            found.insert(
                id.clone(),
                (
                    Candidate {
                        id,
                        cwd: row.get(1)?,
                        harness: harness(&row.get::<_, String>(2)?)?,
                        title: row.get(3)?,
                        updated_at: row.get(4)?,
                        archived: row.get::<_, i64>(5)? != 0,
                    },
                    manual_archived,
                ),
            );
        }
        common = match common {
            None => Some(found),
            Some(mut existing) => {
                existing.retain(|id, _| found.contains_key(id));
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
    let mut ordered: Vec<(Candidate, i64)> = common.into_values().collect();
    ordered.sort_by(|(a, a_manual), (b, b_manual)| {
        a_manual
            .cmp(b_manual)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.id.cmp(&b.id))
    });

    let or_expr = conversation_expr(
        &unique
            .iter()
            .enumerate()
            .map(|(index, token)| {
                if index == last_idx && token.chars().count() >= 2 {
                    format!("{}*", fts_quote(token))
                } else {
                    fts_quote(token)
                }
            })
            .collect::<Vec<_>>()
            .join(" OR "),
    );
    let mut block_stmt = conn.prepare_cached(BEST_BLOCK_FOR_SESSION_TOKEN_QUERY)?;

    for (candidate, _) in ordered {
        if cancel.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        if messages.len() >= SEARCH_MESSAGE_HITS {
            *truncated = true;
            break;
        }
        let Some((block_id, body)): Option<(String, String)> = block_stmt
            .query_row(params![or_expr.as_str(), candidate.id.as_str()], |row| {
                Ok((row.get(0)?, row.get(2)?))
            })
            .optional()?
        else {
            continue;
        };
        let block: Block = decode(&body, || {
            format!("block {block_id} of session {}", candidate.id)
        })?;
        let block_texts = texts(&block);
        let Some(text) = best_matching_text(&block_texts, needle, tokens) else {
            continue;
        };
        msg_seen.insert(candidate.id.clone());
        messages.push(SessionSearchHit {
            block_id: Some(block_id),
            role: Some(role(&block).to_owned()),
            preview: smart_preview(text, needle, tokens, RANKED_PREVIEW_RADIUS),
            ..candidate.hit(SearchHitKind::Message, Some(4))
        });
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
    msg_seen: &mut HashSet<String>,
    messages: &mut Vec<SessionSearchHit>,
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
        if messages.len() >= SEARCH_MESSAGE_HITS {
            break;
        }
        let id: String = row.get(0)?;
        if msg_seen.contains(&id) {
            continue;
        }
        let block_id: String = row.get(6)?;
        let body: String = row.get(7)?;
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
        msg_seen.insert(id.clone());
        let candidate = Candidate {
            id,
            cwd: row.get(1)?,
            harness: harness(&row.get::<_, String>(2)?)?,
            title: row.get(3)?,
            updated_at: row.get(4)?,
            archived: row.get::<_, i64>(5)? != 0,
        };
        messages.push(SessionSearchHit {
            block_id: Some(block_id),
            role: Some(role(&block).to_owned()),
            preview: smart_preview(text, needle, tokens, RANKED_PREVIEW_RADIUS),
            ..candidate.hit(SearchHitKind::Message, Some(tier))
        });
    }
    Ok(())
}

pub(super) fn harness(name: &str) -> rusqlite::Result<HarnessId> {
    name.parse().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })
}

fn best_matching_text<'a>(texts: &[&'a str], needle: &str, tokens: &[String]) -> Option<&'a str> {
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
        .filter(|text| {
            let lower = text.to_lowercase();
            lowered.iter().any(|token| lower.contains(token.as_str()))
        })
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

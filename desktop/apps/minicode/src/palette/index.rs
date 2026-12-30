use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use minicode_app_client::rules::app_search::{
    self as search, AppSearchHit, ContentHit, ConversationHit, FileHit, MessageHit, ProjectHit,
    SearchScope,
};
use minicode_app_client::rules::automation_mentions::readable_text;
use minicode_app_client::rules::file_ranking::{self, ProjectFileIndex, fuzzy_match, fuzzy_score};
use minicode_app_client::rules::session_search::{
    SearchTitle, normalize_session_search, term_ranges,
};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::context::Note;
use minicode_connection::minicode_protocol::history::{SearchHitKind, SessionSearchResult};
use minicode_connection::minicode_protocol::search::SearchState;
use minicode_connection::minicode_protocol::sessions::{
    ActorKind, HostProject, HostSessionSummary,
};
use minicode_ui::palette::PaletteIcon;

use super::records::SearchJobs;
use super::{AutomationEntry, Mode, Picked, Row, recency_decay, utf16_highlights};

const TIER_BAND: i64 = 100_000;
const MANUAL_ARCHIVE_PENALTY: i64 = 5_000;
const ARCHIVED_TIEBREAK_PENALTY: i64 = 500;
const USER_ROLE_BONUS: i64 = 1_500;
const ASSISTANT_ROLE_BONUS: i64 = 1_000;

pub(super) struct RankedRow {
    pub(super) row: Row,
    pub(super) highlights: Vec<Range<usize>>,
}

#[derive(Clone)]
pub struct IndexedSession {
    pub id: String,
    pub project_id: String,
    pub cwd: String,
    pub harness: HarnessId,
    pub raw_title: String,
    pub display_title: String,
    pub normalized_title: String,
    pub words: Vec<String>,
    pub updated_at: i64,
    pub archived: bool,
    pub manual_archived: bool,
}

#[derive(Default)]
pub struct SessionTitleIndex {
    entries: Vec<IndexedSession>,
    by_id: HashMap<String, usize>,
}

impl SessionTitleIndex {
    pub fn from_summaries(sessions: &[HostSessionSummary]) -> Self {
        let mut entries = Vec::with_capacity(sessions.len());
        let mut by_id = HashMap::with_capacity(sessions.len());
        for (idx, session) in sessions.iter().enumerate() {
            let display = minicode_app_client::rules::labels::session_display_title(
                &session.title,
                &session.harness,
            );
            let parsed = SearchTitle::new(display);
            let manual_archived = session.archived
                && session
                    .archived_by
                    .as_ref()
                    .is_none_or(|actor| actor.kind != ActorKind::Daemon);
            by_id.insert(session.id.clone(), idx);
            entries.push(IndexedSession {
                id: session.id.clone(),
                project_id: session.project_id.clone(),
                cwd: session.cwd.clone(),
                harness: session.harness,
                raw_title: session.title.clone(),
                display_title: display.to_owned(),
                normalized_title: parsed.title,
                words: parsed.words,
                updated_at: session.updated_at,
                archived: session.archived,
                manual_archived,
            });
        }
        Self { entries, by_id }
    }

    pub fn updated_from(&self, sessions: &[HostSessionSummary]) -> Self {
        let mut entries = Vec::with_capacity(sessions.len());
        let mut by_id = HashMap::with_capacity(sessions.len());
        for (idx, session) in sessions.iter().enumerate() {
            let manual_archived = session.archived
                && session
                    .archived_by
                    .as_ref()
                    .is_none_or(|actor| actor.kind != ActorKind::Daemon);
            let entry = if let Some(prev) = self
                .by_id
                .get(&session.id)
                .and_then(|old_idx| self.entries.get(*old_idx))
                .filter(|prev| prev.raw_title == session.title && prev.harness == session.harness)
            {
                IndexedSession {
                    id: prev.id.clone(),
                    project_id: session.project_id.clone(),
                    cwd: session.cwd.clone(),
                    harness: prev.harness,
                    raw_title: prev.raw_title.clone(),
                    display_title: prev.display_title.clone(),
                    normalized_title: prev.normalized_title.clone(),
                    words: prev.words.clone(),
                    updated_at: session.updated_at,
                    archived: session.archived,
                    manual_archived,
                }
            } else {
                let display = minicode_app_client::rules::labels::session_display_title(
                    &session.title,
                    &session.harness,
                );
                let parsed = SearchTitle::new(display);
                IndexedSession {
                    id: session.id.clone(),
                    project_id: session.project_id.clone(),
                    cwd: session.cwd.clone(),
                    harness: session.harness,
                    raw_title: session.title.clone(),
                    display_title: display.to_owned(),
                    normalized_title: parsed.title,
                    words: parsed.words,
                    updated_at: session.updated_at,
                    archived: session.archived,
                    manual_archived,
                }
            };
            by_id.insert(session.id.clone(), idx);
            entries.push(entry);
        }
        Self { entries, by_id }
    }

    pub fn is_manual_archived(&self, session_id: &str) -> Option<bool> {
        self.entry(session_id).map(|entry| entry.manual_archived)
    }

    pub(super) fn display_title(&self, session_id: &str) -> Option<&str> {
        self.entry(session_id)
            .map(|entry| entry.display_title.as_str())
    }

    fn entry(&self, session_id: &str) -> Option<&IndexedSession> {
        self.by_id
            .get(session_id)
            .and_then(|idx| self.entries.get(*idx))
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn matches_iter<'a>(&self, mut iter: impl Iterator<Item = &'a HostSessionSummary>) -> bool {
        for entry in &self.entries {
            let Some(summary) = iter.next() else {
                return false;
            };
            let manual_archived = summary.archived
                && summary
                    .archived_by
                    .as_ref()
                    .is_none_or(|actor| actor.kind != ActorKind::Daemon);
            if entry.id != summary.id
                || entry.project_id != summary.project_id
                || entry.cwd != summary.cwd
                || entry.harness != summary.harness
                || entry.raw_title != summary.title
                || entry.updated_at != summary.updated_at
                || entry.archived != summary.archived
                || entry.manual_archived != manual_archived
            {
                return false;
            }
        }
        iter.next().is_none()
    }
}

pub(super) struct SearchSnapshot {
    pub(super) query: String,
    pub(super) scope: SearchScope,
    pub(super) mode: Mode,
    pub(super) include_archived: bool,
    pub(super) now_ms: i64,
    pub(super) machine_env: Option<String>,
    pub(super) local_name: Arc<str>,
    pub(super) files: Option<Arc<ProjectFileIndex>>,
    pub(super) recents: Arc<[String]>,
    pub(super) sessions: Arc<SessionTitleIndex>,
    pub(super) messages: Option<Arc<SessionSearchResult>>,
    pub(super) messages_stale: bool,
    pub(super) projects: Arc<[HostProject]>,
    pub(super) automations: Arc<[AutomationEntry]>,
    pub(super) notes: Option<Arc<[Note]>>,
    pub(super) jobs: Option<Arc<SearchJobs>>,
    pub(super) content: Option<Arc<SearchState>>,
}

impl SearchSnapshot {
    pub(super) fn needs_background(&self) -> bool {
        if self.mode == Mode::Content {
            return false;
        }
        if self.notes.as_ref().is_some_and(|notes| !notes.is_empty())
            || self.jobs.as_ref().is_some_and(|jobs| !jobs.rows.is_empty())
        {
            return true;
        }
        if self.query.is_empty() {
            return false;
        }
        self.files.as_ref().is_some_and(|files| !files.is_empty())
            || (self.scope.includes(SearchScope::Conversations) && !self.sessions.is_empty())
    }
}

fn tier_band(tier: u8) -> i64 {
    (5 - i64::from(tier.min(5))) * TIER_BAND
}

fn word_bounded_phrase_match(haystack: &str, needle: &str) -> Option<bool> {
    let mut offset = 0;
    let mut matched = false;
    while let Some(rel) = haystack[offset..].find(needle) {
        let pos = offset + rel;
        let end = pos + needle.len();
        let left_ok = pos == 0
            || !haystack[..pos]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let right_ok = end == haystack.len()
            || !haystack[end..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);
        if left_ok && right_ok {
            if pos == 0 {
                return Some(true);
            }
            matched = true;
        }
        let step = haystack[pos..].chars().next().map_or(1, char::len_utf8);
        offset = pos + step;
    }
    matched.then_some(false)
}

fn title_match_tier_and_bonus(
    normalized_title: &str,
    title_words: &[String],
    needle: &str,
    query_words: &[&str],
) -> Option<(u8, i64)> {
    if needle.is_empty() || query_words.is_empty() {
        return None;
    }
    if normalized_title == needle {
        return Some((0, 20_000));
    }
    if let Some(at_start) = word_bounded_phrase_match(normalized_title, needle) {
        return Some((0, if at_start { 12_000 } else { 8_000 }));
    }
    if query_words
        .iter()
        .all(|word| title_words.iter().any(|part| part.starts_with(word)))
    {
        return Some((2, 2_000));
    }
    if query_words
        .iter()
        .all(|word| normalized_title.contains(word))
    {
        return Some((3, 0));
    }
    None
}

fn format_detail(detail: &str, archived: bool) -> String {
    if !archived {
        return detail.to_owned();
    }
    if detail.is_empty() {
        "Archived".to_owned()
    } else {
        format!("Archived · {detail}")
    }
}

fn message_role_bonus(role: &str) -> i64 {
    match role {
        "user" => USER_ROLE_BONUS,
        "assistant" => ASSISTANT_ROLE_BONUS,
        _ => 0,
    }
}

fn matches_query_words(haystack_a: &str, haystack_b: &str, query_words: &[&str]) -> bool {
    if query_words.is_empty() {
        return true;
    }
    let a = normalize_session_search(haystack_a);
    let b = normalize_session_search(haystack_b);
    query_words
        .iter()
        .all(|word| a.contains(word) || b.contains(word))
}

pub(super) fn rank_snapshot(snapshot: &SearchSnapshot) -> Result<Vec<RankedRow>, String> {
    let query = snapshot.query.as_str();
    let needle = normalize_session_search(query);
    let query_words: Vec<&str> = needle.split(' ').filter(|word| !word.is_empty()).collect();
    let mut hits = Vec::new();
    let mut rows = HashMap::new();
    let now = snapshot.now_ms;

    if snapshot.scope.includes(SearchScope::Conversations) && !needle.is_empty() {
        for session in &snapshot.sessions.entries {
            if session.archived && !snapshot.include_archived {
                continue;
            }
            let Some((tier, bonus)) = title_match_tier_and_bonus(
                &session.normalized_title,
                &session.words,
                &needle,
                &query_words,
            ) else {
                continue;
            };
            let archive_penalty = if session.manual_archived {
                MANUAL_ARCHIVE_PENALTY
            } else if session.archived {
                ARCHIVED_TIEBREAK_PENALTY
            } else {
                0
            };
            let score =
                tier_band(tier) + recency_decay(session.updated_at, now) + bonus - archive_penalty;
            let id = format!("conversation:{}", session.id);
            rows.insert(
                id.clone(),
                Row {
                    label: session.display_title.clone(),
                    detail: format_detail(&session.cwd, session.archived),
                    target: Picked::Session {
                        project_id: session.project_id.clone(),
                        session_id: session.id.clone(),
                    },
                    icon: PaletteIcon::Harness(session.harness),
                },
            );
            hits.push(AppSearchHit::Conversation(ConversationHit {
                id,
                session_id: session.id.clone(),
                cwd: session.cwd.clone(),
                harness: session.harness,
                title: session.display_title.clone(),
                updated_at: session.updated_at,
                score,
                positions: Vec::new(),
            }));
        }
    }

    if let Some(messages) = &snapshot.messages
        && !needle.is_empty()
    {
        let machine_scope = crate::scope::Scope {
            env: snapshot.machine_env.clone(),
        };
        for hit in &messages.hits {
            if hit.archived && !snapshot.include_archived {
                continue;
            }
            let session_id = machine_scope.id(&hit.session_id);
            let title =
                minicode_app_client::rules::labels::session_display_title(&hit.title, &hit.harness)
                    .to_owned();
            let cwd = machine_scope.path(&hit.cwd);
            let manual_archived = hit.archived
                && snapshot
                    .sessions
                    .is_manual_archived(&session_id)
                    .unwrap_or(false);
            let archive_penalty = if manual_archived {
                MANUAL_ARCHIVE_PENALTY
            } else if hit.archived {
                ARCHIVED_TIEBREAK_PENALTY
            } else {
                0
            };
            if hit.kind == SearchHitKind::Conversation {
                if snapshot.messages_stale && !matches_query_words(&title, "", &query_words) {
                    continue;
                }
                let id = format!("conversation:{session_id}");
                let tier = hit.match_tier.unwrap_or(2);
                let score = tier_band(tier) + recency_decay(hit.updated_at, now) - archive_penalty;
                let row = Row {
                    label: title.clone(),
                    detail: format_detail(&cwd, hit.archived),
                    target: Picked::Session {
                        project_id: String::new(),
                        session_id: session_id.clone(),
                    },
                    icon: PaletteIcon::Harness(hit.harness),
                };
                rows.entry(id.clone()).or_insert(row);
                hits.push(AppSearchHit::Conversation(ConversationHit {
                    id,
                    session_id,
                    cwd,
                    harness: hit.harness,
                    title,
                    updated_at: hit.updated_at,
                    score,
                    positions: Vec::new(),
                }));
            } else if let Some(block_id) = hit
                .block_id
                .as_ref()
                .filter(|_| hit.kind == SearchHitKind::Message)
            {
                let preview = readable_text(&hit.preview);
                if snapshot.messages_stale && !matches_query_words(&preview, &title, &query_words) {
                    continue;
                }
                let role = hit.role.clone().unwrap_or_else(|| "assistant".into());
                let tier = hit.match_tier.unwrap_or(1);
                let score = tier_band(tier)
                    + recency_decay(hit.updated_at, now)
                    + message_role_bonus(&role)
                    - archive_penalty;
                let id = format!("message:{session_id}:{block_id}");
                rows.insert(
                    id.clone(),
                    Row {
                        label: preview.clone(),
                        detail: format_detail(&title, hit.archived),
                        target: Picked::Message {
                            session_id: session_id.clone(),
                            block_id: block_id.clone(),
                        },
                        icon: PaletteIcon::Glyph(minicode_ui::icon::HugeIcon::MessageSquare.into()),
                    },
                );
                hits.push(AppSearchHit::Message(MessageHit {
                    id,
                    session_id,
                    cwd,
                    harness: hit.harness,
                    title,
                    updated_at: hit.updated_at,
                    block_id: block_id.clone(),
                    role,
                    preview,
                    score,
                }));
            }
        }
    }

    if let Some(files) = &snapshot.files {
        for (entry_idx, score) in
            files.rank_indices(query, &snapshot.recents, file_ranking::MAX_RESULTS)
        {
            let file = &files.entries()[entry_idx];
            let id = format!("file:{}", file.path());
            rows.insert(
                id.clone(),
                Row {
                    label: file.name().to_owned(),
                    detail: file.relative().to_owned(),
                    target: Picked::File {
                        path: file.path().to_owned(),
                        line: None,
                        column: None,
                    },
                    icon: PaletteIcon::File(file.path().to_owned().into()),
                },
            );
            hits.push(AppSearchHit::File(FileHit {
                id,
                path: file.path().to_owned(),
                relative: file.relative().to_owned(),
                name: file.name().to_owned(),
                score,
                positions: Vec::new(),
            }));
        }
    }

    if !query.is_empty() {
        for project in snapshot
            .projects
            .iter()
            .filter(|project| !project.archived && !project.unlisted)
        {
            let name = project.label.as_ref().unwrap_or(&project.name);
            let name_score = fuzzy_score(query, name);
            let boost = if name_score.is_some() { 80 } else { 0 };
            let Some(score) = name_score.or_else(|| fuzzy_score(query, &project.cwd)) else {
                continue;
            };
            let id = format!("project:{}", project.id);
            rows.insert(
                id.clone(),
                Row {
                    label: name.clone(),
                    detail: project.cwd.clone(),
                    target: Picked::Project(project.id.clone()),
                    icon: PaletteIcon::Glyph(minicode_ui::icon::HugeIcon::Folder.into()),
                },
            );
            hits.push(AppSearchHit::Project(ProjectHit {
                id,
                path: project.cwd.clone(),
                name: name.clone(),
                score: score + boost,
                positions: Vec::new(),
            }));
        }

        for automation in snapshot.automations.iter() {
            let Some(score) = fuzzy_score(query, &automation.name) else {
                continue;
            };
            let id = format!("automation:{}", automation.id);
            rows.insert(
                id.clone(),
                Row {
                    label: automation.name.clone(),
                    detail: automation.status.clone(),
                    target: Picked::Automation(automation.id.clone()),
                    icon: PaletteIcon::Glyph(minicode_ui::icon::AUTOMATION_ICON.into()),
                },
            );
            hits.push(AppSearchHit::Automation(search::AutomationHit {
                id,
                automation_id: automation.id.clone(),
                name: automation.name.clone(),
                score,
                positions: Vec::new(),
            }));
        }
    }

    if let Some(content) = &snapshot.content {
        for hit in &content.matches {
            let id = format!("content:{}:{}:{}", hit.path, hit.line, hit.column);
            let line = u32::try_from(hit.line).map_err(|_| {
                format!(
                    "Search line {} exceeds the shared search rule's 32-bit line limit. Narrow the search to another file.",
                    hit.line
                )
            })?;
            let column = u32::try_from(hit.column).map_err(|_| {
                format!(
                    "Search column {} exceeds the shared search rule's 32-bit column limit. Narrow the search to another file.",
                    hit.column
                )
            })?;
            rows.insert(
                id.clone(),
                Row {
                    label: hit.preview.clone(),
                    detail: format!("{}:{}", hit.relative, hit.line),
                    target: Picked::File {
                        path: hit.path.clone(),
                        line: Some(hit.line),
                        column: Some(hit.column),
                    },
                    icon: PaletteIcon::File(hit.path.clone().into()),
                },
            );
            hits.push(AppSearchHit::Content(ContentHit {
                id,
                path: hit.path.clone(),
                relative: hit.relative.clone(),
                name: hit
                    .relative
                    .rsplit('/')
                    .next()
                    .unwrap_or(&hit.relative)
                    .into(),
                line,
                column,
                preview: hit.preview.clone(),
            }));
        }
    }

    let record_query = query.to_lowercase();
    let record_query = record_query.as_str();
    let notes = snapshot
        .notes
        .iter()
        .flat_map(|notes| notes.iter())
        .filter_map(|note| super::records::rank_note(note, record_query));
    let jobs = snapshot.jobs.iter().flat_map(|state| {
        state.rows.iter().filter_map(move |job| {
            super::records::rank_job(
                job,
                &state.machines,
                &snapshot.local_name,
                &snapshot.sessions,
                record_query,
            )
        })
    });
    for (hit, row) in notes.chain(jobs) {
        rows.insert(hit.id().to_owned(), row);
        hits.push(hit);
    }

    let merged = search::merge_hits([hits]);
    let grouped = search::group_hits(merged, snapshot.scope);
    let mut session_band: Vec<(i64, i64, AppSearchHit)> = grouped
        .conversations
        .into_iter()
        .map(|hit| (hit.score, hit.updated_at, AppSearchHit::Conversation(hit)))
        .chain(
            grouped
                .messages
                .into_iter()
                .map(|hit| (hit.score, hit.updated_at, AppSearchHit::Message(hit))),
        )
        .collect();
    session_band.sort_by(|a, b| search::by_score_then_recency((a.0, a.1), (b.0, b.1)));

    let rest = search::GroupedHits {
        conversations: Vec::new(),
        messages: Vec::new(),
        ..grouped
    };
    let ordered: Vec<Row> = session_band
        .into_iter()
        .map(|(_, _, hit)| hit)
        .chain(search::flatten_grouped(rest))
        .filter_map(|hit| rows.remove(hit.id()))
        .filter(|row| {
            snapshot.mode != Mode::Content
                || matches!(row.target, Picked::File { line: Some(_), .. })
        })
        .collect();
    Ok(ordered
        .into_iter()
        .map(|row| {
            let highlights = match &row.target {
                Picked::Session { .. } | Picked::Message { .. } => term_ranges(&row.label, query),
                _ => fuzzy_match(query, &row.label)
                    .map(|hit| utf16_highlights(&row.label, &hit.positions))
                    .unwrap_or_default(),
            };
            RankedRow { row, highlights }
        })
        .collect())
}

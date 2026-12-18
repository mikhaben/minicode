use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use minicode_app_client::rules::app_search::{
    self as search, AppSearchHit, ContentHit, ConversationHit, FileHit, MessageHit, ProjectHit,
    SearchScope,
};
use minicode_app_client::rules::automation_mentions::readable_text;
use minicode_app_client::rules::file_ranking::{self, ProjectFileIndex, fuzzy_match, fuzzy_score};
use minicode_connection::minicode_protocol::history::{SearchHitKind, SessionSearchResult};
use minicode_connection::minicode_protocol::search::SearchState;
use minicode_connection::minicode_protocol::sessions::{HostProject, HostSessionSummary};
use minicode_ui::palette::PaletteIcon;

use super::{AutomationEntry, Mode, Picked, Row, recency_bonus, utf16_highlights};

pub(super) struct RankedRow {
    pub(super) row: Row,
    pub(super) highlights: Vec<Range<usize>>,
}

pub(super) struct SearchSnapshot {
    pub(super) query: String,
    pub(super) scope: SearchScope,
    pub(super) mode: Mode,
    pub(super) now_ms: i64,
    pub(super) machine_env: Option<String>,
    pub(super) files: Option<Arc<ProjectFileIndex>>,
    pub(super) recents: Vec<String>,
    pub(super) sessions: Option<Arc<[HostSessionSummary]>>,
    pub(super) messages: Option<SessionSearchResult>,
    pub(super) projects: Vec<HostProject>,
    pub(super) automations: Vec<AutomationEntry>,
    pub(super) content: Option<SearchState>,
}

impl SearchSnapshot {
    pub(super) fn needs_background(&self) -> bool {
        if self.query.is_empty() || self.mode == Mode::Content {
            return false;
        }
        self.files.as_ref().is_some_and(|files| !files.is_empty())
            || self
                .sessions
                .as_ref()
                .is_some_and(|sessions| !sessions.is_empty())
    }
}

pub(super) fn rank_snapshot(snapshot: &SearchSnapshot) -> Result<Vec<RankedRow>, String> {
    let query = snapshot.query.as_str();
    let mut hits = Vec::new();
    let mut rows = HashMap::new();
    let now = snapshot.now_ms;

    if let Some(sessions) = &snapshot.sessions
        && !query.is_empty()
    {
        for session in sessions.iter().filter(|session| !session.archived) {
            let title = minicode_app_client::rules::labels::session_display_title(
                &session.title,
                &session.harness,
            );
            let Some(score) =
                fuzzy_score(query, title).or_else(|| fuzzy_score(query, &session.title))
            else {
                continue;
            };
            let id = format!("conversation:{}", session.id);
            rows.insert(
                id.clone(),
                Row {
                    label: title.into(),
                    detail: session.cwd.clone(),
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
                title: title.into(),
                updated_at: session.updated_at,
                score: score + recency_bonus(session.updated_at, now),
                positions: Vec::new(),
            }));
        }
    }

    if let Some(messages) = &snapshot.messages {
        let machine_scope = crate::scope::Scope {
            env: snapshot.machine_env.clone(),
        };
        for hit in &messages.hits {
            let session_id = machine_scope.id(&hit.session_id);
            let title =
                minicode_app_client::rules::labels::session_display_title(&hit.title, &hit.harness)
                    .to_owned();
            let cwd = machine_scope.path(&hit.cwd);
            if hit.kind == SearchHitKind::Conversation {
                let id = format!("conversation:{session_id}");
                let row = Row {
                    label: title.clone(),
                    detail: cwd.clone(),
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
                    score: 10 + recency_bonus(hit.updated_at, now),
                    positions: Vec::new(),
                }));
            } else if let Some(block_id) = hit
                .block_id
                .as_ref()
                .filter(|_| hit.kind == SearchHitKind::Message)
            {
                let id = format!("message:{session_id}:{block_id}");
                let preview = readable_text(&hit.preview);
                rows.insert(
                    id.clone(),
                    Row {
                        label: preview.clone(),
                        detail: title.clone(),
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
                    role: hit.role.clone().unwrap_or_else(|| "assistant".into()),
                    preview,
                    score: 16 + recency_bonus(hit.updated_at, now),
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

        for automation in &snapshot.automations {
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

    let merged = search::merge_hits([hits]);
    let ordered: Vec<Row> = search::flatten_grouped(search::group_hits(merged, snapshot.scope))
        .into_iter()
        .filter_map(|hit| rows.remove(hit.id()))
        .filter(|row| {
            snapshot.mode != Mode::Content
                || matches!(row.target, Picked::File { line: Some(_), .. })
        })
        .collect();
    Ok(ordered
        .into_iter()
        .map(|row| {
            let highlights = fuzzy_match(query, &row.label)
                .map(|hit| utf16_highlights(&row.label, &hit.positions))
                .unwrap_or_default();
            RankedRow { row, highlights }
        })
        .collect())
}

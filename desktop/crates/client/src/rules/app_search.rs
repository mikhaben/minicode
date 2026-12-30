use std::collections::HashMap;

use minicode_protocol::HarnessId;
use serde::{Deserialize, Serialize};

use super::collation::locale_compare;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchScope {
    All,
    Conversations,
    Files,
    Projects,
    Automations,
    Notes,
    Jobs,
}

impl SearchScope {
    pub fn includes(self, scope: Self) -> bool {
        self == Self::All || self == scope
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationHit {
    pub id: String,
    pub session_id: String,
    pub cwd: String,
    pub harness: HarnessId,
    pub title: String,
    pub updated_at: i64,
    pub score: i64,
    pub positions: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageHit {
    pub id: String,
    pub session_id: String,
    pub cwd: String,
    pub harness: HarnessId,
    pub title: String,
    pub updated_at: i64,
    pub block_id: String,
    pub role: String,
    pub preview: String,
    pub score: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHit {
    pub id: String,
    pub path: String,
    pub relative: String,
    pub name: String,
    pub score: i64,
    pub positions: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentHit {
    pub id: String,
    pub path: String,
    pub relative: String,
    pub name: String,
    pub line: u32,
    pub column: u32,
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectHit {
    pub id: String,
    pub path: String,
    pub name: String,
    pub score: i64,
    pub positions: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationHit {
    pub id: String,
    pub automation_id: String,
    pub name: String,
    pub score: i64,
    pub positions: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordHit {
    pub id: String,
    pub score: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AppSearchHit {
    Conversation(ConversationHit),
    Message(MessageHit),
    File(FileHit),
    Content(ContentHit),
    Project(ProjectHit),
    Automation(AutomationHit),
    Note(RecordHit),
    Job(RecordHit),
}

impl AppSearchHit {
    pub fn id(&self) -> &str {
        match self {
            Self::Conversation(hit) => &hit.id,
            Self::Message(hit) => &hit.id,
            Self::File(hit) => &hit.id,
            Self::Content(hit) => &hit.id,
            Self::Project(hit) => &hit.id,
            Self::Automation(hit) => &hit.id,
            Self::Note(hit) | Self::Job(hit) => &hit.id,
        }
    }

    fn score(&self) -> i64 {
        match self {
            Self::Conversation(hit) => hit.score,
            Self::Message(hit) => hit.score,
            Self::File(hit) => hit.score,
            Self::Content(_) => 0,
            Self::Project(hit) => hit.score,
            Self::Automation(hit) => hit.score,
            Self::Note(hit) | Self::Job(hit) => hit.score,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GroupedHits {
    pub conversations: Vec<ConversationHit>,
    pub messages: Vec<MessageHit>,
    pub files: Vec<FileHit>,
    pub content: Vec<ContentHit>,
    pub projects: Vec<ProjectHit>,
    pub automations: Vec<AutomationHit>,
    pub notes: Vec<RecordHit>,
    pub jobs: Vec<RecordHit>,
}

#[derive(Default)]
struct Limits {
    conversations: usize,
    messages: usize,
    files: usize,
    content: usize,
    projects: usize,
    automations: usize,
}

fn scope_limits(scope: SearchScope) -> Limits {
    match scope {
        SearchScope::All => Limits {
            conversations: 8,
            messages: 8,
            files: 10,
            content: 12,
            projects: 6,
            automations: 6,
        },
        SearchScope::Conversations => Limits {
            conversations: 24,
            messages: 24,
            files: 0,
            content: 0,
            projects: 0,
            automations: 0,
        },
        SearchScope::Files => Limits {
            conversations: 0,
            messages: 0,
            files: 40,
            content: 48,
            projects: 0,
            automations: 0,
        },
        SearchScope::Projects => Limits {
            conversations: 0,
            messages: 0,
            files: 0,
            content: 0,
            projects: 24,
            automations: 0,
        },
        SearchScope::Automations => Limits {
            conversations: 0,
            messages: 0,
            files: 0,
            content: 0,
            projects: 0,
            automations: 24,
        },
        SearchScope::Notes | SearchScope::Jobs => Limits::default(),
    }
}

pub fn merge_hits(lists: impl IntoIterator<Item = Vec<AppSearchHit>>) -> Vec<AppSearchHit> {
    let mut merged: Vec<AppSearchHit> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for hit in lists.into_iter().flatten() {
        match places.get(hit.id()) {
            Some(&place) => {
                if hit.score() > merged[place].score() {
                    merged[place] = hit;
                }
            }
            None => {
                places.insert(hit.id().to_owned(), merged.len());
                merged.push(hit);
            }
        }
    }
    merged
}

pub fn by_score_then_recency(
    (a_score, a_updated): (i64, i64),
    (b_score, b_updated): (i64, i64),
) -> std::cmp::Ordering {
    b_score.cmp(&a_score).then(b_updated.cmp(&a_updated))
}

pub fn group_hits(hits: Vec<AppSearchHit>, scope: SearchScope) -> GroupedHits {
    let mut grouped = GroupedHits::default();
    for hit in hits {
        match hit {
            AppSearchHit::Conversation(hit) => grouped.conversations.push(hit),
            AppSearchHit::Message(hit) => grouped.messages.push(hit),
            AppSearchHit::File(hit) => grouped.files.push(hit),
            AppSearchHit::Content(hit) => grouped.content.push(hit),
            AppSearchHit::Project(hit) => grouped.projects.push(hit),
            AppSearchHit::Automation(hit) => grouped.automations.push(hit),
            AppSearchHit::Note(hit) if scope.includes(SearchScope::Notes) => {
                grouped.notes.push(hit);
            }
            AppSearchHit::Job(hit) if scope.includes(SearchScope::Jobs) => {
                grouped.jobs.push(hit);
            }
            AppSearchHit::Note(_) | AppSearchHit::Job(_) => {}
        }
    }
    grouped
        .conversations
        .sort_by(|a, b| by_score_then_recency((a.score, a.updated_at), (b.score, b.updated_at)));
    grouped
        .messages
        .sort_by(|a, b| by_score_then_recency((a.score, a.updated_at), (b.score, b.updated_at)));
    grouped.files.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| locale_compare(&a.relative, &b.relative))
    });
    grouped.projects.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| locale_compare(&a.name, &b.name))
    });
    grouped.automations.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| locale_compare(&a.name, &b.name))
    });
    for records in [&mut grouped.notes, &mut grouped.jobs] {
        records.sort_by(|a, b| {
            by_score_then_recency((a.score, a.updated_at), (b.score, b.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
    }
    let limits = scope_limits(scope);
    grouped.conversations.truncate(limits.conversations);
    grouped.messages.truncate(limits.messages);
    grouped.files.truncate(limits.files);
    grouped.content.truncate(limits.content);
    grouped.projects.truncate(limits.projects);
    grouped.automations.truncate(limits.automations);
    grouped
}

pub fn flatten_grouped(grouped: GroupedHits) -> Vec<AppSearchHit> {
    let GroupedHits {
        conversations,
        messages,
        files,
        content,
        projects,
        automations,
        notes,
        jobs,
    } = grouped;
    conversations
        .into_iter()
        .map(AppSearchHit::Conversation)
        .chain(messages.into_iter().map(AppSearchHit::Message))
        .chain(files.into_iter().map(AppSearchHit::File))
        .chain(content.into_iter().map(AppSearchHit::Content))
        .chain(projects.into_iter().map(AppSearchHit::Project))
        .chain(automations.into_iter().map(AppSearchHit::Automation))
        .chain(notes.into_iter().map(AppSearchHit::Note))
        .chain(jobs.into_iter().map(AppSearchHit::Job))
        .collect()
}

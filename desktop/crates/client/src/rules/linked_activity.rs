use std::collections::BTreeMap;

use minicode_protocol::inbox::{InboxComment, InboxItem, InboxKind, InboxThread};
use minicode_protocol::sessions::{LinkedWorkItem, WorkItemKind};

use super::inbox::{parse_time_ms, review_state_label};
use super::inbox_start::matches_linked;
use super::workspace_tabs::same_project_path;

pub const SELF_ACTIVITY_MS: i64 = 10 * 60_000;
pub const SEEN_KEY: &str = "minicode.linkedSessionSeen";
pub const SEEN_LIMIT: usize = 500;
const CONCISE_UNITS: usize = 140;
pub const SHOWN_ENTRIES: usize = 3;
const PROMPT_ENTRIES: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedRow {
    pub id: String,
    pub linked: LinkedWorkItem,
    pub archived: bool,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelfActivity {
    pub provider: String,
    pub kind: Option<InboxKind>,
    pub repo: Option<String>,
    pub number: Option<u64>,
    pub project_path: Option<String>,
    pub recorded_at: i64,
}

impl SelfActivity {
    pub fn of(item: &InboxItem, recorded_at: i64) -> SelfActivity {
        SelfActivity {
            provider: item.provider.as_str().to_owned(),
            kind: Some(item.kind),
            repo: Some(item.repo.clone()),
            number: Some(item.number),
            project_path: None,
            recorded_at,
        }
    }

    pub fn pr(number: u64, project_path: &str, recorded_at: i64) -> SelfActivity {
        SelfActivity {
            provider: "github".to_owned(),
            kind: Some(InboxKind::Pr),
            repo: None,
            number: Some(number),
            project_path: Some(project_path.to_owned()),
            recorded_at,
        }
    }

    pub fn matches(&self, item: &InboxItem) -> bool {
        self.provider == item.provider.as_str()
            && self.kind.is_none_or(|kind| kind == item.kind)
            && self.number.is_none_or(|number| number == item.number)
            && self
                .repo
                .as_ref()
                .is_none_or(|repo| repo.trim().eq_ignore_ascii_case(item.repo.trim()))
            && self
                .project_path
                .as_ref()
                .is_none_or(|path| same_project_path(path, &item.project_path))
            && (self.repo.is_some() || self.number.is_some() || self.project_path.is_some())
    }
}

pub fn created_pr_number(url: &str) -> Option<u64> {
    let (_, rest) = url.trim().split_once("/pull/")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    rest[..end].parse().ok().filter(|number| *number > 0)
}

pub fn consume_self_activity(
    pending: &mut Vec<SelfActivity>,
    item: &InboxItem,
    now_ms: i64,
) -> bool {
    pending.retain(|activity| activity.recorded_at >= now_ms - SELF_ACTIVITY_MS);
    let before = pending.len();
    pending.retain(|activity| !activity.matches(item));
    pending.len() != before
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedUpdate {
    pub session_id: String,
    pub item: InboxItem,
    pub since: i64,
    pub updated_at: i64,
}

pub fn linked_updates<'a>(
    rows: impl IntoIterator<Item = &'a LinkedRow>,
    items: &[&InboxItem],
    seen_at: impl Fn(&str) -> i64,
) -> BTreeMap<String, LinkedUpdate> {
    let mut updates = BTreeMap::new();
    for row in rows {
        if row.archived {
            continue;
        }
        let Some(item) = items.iter().find(|item| matches_linked(item, &row.linked)) else {
            continue;
        };
        let since = row.updated_at.max(seen_at(&row.id));
        if let Some(remote) = parse_time_ms(&item.updated_at)
            && remote > since
        {
            updates.insert(
                row.id.clone(),
                LinkedUpdate {
                    session_id: row.id.clone(),
                    item: (*item).clone(),
                    since,
                    updated_at: remote,
                },
            );
        }
    }
    updates
}

pub fn mark_seen(seen: &mut BTreeMap<String, i64>, session_id: &str, remote: i64) {
    let entry = seen.entry(session_id.to_owned()).or_insert(remote);
    *entry = (*entry).max(remote);
    if seen.len() > SEEN_LIMIT {
        let mut newest = seen
            .iter()
            .map(|(id, at)| (*at, id.clone()))
            .collect::<Vec<_>>();
        newest.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        *seen = newest
            .into_iter()
            .take(SEEN_LIMIT)
            .map(|(at, id)| (id, at))
            .collect();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Comment,
    Review,
    ReviewComment,
    Commit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityEntry {
    pub id: String,
    pub kind: EntryKind,
    pub author: String,
    pub text: String,
    pub created_at: String,
    pub url: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActivityCounts {
    pub comments: usize,
    pub reviews: usize,
    pub commits: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardStatus {
    Loading,
    Ready,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalState {
    PrMerged,
    PrClosed,
    IssueClosed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateCard {
    pub kind: WorkItemKind,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub since: i64,
    pub updated_at: i64,
    pub status: CardStatus,
    pub counts: ActivityCounts,
    pub entries: Vec<ActivityEntry>,
    pub truncated: bool,
}

pub fn pending_card(update: &LinkedUpdate) -> UpdateCard {
    UpdateCard {
        kind: if update.item.kind == InboxKind::Pr {
            WorkItemKind::Pr
        } else {
            WorkItemKind::Issue
        },
        repo: update.item.repo.clone(),
        number: update.item.number,
        title: update.item.title.clone(),
        url: update.item.url.clone(),
        state: update.item.state.clone(),
        since: update.since,
        updated_at: update.updated_at,
        status: CardStatus::Loading,
        counts: ActivityCounts::default(),
        entries: Vec::new(),
        truncated: false,
    }
}

fn one_line(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn concise(value: &str) -> String {
    let text = one_line(value);
    if text.encode_utf16().count() <= CONCISE_UNITS {
        return text;
    }
    let mut units = 0;
    let mut out = String::new();
    for c in text.chars() {
        units += c.len_utf16();
        if units > CONCISE_UNITS - 1 {
            break;
        }
        out.push(c);
    }
    format!("{out}…")
}

fn after(timestamp: &str, since: i64) -> bool {
    parse_time_ms(timestamp).is_some_and(|at| at > since)
}

fn flatten(comments: &[InboxComment]) -> Vec<&InboxComment> {
    comments
        .iter()
        .flat_map(|comment| std::iter::once(comment).chain(flatten(&comment.replies)))
        .collect()
}

pub fn complete_card(card: &UpdateCard, thread: &InboxThread) -> UpdateCard {
    let comments = flatten(&thread.comments)
        .into_iter()
        .filter(|comment| after(&comment.created_at, card.since))
        .collect::<Vec<_>>();
    let commits = thread
        .commits
        .iter()
        .filter(|commit| after(&commit.committed_date, card.since))
        .collect::<Vec<_>>();
    let mut entries = comments
        .iter()
        .map(|comment| {
            let kind = match comment.kind.as_str() {
                "review" => EntryKind::Review,
                "review_comment" => EntryKind::ReviewComment,
                _ => EntryKind::Comment,
            };
            let text = if kind == EntryKind::Review {
                let parts = [review_state_label(&comment.state), comment.body.as_str()];
                concise(
                    &parts
                        .iter()
                        .filter(|part| !part.is_empty())
                        .copied()
                        .collect::<Vec<_>>()
                        .join(": "),
                )
            } else {
                concise(&comment.body)
            };
            ActivityEntry {
                id: comment.id.clone(),
                kind,
                author: comment.author.clone(),
                text,
                created_at: comment.created_at.clone(),
                url: comment.url.clone(),
            }
        })
        .chain(commits.iter().map(|commit| ActivityEntry {
            id: commit.oid.clone(),
            kind: EntryKind::Commit,
            author: commit.author.clone(),
            text: concise(&commit.message_headline),
            created_at: commit.committed_date.clone(),
            url: commit.url.clone(),
        }))
        .collect::<Vec<_>>();
    entries.sort_by_key(|entry| std::cmp::Reverse(parse_time_ms(&entry.created_at).unwrap_or(0)));
    UpdateCard {
        status: CardStatus::Ready,
        counts: ActivityCounts {
            comments: comments
                .iter()
                .filter(|comment| comment.kind != "review")
                .count(),
            reviews: comments
                .iter()
                .filter(|comment| comment.kind == "review")
                .count(),
            commits: commits.len(),
        },
        entries,
        truncated: thread.truncated,
        ..card.clone()
    }
}

pub fn terminal_state(card: &UpdateCard) -> Option<TerminalState> {
    let state = card.state.trim().to_lowercase();
    match (card.kind, state.as_str()) {
        (WorkItemKind::Pr, "merged") => Some(TerminalState::PrMerged),
        (WorkItemKind::Pr, "closed") => Some(TerminalState::PrClosed),
        (WorkItemKind::Pr, _) => None,
        (_, "closed") => Some(TerminalState::IssueClosed),
        _ => None,
    }
}

pub fn terminal_label(state: TerminalState) -> &'static str {
    match state {
        TerminalState::PrMerged => "Pull request merged",
        TerminalState::PrClosed => "Pull request closed",
        TerminalState::IssueClosed => "Issue closed",
    }
}

fn count_label(count: usize, singular: &str) -> String {
    format!("{count} {singular}{}", if count == 1 { "" } else { "s" })
}

pub fn update_summary(card: &UpdateCard) -> String {
    let parts = [
        (card.counts.commits, "new commit"),
        (card.counts.reviews, "new review"),
        (card.counts.comments, "new comment"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, singular)| count_label(count, singular))
    .collect::<Vec<_>>();
    if !parts.is_empty() {
        return parts.join(" · ");
    }
    match card.status {
        CardStatus::Loading => "Loading change details…".to_owned(),
        CardStatus::Error => "Updated on GitHub · details unavailable".to_owned(),
        CardStatus::Ready => "Metadata or status changed".to_owned(),
    }
}

pub fn entry_label(entry: &ActivityEntry) -> String {
    match entry.kind {
        EntryKind::Commit => format!("Commit {}", entry.id.chars().take(7).collect::<String>()),
        EntryKind::Review => "Review".to_owned(),
        EntryKind::ReviewComment => "Review comment".to_owned(),
        EntryKind::Comment => "Comment".to_owned(),
    }
}

pub fn kind_label(card: &UpdateCard) -> &'static str {
    if card.kind == WorkItemKind::Pr {
        "Pull request"
    } else {
        "Issue"
    }
}

pub fn is_discussion(card: &UpdateCard) -> bool {
    card.entries
        .first()
        .is_some_and(|entry| entry.kind != EntryKind::Commit)
}

pub fn agent_label(card: &UpdateCard) -> &'static str {
    match card.entries.first().map(|entry| entry.kind) {
        Some(EntryKind::Commit) => "Review with agent",
        Some(_) => "Address with agent",
        None => "Continue with agent",
    }
}

pub fn open_label(card: &UpdateCard) -> &'static str {
    match (card.entries.first().map(|entry| entry.kind), card.kind) {
        (Some(EntryKind::Commit), _) => "Open commit",
        (_, WorkItemKind::Pr) => "Open PR",
        _ => "Open issue",
    }
}

pub fn activity_prompt(card: &UpdateCard) -> String {
    let kind = if card.kind == WorkItemKind::Pr {
        "pull request"
    } else {
        "issue"
    };
    let instruction = match card.entries.first().map(|entry| entry.kind) {
        Some(EntryKind::Commit) => "Review the new commit and continue the work where needed.",
        Some(_) => "Address the new feedback and continue the work where needed.",
        None => "Review the latest update and continue the work where needed.",
    };
    let mut details = card
        .entries
        .iter()
        .take(PROMPT_ENTRIES)
        .map(|entry| {
            let actor = if entry.author.is_empty() {
                String::new()
            } else {
                format!(" by @{}", entry.author)
            };
            let kind = match entry.kind {
                EntryKind::Comment => "comment",
                EntryKind::Review => "review",
                EntryKind::ReviewComment => "review comment",
                EntryKind::Commit => "commit",
            };
            let text = if entry.text.is_empty() {
                "No message"
            } else {
                entry.text.as_str()
            };
            format!("- {kind}{actor}: {text}")
        })
        .collect::<Vec<_>>();
    if details.is_empty() {
        details.push(format!(
            "- {}; current state: {}",
            update_summary(card),
            card.state
        ));
    }
    [
        instruction.to_owned(),
        String::new(),
        format!("The linked GitHub {kind} has new activity:"),
        String::new(),
        format!("#{} {}", card.number, card.title),
        card.url.clone(),
        String::new(),
    ]
    .into_iter()
    .chain(details)
    .collect::<Vec<_>>()
    .join("\n")
}

#[cfg(test)]
mod tests;

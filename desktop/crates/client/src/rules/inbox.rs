use std::collections::{BTreeMap, HashSet};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use minicode_display::text::js_round;
use minicode_protocol::inbox::{InboxItem, InboxKind, InboxSeen, StateFilter};
use minicode_protocol::sessions::WorkItemKind;
use minicode_protocol::settings::{InboxFilters, InboxStatusFilter, InboxTime};

use super::appearance::HexColor;
use super::paths::path_key;
use super::session_filters::{SessionTimeFilter, time_filter_start};

pub const REMOTE_PREFIX: &str = "remote://";
pub const MARK_READ_BATCH: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InboxSource {
    Github,
    Gitlab,
}

impl InboxSource {
    pub const ALL: [InboxSource; 2] = [InboxSource::Github, InboxSource::Gitlab];

    pub fn as_str(self) -> &'static str {
        match self {
            InboxSource::Github => "github",
            InboxSource::Gitlab => "gitlab",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            InboxSource::Github => "GitHub",
            InboxSource::Gitlab => "GitLab",
        }
    }

    pub fn parse(text: &str) -> Option<InboxSource> {
        InboxSource::ALL
            .into_iter()
            .find(|source| source.as_str() == text)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourceConnections {
    pub github: Option<bool>,
    pub gitlab: Option<bool>,
}

impl SourceConnections {
    pub fn get(&self, source: InboxSource) -> Option<bool> {
        match source {
            InboxSource::Github => self.github,
            InboxSource::Gitlab => self.gitlab,
        }
    }

    pub fn set(&mut self, source: InboxSource, connected: Option<bool>) {
        match source {
            InboxSource::Github => self.github = connected,
            InboxSource::Gitlab => self.gitlab = connected,
        }
    }
}

pub fn visible_sources(connections: SourceConnections) -> Vec<InboxSource> {
    InboxSource::ALL
        .into_iter()
        .filter(|source| connections.get(*source) != Some(false))
        .collect()
}

pub fn connectable_sources(connections: SourceConnections) -> Vec<InboxSource> {
    InboxSource::ALL
        .into_iter()
        .filter(|source| connections.get(*source) == Some(false))
        .collect()
}

pub fn resolve_source(source: InboxSource, connections: SourceConnections) -> InboxSource {
    let visible = visible_sources(connections);
    if visible.contains(&source) {
        source
    } else {
        visible.first().copied().unwrap_or(InboxSource::Github)
    }
}

pub fn default_filters() -> InboxFilters {
    InboxFilters {
        assigned_to_me: false,
        hidden_projects: Vec::new(),
        hidden_kinds: Vec::new(),
        time: InboxTime::All,
        status: InboxStatusFilter {
            open: false,
            draft: false,
            closed: false,
            merged: false,
        },
    }
}

fn any_status(status: InboxStatusFilter) -> bool {
    status.open || status.draft || status.closed || status.merged
}

pub fn has_active_filters(filters: &InboxFilters) -> bool {
    filters.assigned_to_me
        || !filters.hidden_projects.is_empty()
        || !filters.hidden_kinds.is_empty()
        || time_filter(filters.time) != SessionTimeFilter::All
        || any_status(filters.status)
}

pub fn fetch_state(filters: &InboxFilters) -> StateFilter {
    let status = filters.status;
    if status.closed || status.merged || !(status.open || status.draft) {
        StateFilter::All
    } else {
        StateFilter::Open
    }
}

pub fn prune_filters<'a>(
    filters: &InboxFilters,
    project_paths: impl IntoIterator<Item = &'a str>,
) -> InboxFilters {
    let known = project_paths
        .into_iter()
        .map(path_key)
        .collect::<HashSet<_>>();
    InboxFilters {
        hidden_projects: filters
            .hidden_projects
            .iter()
            .filter(|path| known.contains(path_key(path)))
            .cloned()
            .collect(),
        ..filters.clone()
    }
}

pub fn time_filter(time: InboxTime) -> SessionTimeFilter {
    match time {
        InboxTime::Today => SessionTimeFilter::Today,
        InboxTime::Week => SessionTimeFilter::LastWeek,
        InboxTime::Month => SessionTimeFilter::LastMonth,
        InboxTime::All | InboxTime::Unknown => SessionTimeFilter::All,
    }
}

pub fn inbox_time(filter: SessionTimeFilter) -> InboxTime {
    match filter {
        SessionTimeFilter::All => InboxTime::All,
        SessionTimeFilter::Today => InboxTime::Today,
        SessionTimeFilter::LastWeek => InboxTime::Week,
        SessionTimeFilter::LastMonth => InboxTime::Month,
    }
}

pub fn hides_kind(hidden: WorkItemKind, kind: InboxKind) -> bool {
    matches!(
        (hidden, kind),
        (WorkItemKind::Issue, InboxKind::Issue) | (WorkItemKind::Pr, InboxKind::Pr)
    )
}

pub fn toggle_kind(filters: &mut InboxFilters, kind: WorkItemKind) {
    match filters
        .hidden_kinds
        .iter()
        .position(|hidden| *hidden == kind)
    {
        Some(index) => {
            filters.hidden_kinds.remove(index);
        }
        None => filters.hidden_kinds.push(kind),
    }
}

pub fn toggle_project(filters: &mut InboxFilters, path: &str) {
    match filters
        .hidden_projects
        .iter()
        .position(|hidden| hidden == path)
    {
        Some(index) => {
            filters.hidden_projects.remove(index);
        }
        None => filters.hidden_projects.push(path.to_owned()),
    }
}

pub fn parse_time_ms(iso: &str) -> Option<i64> {
    iso.trim()
        .parse::<Timestamp>()
        .ok()
        .map(|at| at.as_millisecond())
}

pub fn updated_ms(iso: &str) -> i64 {
    parse_time_ms(iso).unwrap_or(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemStatus {
    Open,
    Draft,
    Closed,
    Merged,
}

impl ItemStatus {
    pub fn label(self) -> &'static str {
        match self {
            ItemStatus::Open => "Open",
            ItemStatus::Draft => "Draft",
            ItemStatus::Closed => "Closed",
            ItemStatus::Merged => "Merged",
        }
    }
}

pub fn item_status(item: &InboxItem) -> ItemStatus {
    if item.draft {
        ItemStatus::Draft
    } else if item.state == "merged" {
        ItemStatus::Merged
    } else if item.state == "closed" {
        ItemStatus::Closed
    } else {
        ItemStatus::Open
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusGlyph {
    Draft,
    Merged,
    Completed,
    ClosedPr,
    ClosedIssue,
    OpenPr,
    OpenIssue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusTone {
    Tertiary,
    Command,
    Failed,
    Done,
}

pub fn status_mark(item: &InboxItem) -> (StatusGlyph, StatusTone, ItemStatus) {
    let status = item_status(item);
    let pr = item.kind == InboxKind::Pr;
    let (glyph, tone) = match status {
        ItemStatus::Draft => (StatusGlyph::Draft, StatusTone::Tertiary),
        ItemStatus::Merged => (StatusGlyph::Merged, StatusTone::Command),
        ItemStatus::Closed
            if item.provider.as_str() == "github"
                && item.kind == InboxKind::Issue
                && item
                    .state_reason
                    .as_deref()
                    .is_some_and(|reason| reason.trim().eq_ignore_ascii_case("completed")) =>
        {
            (StatusGlyph::Completed, StatusTone::Command)
        }
        ItemStatus::Closed if pr => (StatusGlyph::ClosedPr, StatusTone::Failed),
        ItemStatus::Closed => (StatusGlyph::ClosedIssue, StatusTone::Failed),
        ItemStatus::Open if pr => (StatusGlyph::OpenPr, StatusTone::Done),
        ItemStatus::Open => (StatusGlyph::OpenIssue, StatusTone::Done),
    };
    (glyph, tone, status)
}

pub fn kind_label(item: &InboxItem) -> &'static str {
    match (item.kind, item.provider.as_str()) {
        (InboxKind::Pr, "gitlab") => "Merge request",
        (InboxKind::Pr, _) => "Pull request",
        _ => "Issue",
    }
}

pub fn item_ref(item: &InboxItem) -> String {
    format!("#{}", item.number)
}

pub fn identity_key(item: &InboxItem) -> String {
    let repo = item.repo.trim().to_lowercase();
    if !repo.is_empty() {
        return format!("{repo}:{}:{}", item.kind.as_str(), item.number);
    }
    let url = item.url.trim().to_lowercase();
    if !url.is_empty() {
        return url;
    }
    format!("{}:{}", item.kind.as_str(), item.number)
}

pub fn item_key(item: &InboxItem) -> String {
    format!("{}:{}", item.provider.as_str(), identity_key(item))
}

pub fn matches_query(item: &InboxItem, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    let kind = match (item.kind, item.provider.as_str()) {
        (InboxKind::Pr, "gitlab") => "merge request mr",
        (InboxKind::Pr, _) => "pull request pr",
        _ => "issue",
    };
    let number = item.number.to_string();
    let reference = format!("#{number}");
    let haystack = [
        item.title.as_str(),
        item.repo.as_str(),
        item.project_path.as_str(),
        item.attention_reason.as_deref().unwrap_or_default(),
        kind,
        reference.as_str(),
        number.as_str(),
    ]
    .into_iter()
    .chain(item.labels.iter().map(|label| label.name.as_str()))
    .chain(item.assignees.iter().map(|person| person.login.as_str()))
    .collect::<Vec<_>>()
    .join(" ")
    .to_lowercase();
    haystack.contains(&needle)
}

pub fn apply_filters<'a>(
    items: &'a [InboxItem],
    filters: &InboxFilters,
    query: &str,
    now_ms: i64,
    tz: &TimeZone,
    source: Option<InboxSource>,
) -> Vec<&'a InboxItem> {
    let hidden_projects = if source == Some(InboxSource::Gitlab) && filters.assigned_to_me {
        HashSet::new()
    } else {
        filters
            .hidden_projects
            .iter()
            .map(|path| path_key(path))
            .collect::<HashSet<_>>()
    };
    let time = time_filter(filters.time);
    let start = time_filter_start(time, now_ms, tz);
    let status = filters.status;
    items
        .iter()
        .filter(|item| source.is_none_or(|source| item.provider.as_str() == source.as_str()))
        .filter(|item| {
            let path = path_key(&item.project_path);
            item.project_path.is_empty() || !hidden_projects.contains(path)
        })
        .filter(|item| {
            !filters
                .hidden_kinds
                .iter()
                .any(|kind| hides_kind(*kind, item.kind))
        })
        .filter(|item| {
            time == SessionTimeFilter::All
                || parse_time_ms(&item.updated_at).is_some_and(|updated| updated >= start)
        })
        .filter(|item| {
            !any_status(status)
                || match item_status(item) {
                    ItemStatus::Open => status.open,
                    ItemStatus::Draft => status.draft,
                    ItemStatus::Closed => status.closed,
                    ItemStatus::Merged => status.merged,
                }
        })
        .filter(|item| matches_query(item, query))
        .collect()
}

pub fn merge_pages(first: &[InboxItem], later: &[InboxItem]) -> Vec<InboxItem> {
    let mut seen = HashSet::new();
    let mut merged = first
        .iter()
        .chain(later)
        .filter(|item| seen.insert(item_key(item)))
        .cloned()
        .collect::<Vec<_>>();
    merged.sort_by_key(|item| std::cmp::Reverse(updated_ms(&item.updated_at)));
    merged
}

pub fn projects_for_rail(paths: &[String], cwd: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let unique = paths
        .iter()
        .filter(|path| !path.is_empty() && !path.starts_with(REMOTE_PREFIX))
        .filter(|path| seen.insert(path_key(path).to_owned()))
        .cloned()
        .collect::<Vec<_>>();
    let current = (!cwd.is_empty())
        .then(|| {
            unique
                .iter()
                .find(|path| path_key(path) == path_key(cwd))
                .cloned()
        })
        .flatten();
    current
        .iter()
        .cloned()
        .chain(
            unique
                .into_iter()
                .filter(|path| current.as_deref() != Some(path.as_str())),
        )
        .collect()
}

pub fn list_cache_key(projects: &[String], assigned_to_me: bool, state: StateFilter) -> String {
    let mut paths = projects_for_rail(projects, "")
        .iter()
        .map(|path| path_key(path).to_owned())
        .collect::<Vec<_>>();
    paths.sort();
    format!(
        "{}:{}:{}",
        u8::from(assigned_to_me),
        match state {
            StateFilter::Open => "open",
            _ => "all",
        },
        paths.join("|")
    )
}

pub fn gitlab_attention_label(reason: &str) -> String {
    let action = reason.trim().to_lowercase();
    let fixed = match action.as_str() {
        "assigned" => "Assigned to you",
        "mentioned" | "directly_addressed" => "Mentioned you",
        "review_requested" => "Review requested",
        "review_submitted" => "Review submitted",
        "approval_required" => "Approval required",
        "build_failed" => "Pipeline failed",
        "unmergeable" => "Cannot be merged",
        "merge_train_removed" => "Removed from merge train",
        "member_access_requested" => "Access requested",
        "marked" => "Added to your to-dos",
        _ => "",
    };
    if !fixed.is_empty() {
        return fixed.to_owned();
    }
    action
        .split('_')
        .filter(|word| !word.is_empty())
        .enumerate()
        .map(|(index, word)| {
            if index == 0 {
                let mut chars = word.chars();
                chars.next().map_or_else(String::new, |first| {
                    first.to_uppercase().chain(chars).collect()
                })
            } else {
                word.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn review_decision_label(decision: &str) -> &'static str {
    match decision.trim().to_uppercase().as_str() {
        "APPROVED" => "Approved",
        "CHANGES_REQUESTED" => "Changes requested",
        "REVIEW_REQUIRED" => "Review required",
        _ => "",
    }
}

pub fn review_state_label(state: &str) -> &'static str {
    match state.trim().to_uppercase().as_str() {
        "APPROVED" => "Approved",
        "CHANGES_REQUESTED" => "Requested changes",
        "DISMISSED" => "Dismissed",
        "COMMENTED" => "Commented",
        _ => "",
    }
}

pub fn label_color(value: &str) -> Option<HexColor> {
    HexColor::parse(&format!("#{}", value.trim().trim_start_matches('#')))
}

pub fn format_relative_time(iso: &str, now_ms: i64) -> String {
    let Some(then) = parse_time_ms(iso) else {
        return String::new();
    };
    let divisions: [(f64, &str); 7] = [
        (60., "second"),
        (60., "minute"),
        (24., "hour"),
        (7., "day"),
        (4.34524, "week"),
        (12., "month"),
        (f64::INFINITY, "year"),
    ];
    let mut value = js_round((then - now_ms) as f64 / 1000.);
    let mut amount = value.abs();
    let mut unit = "second";
    for (step, next) in divisions {
        unit = next;
        if amount < step {
            break;
        }
        value = js_round(value / step);
        amount = value.abs();
    }
    let value = value as i64;
    let named = match (unit, value) {
        ("second", 0) => Some("now"),
        ("minute", 0) => Some("this minute"),
        ("hour", 0) => Some("this hour"),
        ("day", 0) => Some("today"),
        ("day", -1) => Some("yesterday"),
        ("day", 1) => Some("tomorrow"),
        ("week", 0) => Some("this week"),
        ("week", -1) => Some("last week"),
        ("week", 1) => Some("next week"),
        ("month", 0) => Some("this month"),
        ("month", -1) => Some("last month"),
        ("month", 1) => Some("next month"),
        ("year", 0) => Some("this year"),
        ("year", -1) => Some("last year"),
        ("year", 1) => Some("next year"),
        _ => None,
    };
    if let Some(named) = named {
        return named.to_owned();
    }
    let count = value.unsigned_abs();
    let plural = if count == 1 { "" } else { "s" };
    if value < 0 {
        format!("{count} {unit}{plural} ago")
    } else {
        format!("in {count} {unit}{plural}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenEntry {
    pub key: String,
    pub updated_at: String,
    pub unread: Option<bool>,
    pub notification_id: Option<String>,
}

impl SeenEntry {
    pub fn of(item: &InboxItem) -> SeenEntry {
        SeenEntry {
            key: item_key(item),
            updated_at: item.updated_at.clone(),
            unread: item.unread,
            notification_id: item.notification_id.clone(),
        }
    }

    fn github(&self) -> bool {
        self.key.starts_with("github:")
    }

    fn thread_unread(&self, marking: &HashSet<String>) -> bool {
        self.unread == Some(true)
            && !self
                .notification_id
                .as_ref()
                .is_some_and(|id| marking.contains(id))
    }
}

pub fn is_unseen(entry: &SeenEntry, seen: &InboxSeen, marking: &HashSet<String>) -> bool {
    if entry.key.is_empty() {
        return false;
    }
    if entry.github() {
        return entry.thread_unread(marking);
    }
    if !seen.seeded {
        return false;
    }
    seen.items
        .get(&entry.key)
        .is_none_or(|was| updated_ms(&entry.updated_at) > *was)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkPlan {
    pub threads: Vec<Vec<String>>,
    pub seen: Vec<(String, String)>,
}

pub fn mark_plan(entries: &[SeenEntry], marking: &HashSet<String>) -> MarkPlan {
    let mut ids = Vec::<String>::new();
    for entry in entries.iter().filter(|entry| entry.github()) {
        if let Some(id) = entry
            .notification_id
            .as_ref()
            .filter(|_| entry.thread_unread(marking))
            && !ids.contains(id)
        {
            ids.push(id.clone());
        }
    }
    MarkPlan {
        threads: ids
            .chunks(MARK_READ_BATCH)
            .map(<[String]>::to_vec)
            .collect(),
        seen: entries
            .iter()
            .filter(|entry| !entry.github())
            .map(|entry| (entry.key.clone(), entry.updated_at.clone()))
            .collect(),
    }
}

pub fn mark_error(
    asked: usize,
    marked: usize,
    failed: usize,
    reason: Option<&str>,
    seen_error: Option<&str>,
) -> Option<String> {
    let reason = reason.unwrap_or_default();
    let threads = (failed > 0).then(|| {
        if marked > 0 {
            format!("Marked {marked} of {asked} as read; {failed} failed: {reason}")
        } else if asked > 1 {
            format!("Could not mark {asked} as read: {reason}")
        } else {
            format!("Could not mark as read: {reason}")
        }
    });
    let seen = seen_error.map(|error| format!("Could not save read status: {error}"));
    let errors = threads.into_iter().chain(seen).collect::<Vec<_>>();
    (!errors.is_empty()).then(|| errors.join(" "))
}

pub fn provider_error_text(source: InboxSource, error: &str) -> String {
    if error.starts_with(source.label()) {
        error.to_owned()
    } else {
        format!("{}: {error}", source.label())
    }
}

pub fn empty_list_text(
    source: InboxSource,
    searching: bool,
    filtered: bool,
    assigned_to_me: bool,
    no_projects: bool,
) -> &'static str {
    let gitlab = source == InboxSource::Gitlab;
    if searching {
        return if gitlab {
            "No matching issues or merge requests"
        } else {
            "No matching issues or pull requests"
        };
    }
    if filtered {
        return match (gitlab, assigned_to_me) {
            (true, true) => "Nothing needs your attention",
            (true, false) => "No GitLab items match these filters",
            (false, _) => "No issues or pull requests match these filters",
        };
    }
    if no_projects {
        "Open a project to fill the inbox"
    } else if gitlab {
        "No matching issues or merge requests"
    } else {
        "No matching issues or pull requests"
    }
}

pub fn errors_by_source(errors: &BTreeMap<String, String>) -> Vec<(InboxSource, String)> {
    InboxSource::ALL
        .into_iter()
        .filter_map(|source| {
            errors
                .get(source.as_str())
                .map(|error| (source, error.clone()))
        })
        .collect()
}

#[cfg(test)]
mod tests;

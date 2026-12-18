use std::collections::{HashMap, HashSet};

use minicode_protocol::sessions::{HostSessionSummary, TurnState};

use super::paths::{path_key, project_name};
use super::session_list::{SESSION_PRIORITY, flat_list_roots};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusBucket {
    Needs,
    Working,
    Idle,
}

impl StatusBucket {
    pub fn as_str(self) -> &'static str {
        match self {
            StatusBucket::Needs => "needs",
            StatusBucket::Working => "working",
            StatusBucket::Idle => "idle",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            StatusBucket::Needs => "Needs you",
            StatusBucket::Working => "Working",
            StatusBucket::Idle => "Idle",
        }
    }
}

pub const PINNED_SECTION: &str = "pinned";

pub const STATUS_SECTIONS: [StatusBucket; 3] = [
    StatusBucket::Needs,
    StatusBucket::Working,
    StatusBucket::Idle,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigatorBucket {
    All,
    Status(StatusBucket),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionSort {
    Project,
    Priority,
}

pub fn bucket_of(priority: Option<u8>) -> StatusBucket {
    match priority {
        Some(priority) if priority == SESSION_PRIORITY.needs => StatusBucket::Needs,
        Some(priority) if priority == SESSION_PRIORITY.working => StatusBucket::Working,
        _ => StatusBucket::Idle,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PriorityFacts {
    pub needs_approval: bool,
    pub busy: bool,
    pub done: bool,
}

pub fn session_priority(session: &HostSessionSummary, facts: PriorityFacts) -> u8 {
    if facts.needs_approval {
        return SESSION_PRIORITY.needs;
    }
    if facts.busy {
        return SESSION_PRIORITY.working;
    }
    let failed = session
        .latest_turn
        .as_ref()
        .is_some_and(|turn| turn.state == TurnState::Failed);
    if facts.done && failed {
        return SESSION_PRIORITY.needs;
    }
    SESSION_PRIORITY.idle
}

#[derive(Clone, Copy, Debug)]
pub struct NavigatorRow<'a> {
    pub summary: &'a HostSessionSummary,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionFolder {
    pub id: String,
    pub name: String,
    pub session_ids: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionKind {
    Pinned,
    Reminders,
    Folder,
    Project,
    Flat,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavigatorSection {
    pub kind: SectionKind,
    pub key: String,
    pub title: String,
    pub project: Option<String>,
    pub folder_id: Option<String>,
    pub rows: Vec<usize>,
}

impl NavigatorSection {
    fn new(kind: SectionKind, key: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            kind,
            key: key.into(),
            title: title.into(),
            project: None,
            folder_id: None,
            rows: Vec::new(),
        }
    }

    fn with_rows(mut self, rows: Vec<usize>) -> Self {
        self.rows = rows;
        self
    }
}

pub struct NavigatorInput<'a> {
    pub rows: &'a [NavigatorRow<'a>],
    pub sessions: &'a [&'a HostSessionSummary],
    pub priorities: &'a HashMap<String, u8>,
    pub sort: SessionSort,
    pub project: Option<&'a str>,
    pub bucket: NavigatorBucket,
    pub folders_by_project: &'a HashMap<String, Vec<SessionFolder>>,
    pub reminder_ids: &'a [String],
    pub projects: &'a [String],
    pub loading: &'a [String],
}

fn listed_roots(
    rows: &[NavigatorRow],
    indexes: &[usize],
    sessions: &[&HostSessionSummary],
) -> Vec<usize> {
    let roots = flat_list_roots(sessions, sessions, |session| *session)
        .into_iter()
        .map(|session| session.id.as_str())
        .collect::<HashSet<_>>();
    indexes
        .iter()
        .copied()
        .filter(|&index| roots.contains(rows[index].summary.id.as_str()))
        .collect()
}

fn unique<'s>(items: impl IntoIterator<Item = &'s str>) -> Vec<&'s str> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(*item))
        .collect()
}

pub fn build_navigator_sections(input: &NavigatorInput) -> Vec<NavigatorSection> {
    let NavigatorInput {
        rows: all_rows,
        priorities,
        sort,
        ..
    } = *input;
    let id = |index: usize| all_rows[index].summary.id.as_str();
    let cwd = |index: usize| path_key(&all_rows[index].summary.cwd);
    let every: Vec<usize> = (0..all_rows.len()).collect();
    let rows = listed_roots(all_rows, &every, input.sessions);
    if let (SessionSort::Priority, NavigatorBucket::Status(bucket)) = (sort, input.bucket) {
        let members = rows
            .into_iter()
            .filter(|&index| bucket_of(priorities.get(id(index)).copied()) == bucket)
            .collect::<Vec<_>>();
        let flat = NavigatorSection::new(
            SectionKind::Flat,
            format!("bucket:{}", bucket.as_str()),
            bucket.title(),
        )
        .with_rows(members);
        return [flat]
            .into_iter()
            .filter(|section| !section.rows.is_empty())
            .collect();
    }
    let selected = input.project.map(path_key).filter(|project| {
        sort == SessionSort::Project
            && input
                .projects
                .iter()
                .any(|entry| path_key(entry) == *project)
    });
    let scoped: Vec<usize> = match selected {
        Some(selected) => rows
            .into_iter()
            .filter(|&index| cwd(index) == selected)
            .collect(),
        None => rows,
    };
    let by_id: HashMap<&str, usize> = scoped.iter().map(|&index| (id(index), index)).collect();
    let listed = input.projects.iter().map(|path| path_key(path));
    let order: Vec<&str> = match sort {
        SessionSort::Priority => unique(listed.chain(scoped.iter().map(|&index| cwd(index)))),
        SessionSort::Project => unique(listed),
    }
    .into_iter()
    .filter(|path| selected.is_none_or(|selected| *path == selected))
    .collect();
    let folders: HashMap<&str, &Vec<SessionFolder>> = input
        .folders_by_project
        .iter()
        .map(|(path, list)| (path_key(path), list))
        .collect();

    let reminders: Vec<usize> = unique(input.reminder_ids.iter().map(String::as_str))
        .into_iter()
        .filter_map(|reminder| by_id.get(reminder).copied())
        .collect();
    let mut placed: HashSet<&str> = reminders.iter().map(|&index| id(index)).collect();
    let mut folder_sections: HashMap<&str, Vec<NavigatorSection>> = HashMap::new();
    for &path in &order {
        let mut sections = Vec::new();
        for folder in folders.get(path).into_iter().flat_map(|list| list.iter()) {
            let members: Vec<usize> = folder
                .session_ids
                .iter()
                .filter_map(|member| by_id.get(member.as_str()).copied())
                .filter(|&index| cwd(index) == path && !placed.contains(id(index)))
                .collect();
            placed.extend(members.iter().map(|&index| id(index)));
            let mut section = NavigatorSection::new(
                SectionKind::Folder,
                format!("folder:{path}:{}", folder.id),
                folder.name.clone(),
            )
            .with_rows(members);
            section.project = Some(path.to_owned());
            section.folder_id = Some(folder.id.clone());
            sections.push(section);
        }
        sections.retain(|section| !section.rows.is_empty());
        folder_sections.insert(path, sections);
    }
    let pinned: Vec<usize> = scoped
        .iter()
        .copied()
        .filter(|&index| all_rows[index].pinned && !placed.contains(id(index)))
        .collect();
    placed.extend(pinned.iter().map(|&index| id(index)));
    let rest: Vec<usize> = scoped
        .iter()
        .copied()
        .filter(|&index| !placed.contains(id(index)))
        .collect();

    let head = [
        NavigatorSection::new(SectionKind::Reminders, "reminders", "Reminders")
            .with_rows(reminders),
        NavigatorSection::new(SectionKind::Pinned, PINNED_SECTION, "Pinned").with_rows(pinned),
    ];
    let mut folder_sections_of = |path: &str| folder_sections.remove(path).unwrap_or_default();
    let sections: Vec<NavigatorSection> = if sort == SessionSort::Priority {
        let folders: Vec<NavigatorSection> = order
            .iter()
            .flat_map(|path| folder_sections_of(path))
            .collect();
        let list = NavigatorSection::new(SectionKind::Flat, "priority", "").with_rows(rest);
        head.into_iter().chain(folders).chain([list]).collect()
    } else if let Some(selected) = selected {
        let flat = NavigatorSection::new(SectionKind::Flat, "flat", project_name(selected))
            .with_rows(rest);
        head.into_iter()
            .chain(folder_sections_of(selected))
            .chain([flat])
            .collect()
    } else {
        let grouped: HashSet<&str> = order.iter().copied().collect();
        let unlisted = NavigatorSection::new(SectionKind::Flat, "unlisted", "").with_rows(
            rest.iter()
                .copied()
                .filter(|&index| !grouped.contains(cwd(index)))
                .collect(),
        );
        let mut sections: Vec<NavigatorSection> = head
            .into_iter()
            .filter(|section| !section.rows.is_empty())
            .collect();
        for &path in &order {
            let own = folder_sections_of(path);
            let mut group = NavigatorSection::new(
                SectionKind::Project,
                format!("project:{path}"),
                project_name(path),
            )
            .with_rows(
                rest.iter()
                    .copied()
                    .filter(|&index| cwd(index) == path)
                    .collect(),
            );
            group.project = Some(path.to_owned());
            let loading = input.loading.iter().any(|entry| path_key(entry) == path);
            if !group.rows.is_empty() || !own.is_empty() || loading {
                sections.push(group);
                sections.extend(own);
            }
        }
        if !unlisted.rows.is_empty() {
            sections.push(unlisted);
        }
        return sections;
    };
    sections
        .into_iter()
        .filter(|section| !section.rows.is_empty())
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavigatorCounts {
    pub needs: usize,
    pub working: usize,
    pub idle: usize,
}

impl NavigatorCounts {
    pub fn get(&self, bucket: StatusBucket) -> usize {
        match bucket {
            StatusBucket::Needs => self.needs,
            StatusBucket::Working => self.working,
            StatusBucket::Idle => self.idle,
        }
    }
}

pub fn navigator_counts(
    rows: &[NavigatorRow],
    priorities: &HashMap<String, u8>,
    sessions: &[&HostSessionSummary],
) -> NavigatorCounts {
    let mut counts = NavigatorCounts::default();
    let every = (0..rows.len()).collect::<Vec<_>>();
    for index in listed_roots(rows, &every, sessions) {
        let row = &rows[index];
        let count = match bucket_of(priorities.get(&row.summary.id).copied()) {
            StatusBucket::Needs => &mut counts.needs,
            StatusBucket::Working => &mut counts.working,
            StatusBucket::Idle => &mut counts.idle,
        };
        *count += 1;
    }
    counts
}

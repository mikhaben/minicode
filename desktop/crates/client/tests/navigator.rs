use std::collections::HashMap;

use minicode_app_client::rules::navigator::{
    NavigatorBucket, NavigatorCounts, NavigatorInput, NavigatorRow, NavigatorSection,
    PriorityFacts, SectionKind, SessionFolder, SessionSort, StatusBucket, build_navigator_sections,
    navigator_counts, session_priority,
};
use minicode_app_client::rules::session_list::SESSION_PRIORITY;
use minicode_protocol::sessions::HostSessionSummary;
use serde_json::json;

const A: &str = "/work/alpha";
const B: &str = "/work/beta";

fn summary(id: &str, cwd: &str, parent: Option<&str>) -> HostSessionSummary {
    serde_json::from_value(json!({
        "id": id, "projectId": "p1", "revision": 1, "status": "idle", "createdAt": 0, "updatedAt": 0,
        "title": id, "harness": "codex", "cwd": cwd, "model": "", "runtimeMode": "supervised",
        "parentSessionId": parent,
    }))
    .expect("a valid summary")
}

fn folder(id: &str, members: &[&str]) -> SessionFolder {
    SessionFolder {
        id: id.into(),
        name: id.into(),
        session_ids: members.iter().map(|member| (*member).into()).collect(),
    }
}

struct Fixture {
    summaries: Vec<HostSessionSummary>,
    pinned: Vec<bool>,
    priorities: HashMap<String, u8>,
    folders: HashMap<String, Vec<SessionFolder>>,
    reminders: Vec<String>,
    projects: Vec<String>,
    loading: Vec<String>,
}

impl Fixture {
    fn new(rows: &[(&str, &str, bool, u8)]) -> Self {
        Self {
            summaries: rows
                .iter()
                .map(|(id, cwd, ..)| summary(id, cwd, None))
                .collect(),
            pinned: rows.iter().map(|(_, _, pinned, _)| *pinned).collect(),
            priorities: rows
                .iter()
                .map(|(id, _, _, priority)| ((*id).to_owned(), *priority))
                .collect(),
            folders: HashMap::from([
                (A.to_owned(), vec![folder("fa", &["a-folder-working"])]),
                (B.to_owned(), vec![folder("fb", &["b-folder-idle"])]),
            ]),
            reminders: Vec::new(),
            projects: vec![A.to_owned(), B.to_owned()],
            loading: Vec::new(),
        }
    }

    fn standard() -> Self {
        let p = SESSION_PRIORITY;
        Self::new(&[
            ("a-pin-needs", A, true, p.needs),
            ("a-needs", A, false, p.needs),
            ("b-done", B, false, p.idle),
            ("a-folder-working", A, false, p.working),
            ("b-folder-idle", B, false, p.idle),
            ("a-idle", A, false, p.idle),
            ("b-idle", B, false, p.idle),
        ])
    }

    fn rows(&self) -> Vec<NavigatorRow<'_>> {
        self.summaries
            .iter()
            .zip(&self.pinned)
            .map(|(summary, pinned)| NavigatorRow {
                summary,
                pinned: *pinned,
            })
            .collect()
    }

    fn without(mut self, id: &str) -> Self {
        let index = self
            .summaries
            .iter()
            .position(|row| row.id == id)
            .expect("a row");
        self.summaries.remove(index);
        self.pinned.remove(index);
        self
    }

    fn sections(
        &self,
        sort: SessionSort,
        project: Option<&str>,
        bucket: NavigatorBucket,
    ) -> Vec<NavigatorSection> {
        let rows = self.rows();
        let tree: Vec<&HostSessionSummary> = self.summaries.iter().collect();
        build_navigator_sections(&NavigatorInput {
            rows: &rows,
            sessions: &tree,
            priorities: &self.priorities,
            sort,
            project,
            bucket,
            folders_by_project: &self.folders,
            reminder_ids: &self.reminders,
            projects: &self.projects,
            loading: &self.loading,
        })
    }

    fn shape(&self, sections: &[NavigatorSection]) -> Vec<(String, Vec<String>)> {
        sections
            .iter()
            .map(|section| {
                let ids = section
                    .rows
                    .iter()
                    .map(|&index| self.summaries[index].id.clone())
                    .collect();
                (section.key.clone(), ids)
            })
            .collect()
    }
}

fn shape(entries: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
    entries
        .iter()
        .map(|(key, ids)| {
            (
                (*key).to_owned(),
                ids.iter().map(|id| (*id).to_owned()).collect(),
            )
        })
        .collect()
}

const ALL: NavigatorBucket = NavigatorBucket::All;
const FA: &str = "folder:/work/alpha:fa";
const FB: &str = "folder:/work/beta:fb";

#[test]
fn by_priority_lists_one_flat_list_in_order_without_folder_rows() {
    let fixture = Fixture::standard();
    let sections = fixture.sections(SessionSort::Priority, None, ALL);
    assert_eq!(
        fixture.shape(&sections),
        shape(&[
            ("pinned", &["a-pin-needs"]),
            (FA, &["a-folder-working"]),
            (FB, &["b-folder-idle"]),
            ("priority", &["a-needs", "b-done", "a-idle", "b-idle"]),
        ])
    );
}

#[test]
fn a_bucket_lists_every_row_of_its_status_flat_pinned_and_foldered_included() {
    let fixture = Fixture::standard();
    let needs = fixture.sections(
        SessionSort::Priority,
        None,
        NavigatorBucket::Status(StatusBucket::Needs),
    );
    assert_eq!(
        fixture.shape(&needs),
        shape(&[("bucket:needs", &["a-pin-needs", "a-needs"])])
    );
    assert_eq!(needs[0].title, "Needs you");
    let idle = fixture.sections(
        SessionSort::Priority,
        None,
        NavigatorBucket::Status(StatusBucket::Idle),
    );
    assert_eq!(
        fixture.shape(&idle),
        shape(&[(
            "bucket:idle",
            &["b-done", "b-folder-idle", "a-idle", "b-idle"]
        )])
    );
}

#[test]
fn each_projects_folders_sit_inside_its_group_before_its_own_rows() {
    let fixture = Fixture::standard();
    let sections = fixture.sections(SessionSort::Project, None, ALL);
    assert_eq!(
        fixture.shape(&sections),
        shape(&[
            ("pinned", &["a-pin-needs"]),
            ("project:/work/alpha", &["a-needs", "a-idle"]),
            (FA, &["a-folder-working"]),
            ("project:/work/beta", &["b-done", "b-idle"]),
            (FB, &["b-folder-idle"]),
        ])
    );
    let folder_projects: Vec<_> = sections
        .iter()
        .filter(|section| section.kind == SectionKind::Folder)
        .map(|section| section.project.as_deref())
        .collect();
    assert_eq!(folder_projects, [Some(A), Some(B)]);
    assert_eq!(sections[1].title, "alpha");
}

#[test]
fn a_folder_with_no_visible_rows_is_hidden() {
    let fixture = Fixture::standard().without("a-folder-working");
    let keys = |sections: Vec<NavigatorSection>| -> Vec<String> {
        sections.into_iter().map(|section| section.key).collect()
    };
    assert!(!keys(fixture.sections(SessionSort::Priority, None, ALL)).contains(&FA.to_owned()));
    assert_eq!(
        keys(fixture.sections(SessionSort::Project, Some(A), ALL)),
        ["pinned", "flat"]
    );
}

#[test]
fn one_project_lists_its_sessions_and_a_gone_project_lists_every_project() {
    let fixture = Fixture::standard();
    let beta = fixture.sections(SessionSort::Project, Some("/work/beta/"), ALL);
    assert_eq!(
        fixture.shape(&beta),
        shape(&[(FB, &["b-folder-idle"]), ("flat", &["b-done", "b-idle"])])
    );
    assert_eq!(beta[1].title, "beta");
    assert_eq!(
        fixture.sections(SessionSort::Project, Some("/work/removed"), ALL),
        fixture.sections(SessionSort::Project, None, ALL)
    );
}

#[test]
fn equal_folder_ids_on_two_projects_stay_two_sections() {
    let mut fixture = Fixture::standard();
    fixture.folders = HashMap::from([
        (A.to_owned(), vec![folder("same", &["a-folder-working"])]),
        (B.to_owned(), vec![folder("same", &["b-folder-idle"])]),
    ]);
    let keys: Vec<String> = fixture
        .sections(SessionSort::Priority, None, ALL)
        .into_iter()
        .filter(|section| section.kind == SectionKind::Folder)
        .map(|section| section.key)
        .collect();
    assert_eq!(keys.len(), 2);
    assert_ne!(keys[0], keys[1]);
}

#[test]
fn an_empty_project_keeps_its_header_only_while_its_lists_load() {
    let mut fixture = Fixture::standard();
    let empty = "remote://studio/work/new";
    fixture.projects.push(empty.to_owned());
    let keys = |fixture: &Fixture| {
        fixture
            .sections(SessionSort::Project, None, ALL)
            .into_iter()
            .map(|section| (section.key, section.rows.len()))
            .collect::<Vec<_>>()
    };
    assert!(
        !keys(&fixture)
            .iter()
            .any(|(key, _)| key == &format!("project:{empty}"))
    );
    fixture.loading.push(empty.to_owned());
    let loading = keys(&fixture);
    assert_eq!(
        loading.last(),
        Some(&(format!("project:{empty}"), 0)),
        "{loading:?}"
    );
    let priority = fixture.sections(SessionSort::Priority, None, ALL);
    assert!(
        !priority
            .iter()
            .any(|section| section.key == format!("project:{empty}"))
    );
}

#[test]
fn only_the_users_projects_head_groups_and_other_rows_come_last_without_a_header() {
    let mut fixture = Fixture::standard();
    let work = "/tmp/agent-work";
    let other = "remote://m2/tmp/agent-work";
    for (id, cwd, priority) in [
        ("hidden-root", work, SESSION_PRIORITY.needs),
        ("hidden-remote", other, SESSION_PRIORITY.idle),
    ] {
        fixture.summaries.push(summary(id, cwd, None));
        fixture.pinned.push(false);
        fixture.priorities.insert(id.to_owned(), priority);
    }
    let sections = fixture.sections(SessionSort::Project, None, ALL);
    assert_eq!(
        fixture.shape(&sections),
        shape(&[
            ("pinned", &["a-pin-needs"]),
            ("project:/work/alpha", &["a-needs", "a-idle"]),
            (FA, &["a-folder-working"]),
            ("project:/work/beta", &["b-done", "b-idle"]),
            (FB, &["b-folder-idle"]),
            ("unlisted", &["hidden-root", "hidden-remote"]),
        ])
    );
    let last = sections.last().expect("a section");
    assert_eq!((last.kind, last.title.as_str()), (SectionKind::Flat, ""));
    assert!(
        !sections.iter().any(
            |section| section.project.as_deref() == Some(work) || section.title == "agent-work"
        )
    );
    let priority = fixture.sections(SessionSort::Priority, None, ALL);
    let tail = fixture.shape(&priority).pop().expect("a section").1;
    assert!(tail.contains(&"hidden-root".to_owned()));
    let alpha = fixture.sections(SessionSort::Project, Some(A), ALL);
    assert!(!alpha.iter().any(|section| section.key == "unlisted"));
}

#[test]
fn reminders_lead_and_leave_folders_pinned_and_the_priority_list() {
    let mut fixture = Fixture::standard();
    fixture.reminders = ["b-idle", "a-folder-working", "a-pin-needs", "b-idle"]
        .map(String::from)
        .to_vec();
    let sections = fixture.sections(SessionSort::Priority, None, ALL);
    assert_eq!(
        fixture.shape(&sections),
        shape(&[
            ("reminders", &["b-idle", "a-folder-working", "a-pin-needs"]),
            (FB, &["b-folder-idle"]),
            ("priority", &["a-needs", "b-done", "a-idle"]),
        ])
    );
}

fn agents() -> (Vec<HostSessionSummary>, HashMap<String, u8>) {
    let listed = vec![
        summary("parent", A, None),
        summary("agent", B, Some("parent")),
        summary("orphan", B, Some("deleted")),
        summary("detached", B, None),
    ];
    let working = listed
        .iter()
        .map(|row| (row.id.clone(), SESSION_PRIORITY.working))
        .collect();
    (listed, working)
}

fn listed_ids(fixture: &Fixture, sections: &[NavigatorSection]) -> Vec<String> {
    fixture
        .shape(sections)
        .into_iter()
        .flat_map(|(_, ids)| ids)
        .collect()
}

fn agent_fixture() -> Fixture {
    let (summaries, priorities) = agents();
    Fixture {
        pinned: vec![false; summaries.len()],
        summaries,
        priorities,
        folders: HashMap::new(),
        reminders: Vec::new(),
        projects: vec![A.to_owned(), B.to_owned()],
        loading: Vec::new(),
    }
}

#[test]
fn an_agent_whose_parent_is_listed_counts_only_in_its_parent_by_priority() {
    let fixture = agent_fixture();
    for bucket in [ALL, NavigatorBucket::Status(StatusBucket::Working)] {
        let sections = fixture.sections(SessionSort::Priority, None, bucket);
        assert_eq!(
            listed_ids(&fixture, &sections),
            ["parent", "orphan", "detached"],
            "{bucket:?}"
        );
    }
    let rows = fixture.rows();
    let tree: Vec<&HostSessionSummary> = fixture.summaries.iter().collect();
    assert_eq!(
        navigator_counts(&rows, &fixture.priorities, &tree).working,
        3
    );
}

#[test]
fn an_agent_counts_in_its_listed_ancestor_through_one_the_list_leaves_out() {
    let parent = summary("parent", A, None);
    let middle = summary("middle", A, Some("parent"));
    let below = summary("below", B, Some("middle"));
    let priorities: HashMap<String, u8> = ["parent", "middle", "below"]
        .map(|id| (id.to_owned(), SESSION_PRIORITY.working))
        .into();
    let rows = [
        NavigatorRow {
            summary: &parent,
            pinned: false,
        },
        NavigatorRow {
            summary: &below,
            pinned: false,
        },
    ];
    let tree = [&parent, &middle, &below];
    let folders = HashMap::new();
    let projects = [A.to_owned(), B.to_owned()];
    let sections = build_navigator_sections(&NavigatorInput {
        rows: &rows,
        sessions: &tree,
        priorities: &priorities,
        sort: SessionSort::Priority,
        project: None,
        bucket: NavigatorBucket::Status(StatusBucket::Working),
        folders_by_project: &folders,
        reminder_ids: &[],
        projects: &projects,
        loading: &[],
    });
    let ids: Vec<&str> = sections
        .iter()
        .flat_map(|section| {
            section
                .rows
                .iter()
                .map(|&index| rows[index].summary.id.as_str())
        })
        .collect();
    assert_eq!(ids, ["parent"]);
    assert_eq!(navigator_counts(&rows, &priorities, &tree).working, 1);
}

#[test]
fn project_sort_hides_an_agent_whose_parent_is_listed() {
    let fixture = agent_fixture();
    let sections = fixture.sections(SessionSort::Project, None, ALL);
    assert_eq!(
        listed_ids(&fixture, &sections),
        ["parent", "orphan", "detached"]
    );
}

#[test]
fn rows_are_counted_per_status_bucket() {
    let fixture = Fixture::standard();
    let rows = fixture.rows();
    let tree: Vec<&HostSessionSummary> = fixture.summaries.iter().collect();
    assert_eq!(
        navigator_counts(&rows, &fixture.priorities, &tree),
        NavigatorCounts {
            needs: 2,
            working: 1,
            idle: 4
        }
    );
}

#[test]
fn a_row_without_a_priority_counts_as_idle() {
    let mut fixture = Fixture::standard();
    fixture.priorities.clear();
    let rows = fixture.rows();
    let tree: Vec<&HostSessionSummary> = fixture.summaries.iter().collect();
    assert_eq!(
        navigator_counts(&rows, &fixture.priorities, &tree).get(StatusBucket::Idle),
        7
    );
}

#[test]
fn the_desktop_priority_puts_approval_then_work_then_a_failure_with_approval() {
    let mut failed = summary("s", A, None);
    failed.latest_turn = serde_json::from_value(json!({ "runId": "r", "state": "failed" })).ok();
    let settled = summary("s", A, None);
    let facts = |needs_approval, busy, done| PriorityFacts {
        needs_approval,
        busy,
        done,
    };
    assert_eq!(
        session_priority(&settled, facts(true, true, true)),
        SESSION_PRIORITY.needs
    );
    assert_eq!(
        session_priority(&settled, facts(false, true, true)),
        SESSION_PRIORITY.working
    );
    assert_eq!(
        session_priority(&failed, facts(false, false, true)),
        SESSION_PRIORITY.needs
    );
    assert_eq!(
        session_priority(&settled, facts(false, false, true)),
        SESSION_PRIORITY.idle
    );
    assert_eq!(
        session_priority(&failed, facts(false, false, false)),
        SESSION_PRIORITY.idle
    );
}

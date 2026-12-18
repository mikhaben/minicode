use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use jiff::tz::TimeZone;
use minicode_app_client::rules::accounts::format_usage_limit_reset_at;
use minicode_app_client::rules::appearance::{folder_accent, resolve_project_appearance};
use minicode_app_client::rules::labels::session_display_title;
use minicode_app_client::rules::navigator::{
    NavigatorBucket, NavigatorCounts, NavigatorInput, NavigatorRow, PriorityFacts, SectionKind,
    SessionFolder, SessionSort, build_navigator_sections, navigator_counts, session_priority,
};
use minicode_app_client::rules::paths::path_key;
use minicode_app_client::rules::session_filters::{
    SessionSidebarFilters, StatusSets, keeps_archive, time_filter_start,
};
use minicode_app_client::rules::session_list::{
    ActivityEntry, RowIndicatorKind, RowLabel, SESSION_PRIORITY, SessionRowStatus, WorkingKeys,
    flat_list_roots, hold_working_places, is_session_busy, is_session_working, is_unseen,
    order_sessions_by_activity, session_activity_at, session_row_indicator, session_row_label,
    waits_for_answer,
};
use minicode_app_client::rules::time::{ClockFormat, DateText, format_relative};
use minicode_connection::minicode_protocol::sessions::HostSessionSummary;
use minicode_platform::date::system_clock;

use crate::rail::{self, Card, Section};
use crate::scope::MachineScope;
use crate::sessions::{Project, SessionList};

mod agent_status;
mod folder_order;
pub mod limits;
pub mod repositories;
#[cfg(test)]
mod repositories_tests;
pub use agent_status::{PreparedListing, prepare_live};
use agent_status::{RowFacts, facts_by_id, machine_facts, priorities_for};
pub use limits::{LiveLimit, row_limit};

pub type Priorities = HashMap<String, u8>;

pub struct Clock {
    pub tz: TimeZone,
    pub text: Rc<dyn DateText>,
    pub format: ClockFormat,
}

impl Clock {
    pub fn system() -> Clock {
        Clock::preferred("system")
    }

    pub fn preferred(clock: &str) -> Clock {
        Clock {
            tz: TimeZone::system(),
            text: system_dates(),
            format: clock_format(clock),
        }
    }
}

pub fn clock_format(clock: &str) -> ClockFormat {
    match clock {
        "12h" => ClockFormat::TwelveHour,
        "24h" => ClockFormat::TwentyFourHour,
        _ => system_clock(),
    }
}

pub use minicode_ui::dates::system_dates;

pub struct Listing {
    pub sections: Vec<Section>,
    pub order: HashMap<String, usize>,
    pub priorities: Priorities,
    pub counts: NavigatorCounts,
    pub working: WorkingKeys,
}

fn limit_row_label(title: &str, agents: u32, pinned: bool, draft: bool) -> String {
    let agents = (agents > 0).then(|| {
        let plural = if agents == 1 { "" } else { "s" };
        format!("{agents} working subagent{plural}")
    });
    let details: Vec<String> = [
        Some("Limit reached".to_owned()),
        agents,
        pinned.then(|| "Pinned".to_owned()),
        draft.then(|| "Draft".to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!("{title}, {}", details.join(", "))
}

fn works_on(
    session: &HostSessionSummary,
    status: SessionRowStatus,
    agents: u32,
) -> Option<RowIndicatorKind> {
    if status != SessionRowStatus::Needs || session.needs_input || session.open_ask.is_none() {
        None
    } else if agents > 0 || is_session_working(session) || session.sending {
        Some(RowIndicatorKind::Working)
    } else {
        is_session_busy(session, false).then_some(RowIndicatorKind::Background)
    }
}

fn card(
    row: &NavigatorRow,
    order_at: i64,
    facts: RowFacts,
    active: bool,
    live_limit: Option<LiveLimit>,
    now: i64,
    clock: &Clock,
) -> Card {
    let session = row.summary;
    let limit = row_limit(session, facts.status, live_limit);
    let limited = limit.is_some();
    let scheduled_resume = limit.and_then(|limit| limit.resumes_at).map(|at| {
        format_usage_limit_reset_at(at, now, clock.format, &clock.tz, clock.text.as_ref())
    });
    let usage_limited = limited && scheduled_resume.is_none();
    let status = match facts.status {
        SessionRowStatus::Unseen if limited || !facts.priority.done => SessionRowStatus::Idle,
        status => status,
    };
    let agents = facts.agents;
    let title = session_display_title(&session.title, &session.harness);
    let label = if usage_limited {
        limit_row_label(title, agents, row.pinned, session.draft)
    } else {
        session_row_label(RowLabel {
            title,
            status,
            scheduled_resume: scheduled_resume.as_deref(),
            question: waits_for_answer(session),
            agents,
            pinned: row.pinned,
            draft: session.draft,
        })
    };
    Card {
        id: session.id.clone(),
        title: title.to_owned(),
        label,
        time: format_relative(session.updated_at, now, &clock.tz, clock.text.as_ref()),
        scheduled_resume,
        usage_limited,
        updated_at: session.updated_at,
        activity_at: session_activity_at(session),
        order_at,
        pinned: row.pinned,
        archived: session.archived,
        indicator: session_row_indicator(status, agents, session.draft),
        works_on: works_on(session, status, agents),
        agents,
        needs_approval: facts.priority.needs_approval,
        done: facts.priority.done && !limited,
        linked: session.linked_work_item.clone(),
        branch: session.branch.clone().filter(|branch| !branch.is_empty()),
        automation: session.automation_id.is_some(),
        draft: session.draft,
        cwd: session.cwd.clone(),
        unread_at: (!active
            && session.updated_at > session.seen_at.unwrap_or(0)
            && matches!(
                status,
                SessionRowStatus::Unseen | SessionRowStatus::Needs | SessionRowStatus::Failed
            ))
        .then_some(session.updated_at),
    }
}

pub(crate) fn order_key(id: &str) -> String {
    let (env, raw) = crate::scope::unscoped(id);
    let env = env.as_deref().unwrap_or("");
    let simple = |text: &str| {
        text.bytes()
            .all(|byte| byte >= 0x20 && byte != b'"' && byte != b'\\')
    };
    if simple(env) && simple(&raw) {
        let mut out = String::with_capacity(env.len() + raw.len() + 7);
        out.push_str("[\"");
        out.push_str(env);
        out.push_str("\",\"");
        out.push_str(&raw);
        out.push_str("\"]");
        out
    } else {
        serde_json::to_string(&(env, raw)).unwrap_or_else(|_| id.to_owned())
    }
}

pub(crate) fn project_mark(project: &Project) -> rail::ProjectMark {
    resolve_project_appearance(&project.cwd, project.look.fields()).mark
}

pub fn live_priorities(list: &SessionList, active: Option<&str>) -> Priorities {
    prepare_live(list, active).live
}

#[derive(Clone, Copy)]
pub struct Narrowing<'a> {
    pub filters: &'a SessionSidebarFilters,
    pub sort: SessionSort,
}

pub struct View<'a> {
    pub bucket: NavigatorBucket,
    pub narrow: Narrowing<'a>,
    pub project: Option<&'a str>,
    pub project_order: &'a [String],
    pub loading: &'a [String],
    pub machine: &'a MachineScope,
    pub active: Option<&'a str>,
    pub held: &'a Priorities,
    pub working: &'a WorkingKeys,
    pub live_limits: &'a HashMap<String, LiveLimit>,
    pub now: i64,
    pub clock: &'a Clock,
}

pub fn listing(list: &SessionList, view: View) -> Listing {
    listing_with(list, view, None, None)
}

pub fn listing_prepared<'a>(
    list: &'a SessionList,
    view: View,
    prepared: PreparedListing<'a>,
    pressed_working: Option<&WorkingKeys>,
) -> Listing {
    listing_with(list, view, Some(prepared), pressed_working)
}

fn listing_with<'a>(
    list: &'a SessionList,
    view: View,
    prepared: Option<PreparedListing<'a>>,
    pressed_working: Option<&WorkingKeys>,
) -> Listing {
    let View {
        bucket,
        narrow,
        project,
        project_order,
        loading,
        machine,
        active,
        held,
        working,
        live_limits,
        now,
        clock,
    } = view;
    let (listed, facts_vec, cached_roots) = match prepared {
        Some(prepared) if *machine == MachineScope::All => {
            (prepared.listed, prepared.facts, Some(prepared.roots))
        }
        prepared => {
            let (listed, facts) = machine_facts(list, machine, active, prepared.as_ref());
            (listed, facts, None)
        }
    };
    let tree: Vec<&HostSessionSummary> = listed.iter().map(Cow::as_ref).collect();
    let facts = facts_by_id(&listed, &facts_vec);
    let marked = |needed: bool, keep: fn(&PriorityFacts) -> bool| {
        if !needed {
            return HashSet::new();
        }
        facts
            .iter()
            .filter(|(_, facts)| keep(&facts.priority))
            .map(|(id, _)| (*id).to_owned())
            .collect::<HashSet<_>>()
    };
    let status = narrow.filters.status;
    let (busy, approval, done) = (
        marked(status.working, |facts| facts.busy),
        marked(status.needs_approval, |facts| facts.needs_approval),
        marked(status.done, |facts| facts.done),
    );
    let sets = StatusSets {
        busy: &busy,
        approval: &approval,
        done: &done,
    };
    let start = time_filter_start(narrow.filters.time, now, &clock.tz);
    let shown: Vec<&HostSessionSummary> = match cached_roots {
        Some(roots) => roots
            .into_iter()
            .map(|index| tree[index])
            .filter(|session| narrow.filters.keeps(session, start, &sets))
            .collect(),
        None => flat_list_roots(&tree, &tree, |session| *session)
            .into_iter()
            .copied()
            .filter(|session| narrow.filters.keeps(session, start, &sets))
            .collect(),
    };
    let live = priorities_for(&shown, &facts);
    let priorities = live
        .into_iter()
        .map(|(id, priority)| {
            let shown = held.get(&id).copied().unwrap_or(priority);
            if shown == SESSION_PRIORITY.idle
                && priority == SESSION_PRIORITY.working
                && list.local_sends.contains_key(&id)
            {
                return (id, priority);
            }
            (id, shown)
        })
        .collect::<HashMap<_, _>>();
    let keys = shown
        .iter()
        .map(|session| order_key(&session.id))
        .collect::<Vec<_>>();
    let mut entries = shown
        .iter()
        .zip(&keys)
        .map(|(session, key)| ActivityEntry {
            key,
            pinned: list.is_pinned(&session.id),
            activity_at: session_activity_at(session),
            user_input_at: session
                .latest_turn
                .as_ref()
                .and_then(|turn| turn.last_user_input_at),
            priority: priorities[&session.id],
            waiting: priorities[&session.id] == SESSION_PRIORITY.idle
                && row_limit(
                    session,
                    facts[session.id.as_str()].status,
                    live_limits.get(&session.id).copied(),
                )
                .is_some_and(|limit| limit.waits(now)),
        })
        .collect::<Vec<_>>();
    let working = hold_working_places(&mut entries, working);
    if pressed_working.is_some() || !list.local_sends.is_empty() {
        for (entry, session) in entries.iter_mut().zip(&shown) {
            if entry.priority == SESSION_PRIORITY.working {
                if let Some(&at) = pressed_working.and_then(|ranks| ranks.get(entry.key)) {
                    entry.activity_at = at;
                } else if let Some(&at) = list.local_sends.get(&session.id) {
                    entry.activity_at = entry.activity_at.max(at);
                }
            }
        }
    }
    let order = order_sessions_by_activity(&entries);
    let rows = order
        .iter()
        .map(|&index| NavigatorRow {
            summary: shown[index],
            pinned: entries[index].pinned,
        })
        .collect::<Vec<_>>();
    let mut projects_by_key: HashMap<&str, &Project> =
        HashMap::with_capacity(list.projects().len());
    for owner in list.projects() {
        projects_by_key.entry(path_key(&owner.cwd)).or_insert(owner);
    }
    let folders_by_project = list
        .projects()
        .iter()
        .map(|project| {
            let folders = project
                .folders
                .iter()
                .map(|folder| SessionFolder {
                    id: folder.id.clone(),
                    name: folder.name.clone(),
                    session_ids: folder.session_ids.clone(),
                })
                .collect();
            (project.cwd.clone(), folders)
        })
        .collect::<HashMap<_, _>>();
    let order_rank: HashMap<&str, usize> = project_order
        .iter()
        .enumerate()
        .map(|(index, saved)| (path_key(saved), index))
        .collect();
    let mut projects = list
        .projects()
        .iter()
        .filter(|project| project.listed && machine.shows(project.env.as_deref()))
        .map(|project| project.cwd.clone())
        .collect::<Vec<_>>();
    projects.sort_by_key(|path| {
        order_rank
            .get(path_key(path))
            .copied()
            .unwrap_or(usize::MAX)
    });
    let navigator = build_navigator_sections(&NavigatorInput {
        rows: &rows,
        sessions: &tree,
        priorities: &priorities,
        sort: narrow.sort,
        project,
        bucket,
        folders_by_project: &folders_by_project,
        reminder_ids: list.reminders(),
        projects: &projects,
        loading,
    });
    let counted = rows.clone();
    let collapsed = |project: &str, folder_id: &str| {
        list.projects()
            .iter()
            .filter(|owner| path_key(&owner.cwd) == project)
            .flat_map(|owner| &owner.folders)
            .any(|folder| folder.id == folder_id && folder.collapsed)
    };
    let sections = navigator
        .into_iter()
        .map(|mut section| {
            folder_order::arrange(&mut section, narrow.sort, |index| entries[order[index]]);
            let owner = section
                .project
                .as_deref()
                .and_then(|path| projects_by_key.get(path).copied());
            let kind = match (section.kind, &section.project, &section.folder_id) {
                (SectionKind::Reminders, ..) => rail::SectionKind::Reminders,
                (SectionKind::Pinned, ..) => rail::SectionKind::Pinned,
                (SectionKind::Project, Some(project), _) => rail::SectionKind::Project {
                    project: project.clone(),
                    mark: owner.map(project_mark),
                },
                (SectionKind::Folder, Some(project), Some(folder_id)) => {
                    let folder = owner.and_then(|owner| {
                        owner.folders.iter().find(|folder| &folder.id == folder_id)
                    });
                    rail::SectionKind::Folder {
                        project: project.clone(),
                        folder_id: folder_id.clone(),
                        collapsed: collapsed(project, folder_id),
                        mark: owner.map(project_mark),
                        tint: folder.and_then(|folder| {
                            folder_accent(
                                folder.color_index.map(i64::from),
                                folder.custom_color.as_deref(),
                            )
                        }),
                    }
                }
                _ => rail::SectionKind::Flat,
            };
            let cards = section
                .rows
                .iter()
                .map(|&index| {
                    let row = &rows[index];
                    let mut card = card(
                        row,
                        entries[order[index]].activity_at,
                        facts[row.summary.id.as_str()],
                        active == Some(row.summary.id.as_str()),
                        live_limits.get(&row.summary.id).copied(),
                        now,
                        clock,
                    );
                    if priorities[&card.id] == SESSION_PRIORITY.working
                        && let Some(&at) = list.local_sends.get(&card.id)
                    {
                        card.activity_at = card.activity_at.max(at);
                    }
                    card
                })
                .collect();
            Section {
                kind,
                key: section.key,
                title: owner
                    .filter(|_| section.kind == SectionKind::Project)
                    .map_or(section.title, |owner| {
                        resolve_project_appearance(&owner.cwd, owner.look.fields()).label
                    }),
                cards,
            }
        })
        .collect();
    Listing {
        sections,
        order: rows
            .iter()
            .enumerate()
            .map(|(index, row)| (row.summary.id.clone(), index))
            .collect(),
        counts: navigator_counts(&counted, &priorities, &tree),
        priorities,
        working,
    }
}

#[cfg(test)]
mod tests {
    mod roots;
    mod status_tests;
    use minicode_app_client::rules::navigator::StatusBucket;
    use minicode_connection::minicode_protocol::history::FoldersState;
    use minicode_connection::minicode_protocol::organization::PinsView;
    use serde_json::{Value, json};

    use super::*;
    use minicode_app_client::rules::appearance::{Paint, project_mascot};
    use minicode_connection::minicode_protocol::HarnessId;
    use minicode_platform::date::SystemDateText;

    use crate::sessions::{ProjectLook, ProjectRef};

    fn shown_at(
        list: &SessionList,
        bucket: NavigatorBucket,
        active: Option<&str>,
        now: i64,
    ) -> Listing {
        let filters = SessionSidebarFilters::default();
        narrowed(list, bucket, active, now, plain(&filters))
    }

    fn plain(filters: &SessionSidebarFilters) -> Narrowing<'_> {
        Narrowing {
            filters,
            sort: SessionSort::Priority,
        }
    }

    fn narrowed(
        list: &SessionList,
        bucket: NavigatorBucket,
        active: Option<&str>,
        now: i64,
        narrow: Narrowing,
    ) -> Listing {
        let clock = Clock {
            tz: TimeZone::UTC,
            text: Rc::new(SystemDateText::new(Some("en-US"))),
            format: ClockFormat::TwelveHour,
        };
        listing(
            list,
            View {
                bucket,
                narrow,
                project: None,
                project_order: &[],
                loading: &[],
                machine: &MachineScope::All,
                active,
                held: &Priorities::new(),
                working: &Default::default(),
                live_limits: &HashMap::new(),
                now,
                clock: &clock,
            },
        )
    }

    fn summary(id: &str, updated_at: i64, extra: Value) -> Value {
        let mut summary = json!({
            "id": id, "projectId": "p", "revision": 1, "status": "idle", "createdAt": updated_at,
            "updatedAt": updated_at, "title": id, "harness": "claude", "cwd": "/work/p",
            "model": "", "runtimeMode": "supervised"
        });
        summary
            .as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("extra").clone());
        summary
    }

    fn finished(id: &str, updated_at: i64) -> Value {
        summary(
            id,
            updated_at,
            json!({ "latestTurn": { "runId": format!("{id}-run"), "state": "settled" } }),
        )
    }

    fn world(
        sessions: Vec<Value>,
        folder: &[&str],
        pins: &[&str],
        reminders: &[&str],
    ) -> SessionList {
        let mut list = SessionList::new(vec![ProjectRef {
            id: "p".into(),
            cwd: "/work/p".into(),
            listed: true,
            look: ProjectLook {
                mascot: Some("frog".into()),
                identity: Some(
                    minicode_connection::minicode_protocol::sessions::ProjectIdentity::Mascot,
                ),
                color_index: Some(2),
                ..ProjectLook::default()
            },
        }]);
        list.apply_snapshot(
            "p",
            serde_json::from_value(Value::Array(sessions)).expect("sessions"),
        )
        .expect("snapshot");
        let folders: FoldersState = serde_json::from_value(json!({
            "revision": 1,
            "folders": [{ "id": "f", "projectId": "p", "name": "Review", "collapsed": true, "sort": 0, "colorIndex": 4, "sessionIds": folder }]
        }))
        .expect("folders");
        list.apply_folders("p", folders).expect("folders");
        list.apply_pins(
            "p",
            PinsView {
                project_id: "p".into(),
                session_ids: pins.iter().map(|id| id.to_string()).collect(),
            },
        )
        .expect("pins");
        let reminders = reminders
            .iter()
            .map(|id| {
                serde_json::from_value(json!({
                    "sessionId": id, "dueAt": 1, "firedAt": null, "title": id, "harness": "claude", "cwd": "/work/p"
                }))
                .expect("reminder")
            })
            .collect();
        list.apply_reminders(reminders);
        list
    }

    fn shape(listing: &Listing) -> Vec<(String, Vec<String>)> {
        listing
            .sections
            .iter()
            .map(|section| {
                let ids = section.cards.iter().map(|card| card.id.clone()).collect();
                (section.key.clone(), ids)
            })
            .collect()
    }

    fn narrowing_world() -> SessionList {
        world(
            vec![
                summary("Plan the trip", 30, json!({})),
                summary("Trip notes", 20, json!({ "harness": "codex" })),
                summary("Weekly sync", 10, json!({})),
                summary("Old trip", 40, json!({ "archived": true })),
            ],
            &[],
            &[],
            &[],
        )
    }

    #[test]
    fn filters_keep_archived_rows_only_when_asked_and_hide_unchecked_providers() {
        let list = narrowing_world();
        let archived = SessionSidebarFilters {
            show_archived: true,
            ..SessionSidebarFilters::default()
        };
        let listing = narrowed(&list, NavigatorBucket::All, None, 100, plain(&archived));
        assert_eq!(shape(&listing)[0].1, ["Old trip"]);
        let no_codex = SessionSidebarFilters {
            hidden_harnesses: vec![HarnessId::new("codex")],
            ..SessionSidebarFilters::default()
        };
        let listing = narrowed(&list, NavigatorBucket::All, None, 100, plain(&no_codex));
        assert_eq!(shape(&listing)[0].1, ["Plan the trip", "Weekly sync"]);
    }

    #[test]
    fn equally_recent_rows_order_by_machine_then_id_as_the_sidebars_key_does() {
        let mut list = world(vec![summary("session-2", 10, json!({}))], &[], &[], &[]);
        let remote = r#"["studio","q"]"#;
        list.set_projects(
            Some("studio"),
            vec![ProjectRef {
                id: remote.into(),
                cwd: "remote://studio/work/q".into(),
                listed: true,
                look: ProjectLook::default(),
            }],
        );
        list.apply_snapshot(
            remote,
            serde_json::from_value(json!([summary(
                r#"["studio","session-2"]"#,
                10,
                json!({ "projectId": "q", "cwd": "remote://studio/work/q" })
            )]))
            .expect("remote sessions"),
        )
        .expect("remote snapshot");
        let listing = shown_at(&list, NavigatorBucket::All, None, 100);
        assert_eq!(
            shape(&listing)[0].1,
            ["session-2".to_string(), r#"["studio","session-2"]"#.into()],
            "this machine's row leads another machine's equally recent one"
        );
    }

    #[test]
    fn rows_needing_you_lead_the_list_and_counts_follow_the_buckets() {
        let list = world(
            vec![
                summary("idle-new", 30, json!({})),
                summary(
                    "asks",
                    10,
                    json!({ "needsInput": true, "attention": { "kind": "approval", "title": "Run it?" } }),
                ),
                summary("idle-old", 20, json!({})),
                summary("archived", 40, json!({ "archived": true })),
            ],
            &[],
            &[],
            &[],
        );
        let listing = shown_at(&list, NavigatorBucket::All, None, 100);
        assert_eq!(
            shape(&listing),
            [(
                "priority".to_string(),
                vec!["asks".to_string(), "idle-new".into(), "idle-old".into()]
            )]
        );
        let asks = &listing.sections[0].cards[0];
        assert!(asks.needs_approval);
        assert_eq!(asks.indicator.kind, RowIndicatorKind::Needs);
        assert_eq!(asks.indicator.label.as_deref(), Some("Need approval"));
        assert_eq!(listing.counts.get(StatusBucket::Needs), 1);
        assert_eq!(listing.counts.get(StatusBucket::Idle), 2);
    }

    #[test]
    fn rows_show_display_titles_and_relative_times() {
        const HOUR: i64 = 3_600_000;
        let now = 1_791_000_000_000;
        let list = world(
            vec![
                summary("recent", now - 2 * HOUR, json!({ "title": "claude" })),
                summary(
                    "older",
                    now - 10 * 24 * HOUR,
                    json!({ "title": "claude · Fix the rail" }),
                ),
            ],
            &[],
            &[],
            &[],
        );
        let listing = shown_at(&list, NavigatorBucket::All, None, now);
        let cards = &listing.sections[0].cards;
        let shown = cards
            .iter()
            .map(|card| (card.title.as_str(), card.time.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(shown, [("New session", "2h"), ("Fix the rail", "Sep 23")]);
    }

    #[test]
    fn a_held_priority_keeps_a_row_in_its_shown_group() {
        let list = world(
            vec![
                summary(
                    "asks",
                    10,
                    json!({ "needsInput": true, "attention": { "kind": "approval", "title": "Run it?" } }),
                ),
                summary("idle", 20, json!({})),
            ],
            &[],
            &[],
            &[],
        );
        let live = live_priorities(&list, None);
        assert!(live["asks"] < live["idle"]);
        let held = Priorities::from([("asks".to_string(), live["idle"])]);
        let clock = Clock {
            tz: TimeZone::UTC,
            text: Rc::new(SystemDateText::new(Some("en-US"))),
            format: ClockFormat::TwelveHour,
        };
        let filters = SessionSidebarFilters::default();
        let listing = listing(
            &list,
            View {
                bucket: NavigatorBucket::All,
                narrow: plain(&filters),
                project: None,
                project_order: &[],
                loading: &[],
                machine: &MachineScope::All,
                active: None,
                held: &held,
                working: &Default::default(),
                live_limits: &HashMap::new(),
                now: 100,
                clock: &clock,
            },
        );
        assert_eq!(shape(&listing)[0].1, ["idle", "asks"]);
    }

    #[test]
    fn a_working_place_survives_background_work_and_a_taken_back_send() {
        let turn = |id: &str, extra: Value| summary(id, 1, json!({ "latestTurn": extra }));
        let running = |id: &str, started: i64| {
            let mut row = turn(
                id,
                json!({ "runId": id, "state": "running", "startedAt": started }),
            );
            row["status"] = json!("running");
            row
        };
        let mut background = turn(
            "lower",
            json!({ "runId": "lower", "state": "settled", "startedAt": 20, "endedAt": 40 }),
        );
        background["backgroundTasks"] = json!(1);
        let clock = Clock {
            tz: TimeZone::UTC,
            text: Rc::new(SystemDateText::new(Some("en-US"))),
            format: ClockFormat::TwelveHour,
        };
        let filters = SessionSidebarFilters::default();
        let at = |list: &SessionList, working: &WorkingKeys| {
            listing(
                list,
                View {
                    bucket: NavigatorBucket::All,
                    narrow: plain(&filters),
                    project: None,
                    project_order: &[],
                    loading: &[],
                    machine: &MachineScope::All,
                    active: None,
                    held: &Priorities::new(),
                    working,
                    live_limits: &HashMap::new(),
                    now: 100,
                    clock: &clock,
                },
            )
        };
        let first = at(
            &world(
                vec![running("top", 30), running("lower", 20)],
                &[],
                &[],
                &[],
            ),
            &WorkingKeys::new(),
        );
        assert_eq!(shape(&first)[0].1, ["top", "lower"]);
        let mut later = world(vec![running("top", 30), background], &[], &[], &[]);
        assert_eq!(shape(&at(&later, &first.working))[0].1, ["top", "lower"]);
        assert_eq!(
            shape(&at(&later, &WorkingKeys::new()))[0].1,
            ["lower", "top"]
        );
        later.local_sends.insert("lower".into(), 50);
        let pending = at(&later, &first.working);
        assert_eq!(shape(&pending)[0].1, ["lower", "top"]);
        later.local_sends.clear();
        assert_eq!(shape(&at(&later, &pending.working))[0].1, ["top", "lower"]);
    }

    #[test]
    fn the_open_session_shows_its_time_instead_of_done() {
        let list = world(vec![finished("done", 10)], &[], &[], &[]);
        let elsewhere = shown_at(&list, NavigatorBucket::All, None, 100);
        assert_eq!(elsewhere.counts.get(StatusBucket::Idle), 1);
        assert_eq!(
            elsewhere.sections[0].cards[0].indicator.kind,
            RowIndicatorKind::Unseen
        );
        let open = shown_at(&list, NavigatorBucket::All, Some("done"), 100);
        assert_eq!(open.counts.get(StatusBucket::Idle), 1);
        assert_eq!(
            open.sections[0].cards[0].indicator.kind,
            RowIndicatorKind::Time
        );
    }

    #[test]
    fn groups_come_from_the_daemons_reminders_folders_and_pins_with_the_folders_fold() {
        let list = world(
            vec![
                summary("a", 1, json!({})),
                summary("b", 2, json!({})),
                summary("c", 3, json!({})),
                summary("d", 4, json!({})),
            ],
            &["b"],
            &["c"],
            &["a"],
        );
        let listing = shown_at(&list, NavigatorBucket::All, None, 100);
        assert_eq!(
            shape(&listing),
            [
                ("reminders".to_string(), vec!["a".to_string()]),
                ("pinned".to_string(), vec!["c".to_string()]),
                ("folder:/work/p:f".to_string(), vec!["b".to_string()]),
                ("priority".to_string(), vec!["d".to_string()]),
            ]
        );
        assert_eq!(
            listing.sections[2].kind,
            rail::SectionKind::Folder {
                project: "/work/p".into(),
                folder_id: "f".into(),
                collapsed: true,
                mark: Some(rail::ProjectMark::Mascot {
                    mascot: project_mascot("p", Some("frog")),
                    color: Paint::Palette(2),
                }),
                tint: Some(Paint::Palette(4)),
            }
        );
        assert!(listing.sections[1].cards[0].pinned);
    }

    #[test]
    fn a_status_bucket_lists_only_its_rows_flat() {
        let list = world(
            vec![
                summary("idle", 1, json!({})),
                summary(
                    "asks",
                    2,
                    json!({ "needsInput": true, "attention": { "kind": "question", "title": "Which?" } }),
                ),
            ],
            &["asks"],
            &[],
            &[],
        );
        let needs = shown_at(
            &list,
            NavigatorBucket::Status(StatusBucket::Needs),
            None,
            100,
        );
        assert_eq!(
            shape(&needs),
            [("bucket:needs".to_string(), vec!["asks".to_string()])]
        );
    }

    #[test]
    fn a_session_in_a_worktree_stays_in_its_projects_folder() {
        let list = world(
            vec![
                summary("in-worktree", 1, json!({ "cwd": "/work/p/.worktrees/fix" })),
                summary("plain", 2, json!({})),
            ],
            &["in-worktree"],
            &[],
            &[],
        );
        let listing = shown_at(&list, NavigatorBucket::All, None, 100);
        assert_eq!(
            shape(&listing),
            [
                (
                    "folder:/work/p:f".to_string(),
                    vec!["in-worktree".to_string()]
                ),
                ("priority".to_string(), vec!["plain".to_string()]),
            ]
        );
    }
}

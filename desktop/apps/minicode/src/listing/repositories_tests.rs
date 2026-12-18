use super::*;
use crate::sessions::{ProjectLook, ProjectRef};

#[test]
fn listing_merges_repository_members_without_changing_session_ownership_or_folded_counts() {
    let mut list = SessionList::new(vec![ProjectRef {
        id: "local-project".into(),
        cwd: "/work/p".into(),
        listed: true,
        look: ProjectLook::default(),
    }]);
    list.set_projects(
        Some("studio"),
        vec![ProjectRef {
            id: "remote-project".into(),
            cwd: "remote://studio/work/p".into(),
            listed: true,
            look: ProjectLook::default(),
        }],
    );
    for (id, cwd, session) in [
        ("local-project", "/work/p", "local-session"),
        ("remote-project", "remote://studio/work/p", "remote-session"),
    ] {
        list.repository_keys
            .insert(cwd.into(), "host/owner/p".into());
        list.apply_snapshot(id, serde_json::from_value(serde_json::json!([{
            "id":session,"projectId":id,"cwd":cwd,"revision":1,"status":"running","createdAt":0,"updatedAt":10,"title":session,"harness":"claude","model":"","runtimeMode":"supervised"
        }])).expect("rows")).expect("project");
    }
    let filters = SessionSidebarFilters::default();
    let clock = Clock::system();
    let show = |list: &SessionList| {
        listing(
            list,
            View {
                bucket: NavigatorBucket::All,
                narrow: Narrowing {
                    filters: &filters,
                    sort: SessionSort::Project,
                },
                project: None,
                project_order: &[],
                loading: &[],
                machine: &MachineScope::All,
                active: None,
                held: &Priorities::new(),
                working: &Default::default(),
                live_limits: &HashMap::new(),
                now: 100,
                clock: &clock,
            },
        )
    };
    let mut shown = show(&list);
    assert_eq!(shown.sections.len(), 2, "unmerged listing");
    shown.sections[0].cards[0].updated_at = 0;
    shown.sections[1].cards[0].updated_at = 200;
    shown.sections.push(rail::Section {
        kind: rail::SectionKind::Flat,
        key: "unlisted".into(),
        title: String::new(),
        cards: vec![],
    });
    let keys = std::mem::take(&mut list.repository_keys);
    let unchanged = shown.sections.clone();
    repositories::merge(&mut shown.sections, &list, &shown.order);
    assert_eq!(
        shown.sections, unchanged,
        "without a merge every row and section stays in place"
    );
    list.repository_keys = keys;
    repositories::merge(&mut shown.sections, &list, &shown.order);
    assert_eq!(shown.sections.len(), 2);
    assert_eq!(
        shown.sections[1].key, "unlisted",
        "headerless sessions keep their trailing position"
    );
    assert_eq!(
        shown.sections[0].key,
        "project:[\"repository\",\"host/owner/p\"]"
    );
    assert!(
        matches!(&shown.sections[0].kind, rail::SectionKind::Project { project, .. } if project == "/work/p")
    );
    assert_eq!(
        shown.sections[0]
            .cards
            .iter()
            .map(|card| card.id.as_str())
            .collect::<Vec<_>>(),
        ["local-session", "remote-session"]
    );
    assert_eq!(shown.sections[0].cards[1].cwd, "remote://studio/work/p");
    let folded = std::collections::HashSet::from([shown.sections[0].key.clone()]);
    let items = rail::rail_items(&shown.sections, &folded);
    assert!(
        matches!(&items[0].item, rail::Item::Header { counts: Some(counts), .. } if counts.working == 2),
        "the collapsed square counts both machines"
    );
    list.apply_snapshot(
        "local-project",
        serde_json::from_value(serde_json::json!([])).expect("empty snapshot"),
    )
    .expect("empty local checkout");
    let mut remote_only = show(&list);
    assert_eq!(remote_only.sections.len(), 1);
    repositories::merge(&mut remote_only.sections, &list, &remote_only.order);
    assert_eq!(
        remote_only.sections[0].key, shown.sections[0].key,
        "a visibility filter does not change collapse or ordering identity"
    );
    assert!(
        matches!(&remote_only.sections[0].kind, rail::SectionKind::Project { project, .. } if project == "remote://studio/work/p"),
        "an invisible local checkout cannot become the action target"
    );
    assert_eq!(remote_only.sections[0].cards[0].id, "remote-session");
}

#[test]
fn listing_repository_order_and_fold_identity_survive_a_representative_change() {
    let header = |key: &str, owner: &str| rail::Section {
        key: format!("project:{key}"),
        title: owner.into(),
        cards: vec![],
        kind: rail::SectionKind::Project {
            project: owner.into(),
            mark: None,
        },
    };
    let key = "[\"repository\",\"host/team/repo\"]";
    let mut sections = vec![
        header(key, "remote://first/repo"),
        header("/other", "/other"),
    ];
    repositories::order_groups(&mut sections, &["/other".into(), key.into()]);
    assert_eq!(sections[1].key, format!("project:{key}"));
    sections[1] = header(key, "remote://second/repo");
    repositories::order_groups(&mut sections, &["/other".into(), key.into()]);
    assert_eq!(sections[1].key, format!("project:{key}"));
}

#[test]
fn listing_keeps_a_repository_without_a_saved_key_in_its_existing_slot() {
    let header = |key: &str| rail::Section {
        key: format!("project:{key}"),
        title: key.into(),
        cards: vec![],
        kind: rail::SectionKind::Project {
            project: key.into(),
            mark: None,
        },
    };
    let unsaved = "[\"repository\",\"host/team/new\"]";
    let saved = "[\"repository\",\"host/team/saved\"]";
    let mut sections = vec![header(unsaved), header(saved), header("/plain")];
    repositories::order_groups(&mut sections, &["/plain".into(), saved.into()]);
    assert_eq!(
        sections
            .iter()
            .map(|section| section.key.as_str())
            .collect::<Vec<_>>(),
        [
            format!("project:{unsaved}"),
            "project:/plain".into(),
            format!("project:{saved}")
        ]
    );
}

use super::*;

#[test]
fn both_sorts_hide_children_before_filters_across_projects() {
    let mut list = world(
        vec![
            summary("parent", 1, json!({})),
            summary("child", 2, json!({ "parentSessionId": "parent" })),
            summary("archived", 3, json!({ "archived": true })),
            summary(
                "archived-child",
                4,
                json!({ "parentSessionId": "archived" }),
            ),
            summary(
                "other-child",
                5,
                json!({ "parentSessionId": "other-parent" }),
            ),
            summary("orphan", 6, json!({ "parentSessionId": "missing" })),
        ],
        &[],
        &[],
        &[],
    );
    list.set_projects(
        None,
        vec![
            ProjectRef {
                id: "p".into(),
                cwd: "/work/p".into(),
                listed: true,
                look: ProjectLook::default(),
            },
            ProjectRef {
                id: "q".into(),
                cwd: "/work/q".into(),
                listed: true,
                look: ProjectLook::default(),
            },
        ],
    );
    list.apply_snapshot(
        "q",
        serde_json::from_value(json!([summary(
            "other-parent",
            7,
            json!({ "projectId": "q", "cwd": "/work/q", "harness": "codex" })
        )]))
        .expect("rows"),
    )
    .expect("snapshot");
    let filters = SessionSidebarFilters {
        hidden_harnesses: vec![HarnessId::new("codex")],
        ..SessionSidebarFilters::default()
    };
    for sort in [SessionSort::Project, SessionSort::Priority] {
        let shown = narrowed(
            &list,
            NavigatorBucket::All,
            None,
            100,
            Narrowing {
                sort,
                ..plain(&filters)
            },
        );
        let ids = shown
            .sections
            .iter()
            .flat_map(|section| section.cards.iter().map(|card| card.id.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(ids, ["orphan", "parent"], "{sort:?}");
        assert_eq!(shown.counts.get(StatusBucket::Idle), 2);
    }
    assert_eq!(live_priorities(&list, None).len(), 3);
    assert!(
        list.rows().any(|row| row.id == "child"),
        "children remain reachable inside their parent"
    );
}

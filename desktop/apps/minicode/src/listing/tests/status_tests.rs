use super::*;
use minicode_app_client::rules::agent_tree::ActiveAgentCounts;

#[test]
fn unopened_sessions_keep_live_limits_after_reset_or_marking_seen() {
    for (seen, reset) in [(0, Some(50)), (20, None)] {
        let session = summary(
            "s",
            20,
            json!({
                "seenAt": seen,
                "latestTurn": {
                    "runId": "r",
                    "state": "settled",
                    "quota": {"reason": "usageLimit", "resetsAt": reset, "resumeAtReset": false}
                }
            }),
        );
        let list = world(vec![session], &[], &[], &[]);
        let shown = shown_at(&list, NavigatorBucket::All, None, 100);
        let card = shown
            .sections
            .iter()
            .flat_map(|section| &section.cards)
            .find(|card| card.id == "s")
            .expect("listed session");
        assert!(card.usage_limited, "seen={seen}, reset={reset:?}");
        assert_ne!(card.indicator.kind, RowIndicatorKind::Unseen);
        assert_eq!(card.label, "s, Limit reached");
    }
}

#[test]
fn working_children_do_not_turn_an_old_finished_turn_into_a_blue_unread_badge() {
    let list = world(
        vec![summary(
            "s",
            20,
            json!({
                "latestTurn":{"runId":"r","state":"settled"}, "runningSubagents":1, "seenAt":0
            }),
        )],
        &[],
        &[],
        &[],
    );
    let shown = shown_at(&list, NavigatorBucket::All, None, 100);
    let card = shown
        .sections
        .iter()
        .flat_map(|section| &section.cards)
        .find(|card| card.id == "s")
        .expect("parent session");
    assert!(matches!(
        card.indicator.kind,
        minicode_app_client::rules::session_list::RowIndicatorKind::Working
            | minicode_app_client::rules::session_list::RowIndicatorKind::Background
    ));
    assert_eq!(card.unread_at, None);
}

#[test]
fn read_questions_and_errors_stop_contributing_to_the_project_unread_count() {
    for (seen, unread) in [(0, Some(20)), (20, None), (30, None)] {
        for details in [
            json!({"needsInput":true, "seenAt":seen}),
            json!({"latestTurn":{"runId":"r","state":"failed"}, "seenAt":seen}),
            json!({"latestTurn":{"runId":"r","state":"settled"}, "seenAt":seen}),
        ] {
            let list = world(vec![summary("s", 20, details)], &[], &[], &[]);
            let shown = shown_at(&list, NavigatorBucket::All, None, 100);
            let card = shown
                .sections
                .iter()
                .flat_map(|section| &section.cards)
                .find(|card| card.id == "s")
                .expect("session card");
            assert_eq!(
                card.unread_at, unread,
                "seenAt={seen}, kind={:?}",
                card.indicator.kind
            );
            let active = shown_at(&list, NavigatorBucket::All, Some("s"), 100);
            assert!(
                active
                    .sections
                    .iter()
                    .flat_map(|section| &section.cards)
                    .all(|card| card.unread_at.is_none()),
                "the session already being read contributes unread activity"
            );
        }
    }
}

#[test]
fn a_waiting_grandchild_lifts_its_root_into_needs_you_without_listing_child_rows() {
    let list = world(
        vec![
            summary("parent", 1, json!({})),
            summary("child", 2, json!({"parentSessionId":"parent"})),
            summary(
                "deep",
                3,
                json!({"parentSessionId":"child", "needsInput":true}),
            ),
            summary("idle", 100, json!({})),
        ],
        &[],
        &[],
        &[],
    );
    let shown = shown_at(&list, NavigatorBucket::All, Some("parent"), 100);
    assert_eq!(shown.counts.needs, 1);
    assert_eq!(shown.counts.idle, 1);
    let cards = shown
        .sections
        .iter()
        .flat_map(|section| &section.cards)
        .collect::<Vec<_>>();
    assert_eq!(
        cards
            .iter()
            .map(|card| card.id.as_str())
            .collect::<Vec<_>>(),
        ["parent", "idle"]
    );
    assert!(cards[0].needs_approval);
    assert_eq!(
        live_priorities(&list, Some("parent"))["parent"],
        minicode_app_client::rules::session_list::SESSION_PRIORITY.needs
    );
}

#[test]
fn a_working_descendant_lifts_an_idle_root_but_an_unrelated_wait_does_not() {
    let list = world(
        vec![
            summary("parent", 1, json!({})),
            summary(
                "child",
                2,
                json!({"parentSessionId":"parent", "status":"running"}),
            ),
            summary("other", 3, json!({"needsInput":true})),
        ],
        &[],
        &[],
        &[],
    );
    let shown = shown_at(&list, NavigatorBucket::All, None, 100);
    assert_eq!(shown.counts.needs, 1);
    assert_eq!(shown.counts.working, 1);
    let parent = shown
        .sections
        .iter()
        .flat_map(|section| &section.cards)
        .find(|card| card.id == "parent")
        .expect("root row");
    assert!(!parent.needs_approval);
    assert_eq!(
        live_priorities(&list, None)["parent"],
        minicode_app_client::rules::session_list::SESSION_PRIORITY.working
    );
}

#[test]
fn the_rail_counts_running_and_background_direct_children_matching_overview() {
    let mut rows = vec![
        summary("parent", 1, json!({})),
        summary(
            "running",
            2,
            json!({"parentSessionId": "parent", "status": "running"}),
        ),
    ];
    for index in 0..7 {
        rows.push(summary(
            &format!("bg-{index}"),
            3 + index,
            json!({"parentSessionId": "parent", "backgroundTasks": 1}),
        ));
    }
    let list = world(rows, &[], &[], &[]);
    let shown = shown_at(&list, NavigatorBucket::All, None, 100);
    let parent = shown
        .sections
        .iter()
        .flat_map(|section| &section.cards)
        .find(|card| card.id == "parent")
        .expect("root row");
    assert_eq!(parent.indicator.kind, RowIndicatorKind::Working);
    assert_eq!(parent.indicator.label.as_deref(), Some("8 working..."));
    assert_eq!(parent.agents, 8);
    assert_eq!(
        parent.agent_counts,
        ActiveAgentCounts {
            running: 1,
            sending: 0,
            background: 7,
        }
    );
    assert_eq!(
        parent.agent_counts.breakdown().as_deref(),
        Some("1 running \u{b7} 7 background")
    );

    let bg_only = world(
        vec![
            summary("parent", 1, json!({})),
            summary(
                "bg-a",
                2,
                json!({"parentSessionId": "parent", "backgroundTasks": 1}),
            ),
            summary(
                "bg-b",
                3,
                json!({"parentSessionId": "parent", "backgroundTasks": 2}),
            ),
        ],
        &[],
        &[],
        &[],
    );
    let shown_bg = shown_at(&bg_only, NavigatorBucket::All, None, 100);
    let bg_parent = shown_bg
        .sections
        .iter()
        .flat_map(|section| &section.cards)
        .find(|card| card.id == "parent")
        .expect("background root row");
    assert_eq!(bg_parent.indicator.kind, RowIndicatorKind::Background);
    assert_eq!(
        bg_parent.indicator.label.as_deref(),
        Some("2 background...")
    );
    assert_eq!(bg_parent.agents, 2);
    assert_eq!(
        bg_parent.agent_counts.breakdown().as_deref(),
        Some("2 background")
    );
}

#[test]
fn the_rail_names_direct_active_agents_including_sending_without_waits_or_grandchildren() {
    let list = world(
        vec![
            summary("parent", 1, json!({"runningSubagents":1})),
            summary(
                "child",
                2,
                json!({"parentSessionId":"parent", "status":"running"}),
            ),
            summary(
                "background",
                3,
                json!({"parentSessionId":"parent", "backgroundAgents":2}),
            ),
            summary(
                "waiting",
                4,
                json!({"parentSessionId":"parent", "status":"running", "needsInput":true}),
            ),
            summary(
                "sending",
                5,
                json!({"parentSessionId":"parent", "sending":true}),
            ),
            summary(
                "deep",
                6,
                json!({"parentSessionId":"child", "status":"running"}),
            ),
        ],
        &[],
        &[],
        &[],
    );
    let shown = shown_at(&list, NavigatorBucket::All, None, 100);
    let parent = shown
        .sections
        .iter()
        .flat_map(|section| &section.cards)
        .find(|card| card.id == "parent")
        .expect("root row");
    assert_eq!(parent.indicator.kind, RowIndicatorKind::Needs);
    assert_eq!(parent.indicator.label.as_deref(), Some("Need approval"));
    assert_eq!(parent.label, "parent, Needs input, 4 working subagents");
    assert_eq!(
        parent.agent_counts,
        ActiveAgentCounts {
            running: 3,
            sending: 1,
            background: 0,
        }
    );
}

#[test]
fn operator_extras_do_not_count_a_loaded_working_child_twice() {
    let mut list = world(
        vec![
            summary("parent", 1, json!({"runningSubagents":1})),
            summary(
                "child",
                2,
                json!({"parentSessionId":"parent", "status":"running"}),
            ),
        ],
        &[],
        &[],
        &[],
    );
    let child = list.rows().find(|row| row.id == "child").expect("child");
    let extra =
        minicode_app_client::rules::agent_tree::AgentTreeRow::of_summary(child.id.clone(), child);
    list.set_operator_extras([("parent".to_owned(), vec![extra])].into());
    let shown = shown_at(&list, NavigatorBucket::All, None, 100);
    let parent = shown
        .sections
        .iter()
        .flat_map(|section| &section.cards)
        .find(|card| card.id == "parent")
        .expect("parent");
    assert_eq!(parent.indicator.label.as_deref(), Some("2 working..."));
}

#[test]
fn activity_from_another_machine_does_not_keep_a_local_parent_working() {
    let mut list = world(vec![summary("parent", 1, json!({}))], &[], &[], &[]);
    let activity = || {
        serde_json::from_value(json!([{
            "id":"child", "revision":2,
            "row":{"projectId":"unloaded", "title":"Worker", "status":"running", "needsInput":false,
                "createdAt":1, "parentSessionId":"parent"}
        }]))
        .expect("activity")
    };
    list.set_activity([(None, activity()), (Some("other".into()), activity())].into());
    for (local, expected) in [(true, Some("1 working...")), (false, None)] {
        if !local {
            list.set_activity([(None, Vec::new()), (Some("other".into()), activity())].into());
        }
        let shown = shown_at(&list, NavigatorBucket::All, None, 100);
        let parent = shown
            .sections
            .iter()
            .flat_map(|section| &section.cards)
            .find(|card| card.id == "parent")
            .expect("parent");
        assert_eq!(parent.indicator.label.as_deref(), expected);
        assert_eq!(list.working_agents("parent"), usize::from(local));
    }
}

#[test]
fn a_list_narrowed_to_one_machine_or_to_working_holds_a_finished_rows_place() {
    let turn = |status: &str, state: &str| {
        let mut row = summary("s", 20, json!({"latestTurn":{"runId":"r","state":state}}));
        row["status"] = json!(status);
        world(vec![row], &[], &[], &[])
    };
    let (running, ended) = (turn("running", "running"), turn("idle", "settled"));
    let holds = prepare_live(&running, None).hold_work(&Default::default(), 0);
    for only_working in [false, true] {
        let mut prepared = prepare_live(&ended, None);
        prepared.hold_work(&holds, 10);
        let held = prepared.take_live();
        let mut filters = SessionSidebarFilters::default();
        filters.status.working = only_working;
        let shown = listing_prepared(
            &ended,
            View {
                bucket: NavigatorBucket::All,
                narrow: plain(&filters),
                project: None,
                project_order: &[],
                loading: &[],
                machine: &MachineScope::One(None),
                active: None,
                held: &held,
                working: &Default::default(),
                live_limits: &HashMap::new(),
                now: 100,
                clock: &Clock::system(),
            },
            prepared,
            None,
        );
        assert_eq!(
            shown.priorities.get("s"),
            Some(&SESSION_PRIORITY.working),
            "only working: {only_working}"
        );
        let card = shown
            .sections
            .iter()
            .flat_map(|section| &section.cards)
            .next();
        assert_eq!(
            card.expect("the row").indicator.kind,
            RowIndicatorKind::Unseen
        );
    }
}

#[test]
fn an_open_async_ask_reads_like_a_question_while_its_session_works_on() {
    let question = json!({"kind": "question", "title": "Keep the CSV export?"});
    let decision = json!({"kind": "approval", "title": "Split the migration"});
    let working = Some(RowIndicatorKind::Working);
    for (fields, label, works_on) in [
        (
            json!({"status": "running", "runningSubagents": 3, "openAsk": question}),
            "s, Needs input: question, 3 working subagents",
            working,
        ),
        (
            json!({"status": "running", "openAsk": question}),
            "s, Needs input: question",
            working,
        ),
        (
            json!({"backgroundTasks": 1, "openAsk": decision}),
            "s, Needs input",
            Some(RowIndicatorKind::Background),
        ),
        (json!({"openAsk": decision}), "s, Needs input", None),
        (
            json!({"status": "running", "needsInput": true, "openAsk": question,
                "attention": {"kind": "approval", "title": "Bash"}}),
            "s, Needs input",
            None,
        ),
    ] {
        let list = world(vec![summary("s", 20, fields.clone())], &[], &[], &[]);
        let shown = shown_at(&list, NavigatorBucket::All, None, 100);
        let card = &shown.sections[0].cards[0];
        assert_eq!(shown.priorities["s"], SESSION_PRIORITY.needs, "{fields}");
        assert_eq!(
            (card.indicator.kind, card.label.as_str(), card.works_on),
            (RowIndicatorKind::Needs, label, works_on),
            "{fields}"
        );
    }
}

#[test]
fn a_limited_parent_stays_among_the_working_rows_until_its_agents_finish() {
    let limited = |id: &str, updated_at, fields: Value| {
        let mut row = summary(
            id,
            updated_at,
            json!({"latestTurn": {"runId": "r", "state": "settled",
                "quota": {"reason": "usageLimit", "resetsAt": 5_000}}}),
        );
        row.as_object_mut()
            .expect("a session")
            .extend(fields.as_object().expect("fields").clone());
        row
    };
    for resume in [json!(null), json!(5_000)] {
        for (agents, priority, kind) in [
            (2, SESSION_PRIORITY.working, RowIndicatorKind::Working),
            (0, SESSION_PRIORITY.idle, RowIndicatorKind::Time),
        ] {
            let parent = json!({"runningSubagents": agents, "scheduledResumeAt": resume});
            let list = world(vec![limited("s", 20, parent)], &[], &[], &[]);
            let shown = shown_at(&list, NavigatorBucket::All, None, 100);
            let card = &shown.sections[0].cards[0];
            assert_eq!(shown.priorities["s"], priority, "{agents} agents, {resume}");
            assert_eq!(
                (card.limited(), card.indicator.kind, card.agents),
                (true, kind, agents),
                "{agents} agents, {resume}"
            );
        }
    }
}

#[test]
fn sessions_waiting_for_a_reset_come_right_after_the_working_ones() {
    let quota = |reset: Value| {
        json!({"latestTurn": {"runId": "r", "state": "settled",
            "quota": {"reason": "usageLimit", "resetsAt": reset}}})
    };
    let list = world(
        vec![
            summary("working", 10, json!({"status": "running"})),
            summary("resumes", 11, json!({"scheduledResumeAt": 5_000})),
            summary("waits", 12, quota(json!(5_000))),
            summary("unknown", 13, quota(json!(null))),
            summary("passed", 40, quota(json!(50))),
            finished("finished", 50),
        ],
        &[],
        &[],
        &[],
    );
    let shown = shown_at(&list, NavigatorBucket::All, None, 100);
    let ids = shown
        .sections
        .iter()
        .flat_map(|section| &section.cards)
        .map(|card| card.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        [
            "working", "unknown", "waits", "resumes", "finished", "passed"
        ]
    );
}

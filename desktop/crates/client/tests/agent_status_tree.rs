use std::collections::HashMap;

use minicode_app_client::rules::agent_tree::{
    ActiveAgentCounts, AgentTreeRow, RowAgentStatus, RowStatusTree, aggregate_row_status,
    children_of, count_active_agents, row_statuses, with_active_agents,
};
use minicode_app_client::rules::session_list::session_row_status_with_agents;
use minicode_protocol::sessions::HostSessionSummary;
use serde_json::json;

fn summary(index: usize, parent: Option<usize>) -> HostSessionSummary {
    let status = match index % 7 {
        0 => "running",
        3 => "error",
        _ => "idle",
    };
    let mut row = json!({"id":format!("s{index}"),"projectId":format!("p{}", index % 5),"revision":1,
        "status":status,"createdAt":index,"updatedAt":index + 1,"title":format!("Session {index}"),
        "harness":"claude","cwd":"/synthetic","model":"claude:opus","runtimeMode":"supervised"});
    if let Some(parent) = parent {
        row["parentSessionId"] = json!(format!("s{parent}"));
    }
    if index % 11 == 5 {
        row["needsInput"] = json!(true);
    }
    serde_json::from_value(row).expect("a synthetic summary")
}

fn sessions(count: usize) -> Vec<HostSessionSummary> {
    (0..count)
        .map(|index| {
            let parent = match index % 4 {
                0 | 1 => None,
                2 => Some(index / 2),
                _ => Some(index - 1),
            };
            summary(index, parent.filter(|parent| *parent != index))
        })
        .collect()
}

fn scanned(
    sessions: &[&HostSessionSummary],
    extras: &HashMap<String, Vec<AgentTreeRow>>,
    session: &HostSessionSummary,
) -> RowAgentStatus {
    let agents = with_active_agents(sessions, &[]);
    let mut counted: HashMap<String, AgentTreeRow> = HashMap::new();
    for row in agents.iter().chain(extras.values().flatten()) {
        counted.insert(row.id.clone(), row.clone());
    }
    let counted: Vec<AgentTreeRow> = counted.into_values().collect();
    let extra = extras
        .get(&session.id)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut rows: HashMap<String, AgentTreeRow> = HashMap::new();
    for row in agents.iter().chain(extra) {
        rows.insert(row.id.clone(), row.clone());
    }
    let rows: Vec<AgentTreeRow> = rows.into_values().collect();
    let ids: Vec<String> = extra.iter().map(|row| row.id.clone()).collect();
    let counts = count_active_agents(&children_of(&counted, &session.id, None))
        .with_running(session.running_subagents.unwrap_or(0));
    let running = counts.total();
    let own = session_row_status_with_agents(session, counts.running + counts.sending);
    let aggregate = aggregate_row_status(&rows, &session.id, &ids, own);
    let status = match (own, aggregate) {
        (_, minicode_app_client::rules::session_list::SessionRowStatus::Needs) => aggregate,
        (
            minicode_app_client::rules::session_list::SessionRowStatus::Working
            | minicode_app_client::rules::session_list::SessionRowStatus::Sending
            | minicode_app_client::rules::session_list::SessionRowStatus::Failed,
            _,
        ) => own,
        (
            _,
            minicode_app_client::rules::session_list::SessionRowStatus::Working
            | minicode_app_client::rules::session_list::SessionRowStatus::Background,
        ) => minicode_app_client::rules::session_list::SessionRowStatus::Background,
        _ => own,
    };
    RowAgentStatus {
        status,
        running,
        counts,
    }
}

fn operator_extras(rows: &[HostSessionSummary]) -> HashMap<String, Vec<AgentTreeRow>> {
    let followed = AgentTreeRow {
        parent_session_id: Some("s1".into()),
        ..AgentTreeRow::of_summary("followed".into(), &summary(3, None))
    };
    let deep = AgentTreeRow::of_summary(rows[14].id.clone(), &rows[14]);
    HashMap::from([("s1".to_owned(), vec![followed, deep])])
}

#[test]
fn every_row_status_matches_a_scan_of_the_whole_agent_list() {
    let rows = sessions(240);
    let shown: Vec<&HostSessionSummary> = rows.iter().collect();
    let extras = operator_extras(&rows);
    let tree = RowStatusTree::new(&shown, &[], &extras);
    let batch = row_statuses(&shown, &[], &extras);
    for (session, from_batch) in rows.iter().zip(batch) {
        let expected = scanned(&shown, &extras, session);
        assert_eq!(
            tree.row_status(session),
            expected,
            "{} differs from the full scan",
            session.id
        );
        assert_eq!(
            from_batch, expected,
            "{} batch status differs from the full scan",
            session.id
        );
    }
}

#[test]
fn row_statuses_matches_row_status_tree_with_activity_and_reparented_extras() {
    let rows = sessions(80);
    let shown: Vec<&HostSessionSummary> = rows.iter().collect();
    let activity: Vec<minicode_protocol::agent::ActiveSession> = serde_json::from_value(json!([
        {
            "id": "s2",
            "revision": 5,
            "row": {
                "projectId": "p2",
                "title": "Active s2",
                "status": "running",
                "needsInput": false,
                "createdAt": 2,
                "parentSessionId": "s0"
            }
        },
        {
            "id": "unlisted-child",
            "revision": 2,
            "row": {
                "projectId": "p9",
                "title": "Unlisted Child",
                "status": "idle",
                "needsInput": true,
                "createdAt": 99,
                "parentSessionId": "s2"
            }
        }
    ]))
    .expect("active feed");
    let mut extras = operator_extras(&rows);
    let mut reparented = AgentTreeRow::of_summary("s10".into(), &rows[10]);
    reparented.parent_session_id = Some("s4".into());
    reparented.fields.needs_input = true;
    extras.insert("s4".to_owned(), vec![reparented]);

    let tree = RowStatusTree::new(&shown, &activity, &extras);
    let batch = row_statuses(&shown, &activity, &extras);
    for (session, from_batch) in rows.iter().zip(batch) {
        assert_eq!(
            from_batch,
            tree.row_status(session),
            "{} differs between row_statuses and RowStatusTree",
            session.id
        );
    }
}

#[test]
fn row_status_tree_and_batch_agree_on_running_sending_and_background_breakdown() {
    let mut rows = vec![
        serde_json::from_value::<HostSessionSummary>(json!({
            "id": "parent", "projectId": "p0", "revision": 1, "status": "idle",
            "createdAt": 0, "updatedAt": 1, "title": "Pew-Paw Fixes",
            "harness": "claude", "cwd": "/synthetic", "model": "claude:opus",
            "runtimeMode": "supervised"
        }))
        .expect("parent"),
        serde_json::from_value::<HostSessionSummary>(json!({
            "id": "worker-run", "projectId": "p0", "revision": 1, "status": "running",
            "parentSessionId": "parent", "createdAt": 1, "updatedAt": 2, "title": "Running",
            "harness": "claude", "cwd": "/synthetic", "model": "claude:opus",
            "runtimeMode": "supervised"
        }))
        .expect("running worker"),
    ];
    for index in 0..7 {
        rows.push(
            serde_json::from_value::<HostSessionSummary>(json!({
                "id": format!("worker-bg-{index}"), "projectId": "p0", "revision": 1,
                "status": "idle", "backgroundTasks": 1, "parentSessionId": "parent",
                "createdAt": 2 + index, "updatedAt": 3 + index, "title": format!("BG {index}"),
                "harness": "claude", "cwd": "/synthetic", "model": "claude:opus",
                "runtimeMode": "supervised"
            }))
            .expect("background worker"),
        );
    }
    let shown: Vec<&HostSessionSummary> = rows.iter().collect();
    let extras = HashMap::from([(
        "parent".to_owned(),
        vec![AgentTreeRow::of_summary("worker-run".into(), &rows[1])],
    )]);
    let tree = RowStatusTree::new(&shown, &[], &extras);
    let batch = row_statuses(&shown, &[], &extras);
    let expected = RowAgentStatus {
        status: minicode_app_client::rules::session_list::SessionRowStatus::Working,
        running: 8,
        counts: ActiveAgentCounts {
            running: 1,
            sending: 0,
            background: 7,
        },
    };
    assert_eq!(tree.row_status(&rows[0]), expected);
    assert_eq!(batch[0], expected);
    assert_eq!(
        expected.counts.breakdown().as_deref(),
        Some("1 running \u{b7} 7 background")
    );
}

#[test]
fn row_status_tree_and_batch_handle_1000_children_under_one_parent_across_transitions() {
    let make = |id: &str, parent: Option<&str>, extra: serde_json::Value| -> HostSessionSummary {
        let mut value = json!({
            "id": id, "projectId": "p0", "revision": 1, "status": "idle",
            "createdAt": 1, "updatedAt": 2, "title": id, "harness": "claude",
            "cwd": "/synthetic", "model": "claude:opus", "runtimeMode": "supervised"
        });
        if let Some(parent) = parent {
            value["parentSessionId"] = json!(parent);
        }
        value
            .as_object_mut()
            .expect("object")
            .extend(extra.as_object().expect("extra").clone());
        serde_json::from_value(value).expect("summary")
    };
    let mut rows = Vec::with_capacity(1001);
    rows.push(make("parent", None, json!({})));
    for index in 0..1000 {
        let extra = match index {
            0 => json!({"status": "running"}),
            1..=7 => json!({"backgroundTasks": 1}),
            8 => json!({"sending": true}),
            9 => json!({"status": "running", "needsInput": true}),
            _ => json!({}),
        };
        rows.push(make(&format!("c-{index}"), Some("parent"), extra));
    }
    let shown: Vec<&HostSessionSummary> = rows.iter().collect();
    let extras = HashMap::new();
    let tree = RowStatusTree::new(&shown, &[], &extras);
    let batch = row_statuses(&shown, &[], &extras);
    let expected = RowAgentStatus {
        status: minicode_app_client::rules::session_list::SessionRowStatus::Needs,
        running: 9,
        counts: ActiveAgentCounts {
            running: 1,
            sending: 1,
            background: 7,
        },
    };
    assert_eq!(tree.row_status(&rows[0]), expected);
    assert_eq!(batch[0], expected);

    rows[10].needs_input = false;
    rows[10].status = minicode_protocol::sessions::SessionStatus::Idle;
    let shown: Vec<&HostSessionSummary> = rows.iter().collect();
    let tree = RowStatusTree::new(&shown, &[], &extras);
    let batch = row_statuses(&shown, &[], &extras);
    assert_eq!(
        tree.row_status(&rows[0]),
        RowAgentStatus {
            status: minicode_app_client::rules::session_list::SessionRowStatus::Working,
            running: 9,
            counts: expected.counts,
        }
    );
    assert_eq!(batch[0], tree.row_status(&rows[0]));

    for row in &mut rows[1..] {
        row.status = minicode_protocol::sessions::SessionStatus::Idle;
        row.sending = false;
        row.background_tasks = None;
        row.needs_input = false;
    }
    let shown: Vec<&HostSessionSummary> = rows.iter().collect();
    let tree = RowStatusTree::new(&shown, &[], &extras);
    let batch = row_statuses(&shown, &[], &extras);
    assert_eq!(
        tree.row_status(&rows[0]),
        RowAgentStatus {
            status: minicode_app_client::rules::session_list::SessionRowStatus::Idle,
            running: 0,
            counts: ActiveAgentCounts::default(),
        }
    );
    assert_eq!(batch[0], tree.row_status(&rows[0]));
}

#[test]
#[ignore = "release-mode timing of a rail's status pass; run explicitly with --release --ignored --nocapture"]
fn status_pass_over_a_long_session_list() {
    for count in [100, 300, 1000] {
        let rows = sessions(count);
        let shown: Vec<&HostSessionSummary> = rows.iter().collect();
        let extras = operator_extras(&rows);
        let rounds = 20;
        let started = std::time::Instant::now();
        for _ in 0..rounds {
            std::hint::black_box(row_statuses(&shown, &[], &extras));
        }
        let ms = started.elapsed().as_secs_f64() * 1000. / rounds as f64;
        eprintln!("{}", json!({"sessions": count, "pass_ms": ms}));
    }
}

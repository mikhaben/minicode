use std::collections::HashMap;

use minicode_app_client::rules::agent_tree::{
    AgentTreeRow, RowAgentStatus, RowStatusTree, aggregate_row_status, children_of, count_running,
    row_statuses, with_active_agents,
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
    let running = count_running(&children_of(&counted, &session.id, None)) as u32
        + session.running_subagents.unwrap_or(0);
    let own = session_row_status_with_agents(session, running);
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
    RowAgentStatus { status, running }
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

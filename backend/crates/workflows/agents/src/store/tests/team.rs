use super::*;
use crate::store::team::{TeamReadQuery, TeamReadResult, compute_overlaps, normalize_claim_path};
use minicode_protocol::AppId;
use minicode_protocol::sessions::Coordination;

fn set_team_attr(conn: &Connection, session_id: &str, key: &str, value: &str) {
    conn.execute(
        "INSERT OR REPLACE INTO session_attributes (session_id, namespace, key, kind, value) \
         VALUES (?1, 'module:agents', ?2, 'string', ?3)",
        params![session_id, key, value],
    )
    .unwrap();
}

#[test]
fn same_active_team_requires_common_live_parent_same_team_and_keeps_attached_pair_strict() {
    let conn = conn(
        &[
            ("parent", "orchestrate"),
            ("other_parent", "orchestrate"),
            ("a", "off"),
            ("b", "off"),
            ("reviewer", "off"),
            ("other_team", "off"),
            ("cousin", "off"),
            ("tab_session", "off"),
        ],
        &[
            ("a", "attached", Some("parent")),
            ("b", "attached", Some("parent")),
            ("reviewer", "attached", Some("parent")),
            ("other_team", "attached", Some("parent")),
            ("cousin", "attached", Some("other_parent")),
            ("tab_session", "tab", None),
        ],
    );
    set_team_attr(&conn, "a", "team", "core");
    set_team_attr(&conn, "b", "team", "core");
    set_team_attr(&conn, "other_team", "team", "other");
    set_team_attr(&conn, "cousin", "team", "core");
    set_team_attr(&conn, "tab_session", "team", "core");

    let store = AgentStore::new(&conn);
    assert_eq!(
        store.same_active_team("a", "b").unwrap(),
        Some(("parent".to_owned(), "core".to_owned()))
    );
    assert!(!store.attached_pair("a", "b").unwrap());
    assert!(store.same_active_team("a", "a").unwrap().is_none());
    assert!(store.same_active_team("a", "reviewer").unwrap().is_none());
    assert!(store.same_active_team("a", "other_team").unwrap().is_none());
    assert!(store.same_active_team("a", "cousin").unwrap().is_none());
    assert!(
        store
            .same_active_team("a", "tab_session")
            .unwrap()
            .is_none()
    );
    assert!(store.same_active_team("a", "parent").unwrap().is_none());

    conn.execute("UPDATE sessions SET app = 'minibot' WHERE id = 'b'", [])
        .unwrap();
    assert!(store.same_active_team("a", "b").unwrap().is_none());
    conn.execute("UPDATE sessions SET app = 'minicode' WHERE id = 'b'", [])
        .unwrap();

    conn.execute("UPDATE sessions SET archived = 1 WHERE id = 'parent'", [])
        .unwrap();
    assert!(store.same_active_team("a", "b").unwrap().is_none());
}

#[test]
fn nested_owner_who_is_also_a_member_keeps_same_name_groups_separate_and_hides_private_fields() {
    let conn = conn(
        &[
            ("root", "orchestrate"),
            ("lead", "orchestrate"),
            ("peer", "off"),
            ("sub_a", "off"),
            ("sub_b", "off"),
        ],
        &[
            ("lead", "attached", Some("root")),
            ("peer", "attached", Some("root")),
            ("sub_a", "attached", Some("lead")),
            ("sub_b", "attached", Some("lead")),
        ],
    );
    for id in ["lead", "peer", "sub_a", "sub_b"] {
        set_team_attr(&conn, id, "team", "alpha");
    }
    let secret_body = serde_json::json!({
        "session": {
            "id": "peer",
            "cwd": "/secret/worktree/path",
            "pendingQuestion": {
                "requestId": "hq1",
                "questions": [{ "question": "SECRET_HUMAN_QUESTION" }]
            }
        }
    });
    conn.execute(
        "UPDATE sessions SET needs_input = 1, attention = ?1, body = ?2, turn_block_id = 'u1', \
         turn_run_id = 'r1', turn_state = 'running' WHERE id = 'peer'",
        params![
            serde_json::json!({"kind": "question", "title": "SECRET_HUMAN_QUESTION"}).to_string(),
            secret_body.to_string(),
        ],
    )
    .unwrap();
    let user_block = serde_json::json!({
        "role": "user",
        "id": "u1",
        "text": "SECRET_PARENT_PROMPT",
        "turn": {
            "runId": "r1",
            "state": "running",
            "provenance": {
                "initiatedBy": { "kind": "agent", "sessionId": "root" },
                "exchangeId": "u1",
                "task": { "senderSessionId": "root", "requestId": "req-peer" }
            }
        }
    });
    conn.execute(
        "INSERT INTO session_blocks(session_id, block_id, ord, revision, body) \
         VALUES ('peer', 'u1', 1, 1, ?1)",
        [user_block.to_string()],
    )
    .unwrap();
    set_team_attr(&conn, "peer", "team.summary", "Published peer summary");
    set_team_attr(&conn, "peer", "team.claims", r#"["backend/src/a"]"#);
    set_team_attr(&conn, "lead", "team.claims", r#"["backend/src/a/mod.rs"]"#);

    let store = AgentStore::new(&conn);
    let groups = store
        .team_groups_for("lead", AgentMode::Orchestrate, None)
        .unwrap()
        .unwrap();
    assert_eq!(groups.len(), 2, "{groups:?}");
    assert_eq!(groups[0]["role"], "member");
    assert_eq!(groups[0]["parentId"], "root");
    assert_eq!(groups[0]["team"], "alpha");
    assert_eq!(groups[0]["overlaps"][0]["path"], "backend/src/a");
    assert_eq!(groups[1]["role"], "parent");
    assert_eq!(groups[1]["parentId"], "lead");
    assert_eq!(groups[1]["team"], "alpha");

    let serialized = serde_json::to_string(&groups[0]).unwrap();
    assert!(
        !serialized.contains("SECRET_HUMAN_QUESTION"),
        "{serialized}"
    );
    assert!(!serialized.contains("SECRET_PARENT_PROMPT"), "{serialized}");
    assert!(
        !serialized.contains("/secret/worktree/path"),
        "{serialized}"
    );
    assert!(
        serialized.contains("Published peer summary"),
        "{serialized}"
    );
    assert!(serialized.contains("req-peer"), "{serialized}");

    conn.execute(
        "UPDATE sessions SET status = 'running' WHERE id = 'sub_a'",
        [],
    )
    .unwrap();
    let peer = store
        .team_groups_for("peer", AgentMode::Own, None)
        .unwrap()
        .unwrap();
    let lead = peer[0]["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|member| member["sessionId"] == "lead")
        .unwrap();
    assert_eq!(lead["workState"], "waiting_for_children");
    assert_eq!(lead["workReason"], "children_running");
    assert!(!lead.to_string().contains("sub_a"));
}

#[test]
fn revoking_team_membership_blocks_pending_delivery_and_hides_peer_qa_from_parent_inspection() {
    let conn = conn(
        &[("parent", "orchestrate"), ("a", "off"), ("b", "off")],
        &[
            ("a", "attached", Some("parent")),
            ("b", "attached", Some("parent")),
        ],
    );
    set_team_attr(&conn, "a", "team", "core");
    set_team_attr(&conn, "b", "team", "core");

    let mut store = AgentStore::new(&conn);
    let ask = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Notice,
        coordination: Some(Coordination::Question),
        from: "a".into(),
        to: "b".into(),
        delivery_id: Some("team:a:q1".into()),
        question_id: Some("team:a:q1".into()),
        request_id: Some("q1".into()),
        body: "PEER_ONLY_QUESTION".into(),
        policy: Some(DeliveryPolicy::Passive),
        ..Default::default()
    };
    store.enqueue_team(&ask, "team:a:q1", "run-a").unwrap();

    let deliverable = store.deliverable("b", &|_| false).unwrap();
    assert_eq!(deliverable.len(), 1);
    assert!(deliverable[0].passive);

    let child_a = turn("idle", serde_json::json!([]));
    let mut child_a = child_a;
    child_a.session.id = "a".into();
    let parent_view = store.inspection(&child_a, "parent").unwrap();
    assert_eq!(parent_view["openQuestions"], serde_json::json!([]));
    assert!(parent_view["latestMaterialMessage"].is_null());

    conn.execute("UPDATE sessions SET archived = 1 WHERE id = 'a'", [])
        .unwrap();
    store.archive_changed("a", true).unwrap();

    assert!(store.deliverable("b", &|_| false).unwrap().is_empty());
    assert!(
        store
            .inspect_delivery_by_id("team:a:q1", "b", AppId::MINICODE)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        store
            .team_read(&TeamReadQuery {
                viewer: "b",
                mode: AgentMode::Own,
                delivery_id: Some("team:a:q1"),
                with_peer: None,
                filter_team: None,
                limit: 10,
                max_chars: 1200,
            })
            .unwrap(),
        TeamReadResult::NotFound
    ));
}

#[test]
fn claim_normalization_and_overlap_detection_catch_prefix_conflicts_without_false_positives() {
    assert_eq!(normalize_claim_path("./src/auth/"), Some("src/auth".into()));
    assert_eq!(normalize_claim_path("../etc/passwd"), None);
    assert_eq!(normalize_claim_path(""), None);

    let overlaps = compute_overlaps(&[
        ("a".into(), vec!["src/auth".into(), "src/other.rs".into()]),
        (
            "b".into(),
            vec!["src/auth/token.rs".into(), "src/other_extra.rs".into()],
        ),
    ]);
    assert_eq!(overlaps.len(), 1, "{overlaps:?}");
    assert_eq!(overlaps[0]["path"], "src/auth");
    assert_eq!(overlaps[0]["members"], serde_json::json!(["a", "b"]));
}

#[test]
fn handoff_survives_behind_heavy_unrelated_team_traffic() {
    let conn = conn(
        &[
            ("parent", "orchestrate"),
            ("a", "off"),
            ("b", "off"),
            ("noise_a", "off"),
            ("noise_b", "off"),
        ],
        &[
            ("a", "attached", Some("parent")),
            ("b", "attached", Some("parent")),
            ("noise_a", "attached", Some("parent")),
            ("noise_b", "attached", Some("parent")),
        ],
    );
    set_team_attr(&conn, "a", "team", "core");
    set_team_attr(&conn, "b", "team", "core");
    set_team_attr(&conn, "noise_a", "team", "noisy");
    set_team_attr(&conn, "noise_b", "team", "noisy");

    let mut store = AgentStore::new(&conn);
    let real = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Notice,
        coordination: Some(Coordination::Finding),
        from: "a".into(),
        to: "b".into(),
        delivery_id: Some("team:a:real-1".into()),
        request_id: Some("real-1".into()),
        body: "Important core handoff".into(),
        policy: Some(DeliveryPolicy::Passive),
        ..Default::default()
    };
    store.enqueue_team(&real, "team:a:real-1", "run-a").unwrap();

    for idx in 0..250 {
        let id = format!("team:noise_a:spam-{idx}");
        let spam = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Notice,
            coordination: Some(Coordination::Finding),
            from: "noise_a".into(),
            to: "noise_b".into(),
            delivery_id: Some(id.clone()),
            request_id: Some(format!("spam-{idx}")),
            body: "Unrelated team chatter".into(),
            policy: Some(DeliveryPolicy::Passive),
            ..Default::default()
        };
        store.enqueue_team(&spam, &id, "run-noise").unwrap();
    }

    let groups = store
        .team_groups_for("b", AgentMode::Own, None)
        .unwrap()
        .unwrap();
    assert_eq!(groups[0]["handoffs"].as_array().unwrap().len(), 1);
    assert_eq!(groups[0]["handoffs"][0]["deliveryId"], "team:a:real-1");

    let TeamReadResult::Messages(messages) = store
        .team_read(&TeamReadQuery {
            viewer: "b",
            mode: AgentMode::Own,
            delivery_id: None,
            with_peer: Some("a"),
            filter_team: None,
            limit: 5,
            max_chars: 1200,
        })
        .unwrap()
    else {
        panic!("expected messages");
    };
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["deliveryId"], "team:a:real-1");
    assert_eq!(messages[0]["body"], "Important core handoff");

    let summary = store.parent_teams_summary("parent").unwrap();
    assert_eq!(summary[0]["recentHandoffs"]["pending"], 1);
    assert_eq!(summary[0]["recentHandoffs"]["hasEarlier"], false);
    set_team_attr(&conn, "noise_a", "team", "core");
    set_team_attr(&conn, "noise_b", "team", "core");
    conn.execute(
        "UPDATE agent_batches SET state = 'accepted' WHERE target_id = 'noise_a'",
        [],
    )
    .unwrap();
    let summary = store.parent_teams_summary("parent").unwrap();
    assert_eq!(summary[0]["recentHandoffs"]["pending"], 0);
    assert_eq!(summary[0]["recentHandoffs"]["hasEarlier"], true);
    assert_eq!(summary[0]["recentHandoffs"]["checked"], 20);
    assert!(summary[0].get("pendingHandoffs").is_none());
}

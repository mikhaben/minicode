use super::*;
use crate::store::team::{TeamReadQuery, TeamReadResult, compute_overlaps, normalize_claim_path};
use minicode_protocol::AppId;
use minicode_protocol::sessions::Coordination;

#[test]
fn safe_input_group_remains_readable_only_for_the_permitted_peer_and_stays_uncertain() {
    use crate::actions::conversation_page;
    use minicode_protocol::sessions::UserBlock;
    use serde_json::json;
    let conn = conn(
        &[
            ("root", "orchestrate"),
            ("a", "off"),
            ("b", "off"),
            ("c", "off"),
        ],
        &[
            ("a", "attached", Some("root")),
            ("b", "attached", Some("root")),
            ("c", "attached", Some("root")),
        ],
    );
    let mut store = AgentStore::new(&conn);
    for id in ["a", "b", "c"] {
        set_team_attr(&conn, id, "team", "same");
    }
    let mut group = Vec::new();
    for from in ["a", "b"] {
        let id = format!("team:{from}");
        let msg = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Message,
            coordination: Some(Coordination::Finding),
            from: from.into(),
            to: "c".into(),
            delivery_id: Some(id.clone()),
            body: format!("private-{from}"),
            ..Default::default()
        };
        store.enqueue_team(&msg, &id, "run").unwrap();
        group.push(msg);
    }
    conn.execute("UPDATE sessions SET archived=1 WHERE id='a'", [])
        .unwrap();
    group.retain(|msg| store.uncertain_report("c", msg).unwrap());
    assert_eq!(group.len(), 1);
    let mut value:HostSession=serde_json::from_value(json!({"projectId":"p","app":"minicode","revision":1,"status":"idle","createdAt":0,"updatedAt":0,"session":{"id":"c","harness":"claude","model":"claude:sonnet-5","modelSettings":{},"runtimeMode":"supervised","title":"","cwd":"/repo"}})).unwrap();
    let block = Block::User(UserBlock {
        id: "receipt".into(),
        text: minicode_sessions::agents::reports::delivery_text(&group),
        dispatched_at: Some(1),
        agent_messages: group,
        ..Default::default()
    });
    conn.execute("INSERT INTO session_blocks(session_id,block_id,ord,revision,body) VALUES ('c','receipt',0,1,?1)",[json!(block).to_string()]).unwrap();
    value.session.blocks.push(std::sync::Arc::new(block));
    let get = store
        .inspect_delivery_by_id("team:b", "b", AppId::MINICODE)
        .unwrap()
        .unwrap();
    assert_eq!(get["deliveryState"], "uncertain");
    for query in [json!({}), json!({"deliveryId":"team:b"})] {
        let result = conversation_page(&value.session, query.as_object().unwrap())
            .unwrap()
            .to_string();
        assert!(
            result.contains("private-b") && !result.contains("private-a"),
            "{result}"
        );
    }
    assert!(
        conversation_page(
            &value.session,
            json!({"deliveryId":"team:a"}).as_object().unwrap()
        )
        .is_err()
    );
    assert!(!store.exists("uncertain:team:a").unwrap());
    assert!(store.exists("uncertain:team:b").unwrap());
    conn.execute("UPDATE sessions SET archived=1 WHERE id='b'", [])
        .unwrap();
    let Block::User(block) = &*value.session.blocks[0] else {
        panic!("expected report")
    };
    assert!(
        !store
            .resolve_report("c", &block.agent_messages[0], false)
            .unwrap()
    );
    assert!(!store.exists("uncertain:team:b").unwrap());
    assert!(store.deliverable("c", &|_| false).unwrap().is_empty());
}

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

#[test]
fn whoami_inspection_hides_revoked_team_messages_and_preserves_non_team_history() {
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
    let parent_task = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Task,
        from: "parent".into(),
        to: "b".into(),
        delivery_id: Some("coord:parent:task-1".into()),
        request_id: Some("task-1".into()),
        body: "Legitimate parent assignment".into(),
        policy: Some(DeliveryPolicy::Wake),
        ..Default::default()
    };
    store
        .enqueue_coordination(&parent_task, "coord:parent:task-1", "run-p")
        .unwrap();
    store
        .set_state(&["coord:parent:task-1".to_owned()], BatchState::Accepted)
        .unwrap();

    let revoked_finding = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        coordination: Some(Coordination::Finding),
        from: "a".into(),
        to: "b".into(),
        delivery_id: Some("team:a:f-revoked".into()),
        request_id: Some("f-revoked".into()),
        body: "REVOKED_PEER_HANDOFF".into(),
        policy: Some(DeliveryPolicy::Passive),
        ..Default::default()
    };
    store
        .enqueue_team(&revoked_finding, "team:a:f-revoked", "run-a")
        .unwrap();
    let revoked_question = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        coordination: Some(Coordination::Question),
        from: "a".into(),
        to: "b".into(),
        delivery_id: Some("team:a:q-revoked".into()),
        question_id: Some("team:a:q-revoked".into()),
        request_id: Some("q-revoked".into()),
        body: "REVOKED_PEER_QUESTION".into(),
        policy: Some(DeliveryPolicy::Passive),
        ..Default::default()
    };
    store
        .enqueue_team(&revoked_question, "team:a:q-revoked", "run-a")
        .unwrap();

    conn.execute("UPDATE sessions SET archived = 1 WHERE id = 'a'", [])
        .unwrap();
    store.archive_changed("a", true).unwrap();

    let mut b_session = turn("idle", serde_json::json!([]));
    b_session.session.id = "b".into();
    b_session.session.parent_session_id = Some("parent".into());
    let inspected = store.inspection(&b_session, "b").unwrap();
    let serialized = inspected.to_string();
    assert!(
        !serialized.contains("REVOKED_PEER_HANDOFF"),
        "whoami must not expose revoked team finding: {inspected}"
    );
    assert!(
        !serialized.contains("REVOKED_PEER_QUESTION"),
        "whoami must not expose revoked team question: {inspected}"
    );
    assert_eq!(inspected["openQuestions"], serde_json::json!([]));
    assert_eq!(
        inspected["latestMaterialMessage"]["body"],
        "Legitimate parent assignment"
    );

    conn.execute("UPDATE sessions SET archived = 0 WHERE id = 'a'", [])
        .unwrap();
    let peer_finding = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        coordination: Some(Coordination::Finding),
        from: "a".into(),
        to: "b".into(),
        delivery_id: Some("team:a:f-parent-revoked".into()),
        request_id: Some("f-parent-revoked".into()),
        body: "REVOKED_BY_PARENT_ARCHIVE".into(),
        policy: Some(DeliveryPolicy::Passive),
        ..Default::default()
    };
    store
        .enqueue_team(&peer_finding, "team:a:f-parent-revoked", "run-a2")
        .unwrap();
    store
        .set_state(
            &["team:a:f-parent-revoked".to_owned()],
            BatchState::Accepted,
        )
        .unwrap();
    conn.execute("UPDATE sessions SET archived = 1 WHERE id = 'parent'", [])
        .unwrap();
    store.archive_changed("parent", true).unwrap();

    let after_parent_archive = store.inspection(&b_session, "b").unwrap();
    assert!(
        !after_parent_archive
            .to_string()
            .contains("REVOKED_BY_PARENT_ARCHIVE"),
        "common parent archive must hide revoked accepted-in-queue team finding: {after_parent_archive}"
    );
    assert_eq!(
        after_parent_archive["latestMaterialMessage"]["body"],
        "Legitimate parent assignment"
    );
    let state: String = conn
        .query_row(
            "SELECT state FROM agent_batches WHERE delivery_id = 'team:a:f-parent-revoked'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "superseded");
}

#[test]
fn report_still_deliverable_blocks_revoked_queued_team_findings_and_answers_without_altering_transcript()
 {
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
    let delivered_finding = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        coordination: Some(Coordination::Finding),
        from: "a".into(),
        to: "b".into(),
        delivery_id: Some("team:a:already-delivered".into()),
        request_id: Some("already-delivered".into()),
        body: "Earlier delivered handoff".into(),
        policy: Some(DeliveryPolicy::Passive),
        ..Default::default()
    };
    store
        .enqueue_team(&delivered_finding, "team:a:already-delivered", "run-a0")
        .unwrap();
    store
        .set_state(
            &["team:a:already-delivered".to_owned()],
            BatchState::Accepted,
        )
        .unwrap();
    let delivered_block = serde_json::json!({
        "role": "user",
        "id": "u-delivered",
        "dispatchedAt": 1000,
        "acceptedAt": 1001,
        "agentMessages": [delivered_finding],
    });
    conn.execute(
        "INSERT INTO session_blocks (session_id, block_id, ord, revision, body) \
         VALUES ('b', 'u-delivered', 0, 1, ?1)",
        [delivered_block.to_string()],
    )
    .unwrap();

    let queued_finding = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        coordination: Some(Coordination::Finding),
        from: "a".into(),
        to: "b".into(),
        delivery_id: Some("team:a:queued-finding".into()),
        request_id: Some("queued-finding".into()),
        body: "Queued finding".into(),
        policy: Some(DeliveryPolicy::Passive),
        ..Default::default()
    };
    store
        .enqueue_team(&queued_finding, "team:a:queued-finding", "run-a1")
        .unwrap();
    store
        .set_state(&["team:a:queued-finding".to_owned()], BatchState::Accepted)
        .unwrap();

    let queued_answer = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        coordination: Some(Coordination::Answer),
        from: "a".into(),
        to: "b".into(),
        delivery_id: Some("answer:team:b:q1".into()),
        question_id: Some("team:b:q1".into()),
        request_id: Some("ans-1".into()),
        body: "Queued peer answer".into(),
        policy: Some(DeliveryPolicy::Passive),
        ..Default::default()
    };
    store
        .enqueue_team(&queued_answer, "answer:team:b:q1", "run-a1")
        .unwrap();
    store
        .set_state(&["answer:team:b:q1".to_owned()], BatchState::Accepted)
        .unwrap();

    let parent_wake = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Task,
        from: "parent".into(),
        to: "b".into(),
        delivery_id: Some("coord:parent:wake-1".into()),
        request_id: Some("wake-1".into()),
        body: "Parent wake".into(),
        policy: Some(DeliveryPolicy::Wake),
        ..Default::default()
    };
    store
        .enqueue_coordination(&parent_wake, "coord:parent:wake-1", "run-p1")
        .unwrap();
    store
        .set_state(&["coord:parent:wake-1".to_owned()], BatchState::Accepted)
        .unwrap();

    assert!(
        store
            .report_still_deliverable("b", &queued_finding)
            .unwrap()
    );
    assert!(store.report_still_deliverable("b", &queued_answer).unwrap());
    assert!(store.report_still_deliverable("b", &parent_wake).unwrap());

    conn.execute("UPDATE sessions SET archived = 1 WHERE id = 'a'", [])
        .unwrap();
    store.archive_changed("a", true).unwrap();

    assert!(
        !store
            .report_still_deliverable("b", &queued_finding)
            .unwrap()
    );
    assert!(!store.report_still_deliverable("b", &queued_answer).unwrap());
    assert!(store.report_still_deliverable("b", &parent_wake).unwrap());

    let state_of = |delivery_id: &str| -> String {
        conn.query_row(
            "SELECT state FROM agent_batches WHERE delivery_id = ?1",
            [delivery_id],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert_eq!(state_of("team:a:queued-finding"), "superseded");
    assert_eq!(state_of("answer:team:b:q1"), "superseded");
    assert_eq!(
        state_of("team:a:already-delivered"),
        "accepted",
        "already-delivered transcript record must stay accepted"
    );
    assert_eq!(state_of("coord:parent:wake-1"), "accepted");

    conn.execute("UPDATE sessions SET archived = 0 WHERE id = 'a'", [])
        .unwrap();
    store.archive_changed("a", false).unwrap();
    assert!(
        !store
            .report_still_deliverable("b", &queued_finding)
            .unwrap()
    );
    assert!(!store.report_still_deliverable("b", &queued_answer).unwrap());
    assert!(matches!(
        store
            .team_read(&TeamReadQuery {
                viewer: "b",
                mode: AgentMode::Own,
                delivery_id: Some("team:a:queued-finding"),
                with_peer: None,
                filter_team: None,
                limit: 10,
                max_chars: 1200,
            })
            .unwrap(),
        TeamReadResult::NotFound
    ));
    let groups = store
        .team_groups_for("b", AgentMode::Own, None)
        .unwrap()
        .unwrap();
    let handoff_ids: Vec<&str> = groups[0]["handoffs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|h| h["deliveryId"].as_str())
        .collect();
    assert_eq!(handoff_ids, vec!["team:a:already-delivered"]);
}

#[test]
fn sanitize_unread_session_filters_undispatched_blocks_and_queue_while_keeping_delivered_history() {
    use minicode_protocol::sessions::{
        AgentMessage, AgentMessageKind, Block, Coordination, DeliveryPolicy, LatestTurn,
        QueuedMessage, Session, UserBlock,
    };
    use serde_json::{Map, json};
    use std::sync::Arc;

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

    let delivered_msg = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        coordination: Some(Coordination::Finding),
        policy: Some(DeliveryPolicy::Passive),
        from: "a".into(),
        to: "b".into(),
        delivery_id: Some("team:a:delivered".into()),
        body: "DELIVERED_HISTORY_BODY".into(),
        ..Default::default()
    };
    let in_prep_revoked = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        coordination: Some(Coordination::Finding),
        policy: Some(DeliveryPolicy::Passive),
        from: "a".into(),
        to: "b".into(),
        delivery_id: Some("team:a:in-prep-revoked".into()),
        body: "REVOKED_IN_PREP_BODY".into(),
        ..Default::default()
    };
    let in_prep_only = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        coordination: Some(Coordination::Finding),
        policy: Some(DeliveryPolicy::Wake),
        from: "a".into(),
        to: "b".into(),
        delivery_id: Some("team:a:in-prep-only".into()),
        body: "REVOKED_ONLY_IN_PREP_BODY".into(),
        ..Default::default()
    };
    let parent_wake = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Task,
        policy: Some(DeliveryPolicy::Wake),
        from: "parent".into(),
        to: "b".into(),
        delivery_id: Some("coord:parent:wake".into()),
        body: "SURVIVING_PARENT_WAKE".into(),
        ..Default::default()
    };
    let queued_revoked = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        coordination: Some(Coordination::Finding),
        policy: Some(DeliveryPolicy::Passive),
        from: "a".into(),
        to: "b".into(),
        delivery_id: Some("team:a:queued-revoked".into()),
        body: "REVOKED_QUEUED_BODY".into(),
        ..Default::default()
    };
    let queued_wake = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Task,
        policy: Some(DeliveryPolicy::Wake),
        from: "parent".into(),
        to: "b".into(),
        delivery_id: Some("coord:parent:queued-wake".into()),
        body: "SURVIVING_QUEUED_WAKE".into(),
        ..Default::default()
    };
    for (id, target, route, msg) in [
        ("team:a:delivered", "a", "team", &delivered_msg),
        ("team:a:in-prep-revoked", "a", "team", &in_prep_revoked),
        ("team:a:in-prep-only", "a", "team", &in_prep_only),
        ("coord:parent:wake", "parent", "linked", &parent_wake),
        ("team:a:queued-revoked", "a", "team", &queued_revoked),
        ("coord:parent:queued-wake", "parent", "linked", &queued_wake),
    ] {
        conn.execute(
            "INSERT INTO agent_batches \
             (delivery_id, watcher_id, target_id, kind, messages, state, policy, route) \
             VALUES (?1, 'b', ?2, 'coordination', ?3, 'accepted', 'passive', ?4)",
            rusqlite::params![id, target, json!([msg]).to_string(), route],
        )
        .unwrap();
    }
    conn.execute("UPDATE sessions SET archived = 1 WHERE id = 'a'", [])
        .unwrap();
    store.archive_changed("a", true).unwrap();

    let delivered_block = UserBlock {
        id: "u-delivered".into(),
        text: minicode_sessions::agents::reports::delivery_text(std::slice::from_ref(
            &delivered_msg,
        )),
        turn: Some(LatestTurn {
            run_id: "r-delivered".into(),
            dispatched_at: Some(100),
            ..Default::default()
        }),
        agent_messages: vec![delivered_msg],
        ..Default::default()
    };
    let mixed_in_prep = UserBlock {
        id: "u-mixed-prep".into(),
        text: minicode_sessions::agents::reports::delivery_text(&[
            in_prep_revoked.clone(),
            parent_wake.clone(),
        ]),
        turn: Some(LatestTurn {
            run_id: "r-mixed-prep".into(),
            ..Default::default()
        }),
        agent_messages: vec![in_prep_revoked, parent_wake],
        ..Default::default()
    };
    let only_in_prep = UserBlock {
        id: "u-only-prep".into(),
        text: minicode_sessions::agents::reports::delivery_text(std::slice::from_ref(
            &in_prep_only,
        )),
        turn: Some(LatestTurn {
            run_id: "r-only-prep".into(),
            ..Default::default()
        }),
        agent_messages: vec![in_prep_only],
        ..Default::default()
    };
    let queued_mixed = QueuedMessage {
        id: "q-mixed".into(),
        text: minicode_sessions::agents::reports::delivery_text(&[
            queued_revoked.clone(),
            queued_wake.clone(),
        ]),
        agent_messages: vec![queued_revoked, queued_wake],
        ..Default::default()
    };

    let mut session: Session = serde_json::from_value(json!({
        "id": "b",
        "harness": "claude",
        "model": "claude:sonnet-5",
        "modelSettings": {},
        "runtimeMode": "supervised",
        "title": "b",
        "cwd": "/repo"
    }))
    .unwrap();
    session.blocks = vec![
        Arc::new(Block::User(delivered_block)),
        Arc::new(Block::User(mixed_in_prep)),
        Arc::new(Block::User(only_in_prep)),
    ];
    session.queued_messages = vec![queued_mixed];
    assert!(crate::actions::needs_unread_sanitization(&session));
    crate::actions::sanitize_unread_session(&conn, &mut session).unwrap();

    let page = crate::actions::conversation_page(&session, &Map::new()).unwrap();
    let turns = page["turns"].as_array().unwrap();
    assert_eq!(
        turns.len(),
        2,
        "report-only revoked undispatched block must be omitted: {page}"
    );
    assert!(
        turns[0]["user"]["text"]
            .as_str()
            .unwrap()
            .contains("DELIVERED_HISTORY_BODY"),
        "already-delivered history must stay intact in ordinary turns: {page}"
    );
    let mixed_user = turns[1]["user"]["text"].as_str().unwrap();
    assert!(
        mixed_user.contains("SURVIVING_PARENT_WAKE")
            && !mixed_user.contains("REVOKED_IN_PREP_BODY"),
        "undispatched mixed block must strip revoked body in ordinary turns: {page}"
    );
    assert!(
        !page.to_string().contains("REVOKED_ONLY_IN_PREP_BODY")
            && !page.to_string().contains("REVOKED_QUEUED_BODY"),
        "ordinary turns must never leak revoked bodies: {page}"
    );

    let mut read_delivered = Map::new();
    read_delivered.insert("deliveryId".into(), json!("team:a:delivered"));
    let delivered_reply = crate::actions::conversation_page(&session, &read_delivered).unwrap();
    assert!(
        delivered_reply["text"]
            .as_str()
            .unwrap()
            .contains("DELIVERED_HISTORY_BODY")
    );

    let mut read_queued_wake = Map::new();
    read_queued_wake.insert("deliveryId".into(), json!("coord:parent:queued-wake"));
    let queued_reply = crate::actions::conversation_page(&session, &read_queued_wake).unwrap();
    let queued_text = queued_reply["text"].as_str().unwrap();
    assert!(
        queued_text.contains("SURVIVING_QUEUED_WAKE")
            && !queued_text.contains("REVOKED_QUEUED_BODY")
    );

    for revoked_id in [
        "team:a:in-prep-revoked",
        "team:a:in-prep-only",
        "team:a:queued-revoked",
    ] {
        let mut query = Map::new();
        query.insert("deliveryId".into(), json!(revoked_id));
        let err = crate::actions::conversation_page(&session, &query).unwrap_err();
        assert_eq!(err.code, minicode_protocol::agent::AgentErrorCode::NotFound);
    }
}

use super::*;
use minicode_protocol::AppId;
use minicode_protocol::sessions::Coordination;

fn host_session(id: &str, status: &str, session_patch: serde_json::Value) -> HostSession {
    let mut base = serde_json::json!({
        "projectId": "p",
        "app": "minicode",
        "revision": 1,
        "status": status,
        "createdAt": 0,
        "updatedAt": 0,
        "session": {
            "id": id,
            "harness": "claude",
            "model": "claude:sonnet-5",
            "modelSettings": {},
            "runtimeMode": "supervised",
            "title": id,
            "cwd": "/repo"
        }
    });
    if let (Some(dest), Some(patch)) = (base["session"].as_object_mut(), session_patch.as_object())
    {
        for (k, v) in patch {
            dest.insert(k.clone(), v.clone());
        }
    }
    serde_json::from_value(base).unwrap()
}

fn save_session(conn: &Connection, value: &HostSession) {
    conn.execute(
        "UPDATE sessions SET status = ?2, archived = ?3, body = ?4 WHERE id = ?1",
        params![
            value.session.id,
            match value.status {
                SessionStatus::Running => "running",
                SessionStatus::Interrupted => "interrupted",
                _ => "idle",
            },
            value.archived,
            serde_json::to_string(value).unwrap()
        ],
    )
    .unwrap();
}

#[test]
fn leaf_with_own_queued_wake_does_not_report_waiting_for_children() {
    let conn = conn(
        &[("parent", "orchestrate"), ("child", "off")],
        &[("child", "attached", Some("parent"))],
    );
    let leaf = host_session(
        "child",
        "idle",
        serde_json::json!({
            "parentSessionId": "parent",
            "queuedMessages": [{
                "id": "q1",
                "text": "Follow-up task",
                "attachments": [],
                "agentMessages": [{
                    "version": 1,
                    "kind": "task",
                    "from": "parent",
                    "to": "child",
                    "deliveryId": "coord:parent:req-1",
                    "requestId": "req-1",
                    "body": "Do the follow-up",
                    "policy": "wake"
                }]
            }]
        }),
    );
    save_session(&conn, &leaf);
    let store = AgentStore::new(&conn);
    let status = store.work_status(&leaf, false, "parent").unwrap();
    assert_eq!(status.state, "queued");
    assert_eq!(status.reason, "queued_assignment");
    assert_ne!(status.state, "waiting_for_children");
    assert!(!store.subtree_settled("child").unwrap());
}

#[test]
fn work_status_distinguishes_children_parent_input_paused_quota_stopped_and_idle() {
    let conn = conn(
        &[("parent", "orchestrate"), ("child", "off")],
        &[("child", "attached", Some("parent"))],
    );
    let store = AgentStore::new(&conn);

    let input_child = host_session(
        "child",
        "running",
        serde_json::json!({
            "parentSessionId": "parent",
            "pendingQuestion": {
                "requestId": "q1",
                "questions": []
            }
        }),
    );
    let waiting_input = store.work_status(&input_child, true, "parent").unwrap();
    assert_eq!(waiting_input.state, "waiting_for_input");
    assert_eq!(waiting_input.reason, "pending_question");

    let paused_uncertain = host_session(
        "child",
        "idle",
        serde_json::json!({
            "queueStatus": "paused",
            "uncertainQueueIds": ["q-uncertain"]
        }),
    );
    let uncertain = store
        .work_status(&paused_uncertain, false, "parent")
        .unwrap();
    assert_eq!(uncertain.state, "paused");
    assert_eq!(uncertain.reason, "uncertain_delivery");
    assert!(uncertain.next_action.contains("do not retry blindly"));

    let paused_refused = host_session(
        "child",
        "idle",
        serde_json::json!({
            "queueStatus": "paused",
            "queuePause": "refused"
        }),
    );
    let refused = store.work_status(&paused_refused, false, "parent").unwrap();
    assert_eq!(refused.state, "paused");
    assert_eq!(refused.reason, "queue_refused");

    let quota = host_session(
        "child",
        "idle",
        serde_json::json!({
            "usageLimit": { "resetsAt": 9999999999999_i64, "resumeAtReset": true }
        }),
    );
    let limited = store.work_status(&quota, false, "parent").unwrap();
    assert_eq!(limited.state, "quota_limited");
    assert_eq!(limited.reason, "quota_resume_scheduled");

    let stopped_user = host_session(
        "child",
        "idle",
        serde_json::json!({
            "blocks": [{
                "role": "user", "id": "u1", "text": "Go",
                "turn": { "runId": "r1", "state": "stopped", "stoppedBy": { "kind": "user" } }
            }]
        }),
    );
    let stopped = store.work_status(&stopped_user, false, "parent").unwrap();
    assert_eq!(stopped.state, "stopped");
    assert_eq!(stopped.reason, "stopped_by_user");

    let running_child = host_session(
        "child",
        "running",
        serde_json::json!({"parentSessionId": "parent"}),
    );
    save_session(&conn, &running_child);
    let idle_parent = host_session("parent", "idle", serde_json::json!({}));
    let waiting_children = store.work_status(&idle_parent, false, "parent").unwrap();
    assert_eq!(waiting_children.state, "waiting_for_children");
    assert_eq!(waiting_children.reason, "children_running");

    let settled_child = host_session(
        "child",
        "idle",
        serde_json::json!({"parentSessionId": "parent"}),
    );
    save_session(&conn, &settled_child);
    let mut store = AgentStore::new(&conn);
    let question = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Notice,
        coordination: Some(Coordination::Question),
        from: "child".into(),
        to: "parent".into(),
        delivery_id: Some("coord:child:ask-1".into()),
        question_id: Some("coord:child:ask-1".into()),
        request_id: Some("ask-1".into()),
        body: "Which target?".into(),
        policy: Some(DeliveryPolicy::Wake),
        ..Default::default()
    };
    store
        .enqueue_coordination(&question, "coord:child:ask-1", "r1")
        .unwrap();
    let waiting_parent_view = store.work_status(&settled_child, false, "parent").unwrap();
    assert_eq!(waiting_parent_view.state, "waiting_for_parent");
    assert_eq!(waiting_parent_view.reason, "open_question_to_parent");
    assert!(
        waiting_parent_view
            .next_action
            .contains("sessions answer --questionId coord:child:ask-1")
    );
    let waiting_self_view = store.work_status(&settled_child, false, "child").unwrap();
    assert_eq!(waiting_self_view.state, "waiting_for_parent");
    assert!(
        waiting_self_view
            .next_action
            .contains("Wait for your parent")
    );
}

#[test]
fn delivery_lookup_tracks_older_id_distinguishes_answered_and_enforces_direct_relationship() {
    let conn = conn(
        &[
            ("parent", "orchestrate"),
            ("child", "off"),
            ("sibling", "off"),
        ],
        &[
            ("child", "attached", Some("parent")),
            ("sibling", "attached", Some("parent")),
        ],
    );
    let parent_session = host_session("parent", "idle", serde_json::json!({}));
    let child_session = host_session(
        "child",
        "idle",
        serde_json::json!({"parentSessionId": "parent"}),
    );
    save_session(&conn, &parent_session);
    save_session(&conn, &child_session);

    let mut store = AgentStore::new(&conn);
    let ask = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Notice,
        coordination: Some(Coordination::Question),
        from: "child".into(),
        to: "parent".into(),
        delivery_id: Some("coord:child:q1".into()),
        question_id: Some("coord:child:q1".into()),
        request_id: Some("q1".into()),
        body: "PRIVATE_SECRET_BODY".into(),
        policy: Some(DeliveryPolicy::Wake),
        ..Default::default()
    };
    store
        .enqueue_coordination(&ask, "coord:child:q1", "r1")
        .unwrap();

    let later = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Notice,
        coordination: Some(Coordination::Finding),
        from: "child".into(),
        to: "parent".into(),
        delivery_id: Some("coord:child:later".into()),
        request_id: Some("later".into()),
        body: "Later update".into(),
        policy: Some(DeliveryPolicy::Passive),
        ..Default::default()
    };
    store
        .enqueue_coordination(&later, "coord:child:later", "r1")
        .unwrap();

    let accepted_block = serde_json::json!({
        "role": "user",
        "id": "u-parent-1",
        "acceptedAt": 200,
        "turn": { "runId": "parent-run-1", "acceptedAt": 200, "state": "running" },
        "agentMessages": [ask]
    });
    conn.execute(
        "INSERT INTO session_blocks(session_id, block_id, ord, revision, body) \
         VALUES ('parent', 'u-parent-1', 1, 1, ?1)",
        [accepted_block.to_string()],
    )
    .unwrap();

    let before_answer = store
        .inspect_delivery_by_id("coord:child:q1", "child", AppId::MINICODE)
        .unwrap()
        .expect("participant can inspect older delivery after later message");
    assert_eq!(before_answer["deliveryState"], "harnessAccepted");
    assert_eq!(before_answer["observingRunId"], "parent-run-1");
    assert_eq!(before_answer["answered"], false);
    assert_eq!(before_answer["reason"], "harness_accepted_awaiting_answer");
    assert!(before_answer.get("body").is_none());
    assert!(!before_answer.to_string().contains("PRIVATE_SECRET_BODY"));

    assert!(
        store
            .inspect_delivery_by_id("coord:child:q1", "sibling", AppId::MINICODE)
            .unwrap()
            .is_none(),
        "non-participant sibling must not see delivery"
    );

    let answer = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Notice,
        coordination: Some(Coordination::Answer),
        from: "parent".into(),
        to: "child".into(),
        delivery_id: Some("answer:coord:child:q1".into()),
        question_id: Some("coord:child:q1".into()),
        request_id: Some("ans-1".into()),
        body: "PRIVATE_ANSWER_BODY".into(),
        policy: Some(DeliveryPolicy::Wake),
        ..Default::default()
    };
    store
        .enqueue_coordination(&answer, "answer:coord:child:q1", "parent-run-1")
        .unwrap();

    let after_answer = store
        .inspect_delivery_by_id("coord:child:q1", "parent", AppId::MINICODE)
        .unwrap()
        .unwrap();
    assert_eq!(after_answer["deliveryState"], "harnessAccepted");
    assert_eq!(after_answer["answered"], true);
    assert_eq!(after_answer["reason"], "answered");
    assert_eq!(
        after_answer["answer"]["deliveryId"],
        "answer:coord:child:q1"
    );
    assert!(!after_answer.to_string().contains("PRIVATE_ANSWER_BODY"));

    let passive = store
        .inspect_delivery_by_id("coord:child:later", "child", AppId::MINICODE)
        .unwrap()
        .unwrap();
    assert_eq!(passive["deliveryState"], "stored");
    assert_eq!(passive["reason"], "passive_waiting_for_next_turn");
    let passive_next = passive["nextAction"].as_str().unwrap();
    assert!(
        passive_next.contains("will not be woken") && passive_next.contains("--mode passive"),
        "{passive_next}"
    );

    let (wake_reason, wake_next) = store
        .admission_hint_for_route(
            "parent",
            "coord:child:milestone",
            DeliveryPolicy::Wake,
            false,
            Route::Linked,
        )
        .unwrap();
    assert_eq!(wake_reason, "pending_delivery");
    assert!(wake_next.contains("wake the idle recipient"), "{wake_next}");

    let (passive_reason, passive_hint) = store
        .admission_hint_for_route(
            "parent",
            "coord:child:fyi",
            DeliveryPolicy::Passive,
            false,
            Route::Linked,
        )
        .unwrap();
    assert_eq!(passive_reason, "passive_waiting_for_next_turn");
    assert!(
        passive_hint.contains("will not be woken") && passive_hint.contains("--mode passive"),
        "{passive_hint}"
    );

    let (team_reason, team_hint) = store
        .admission_hint_for_route(
            "parent",
            "team:child:fyi",
            DeliveryPolicy::Passive,
            false,
            Route::Team,
        )
        .unwrap();
    assert_eq!(team_reason, "passive_waiting_for_next_turn");
    assert!(!team_hint.contains("--mode passive"), "{team_hint}");

    conn.execute(
        "UPDATE sessions SET app = 'minibot' WHERE id = 'parent'",
        [],
    )
    .unwrap();
    let (_, minibot_hint) = store
        .admission_hint_for_route(
            "parent",
            "coord:child:bot-fyi",
            DeliveryPolicy::Passive,
            false,
            Route::Linked,
        )
        .unwrap();
    assert!(!minibot_hint.contains("--mode passive"), "{minibot_hint}");
    conn.execute(
        "UPDATE sessions SET app = 'minicode' WHERE id = 'parent'",
        [],
    )
    .unwrap();

    conn.execute("UPDATE sessions SET archived = 1 WHERE id = 'child'", [])
        .unwrap();
    assert!(
        store
            .inspect_delivery_by_id("coord:child:q1", "parent", AppId::MINICODE)
            .unwrap()
            .is_none(),
        "archived relationship must fail closed"
    );
}

#[test]
fn recovery_summary_stays_compact_and_marks_checkpoint_as_edit_undo_state() {
    let conn = conn(
        &[("parent", "orchestrate"), ("child", "off")],
        &[("child", "attached", Some("parent"))],
    );
    let mut child: HostSession = serde_json::from_value(serde_json::json!({
        "projectId": "p",
        "app": "minicode",
        "revision": 1,
        "status": "idle",
        "createdAt": 0,
        "updatedAt": 0,
        "checkpoint": {
            "revision": "rev-7",
            "captureState": "complete",
            "sharedTurn": false,
            "files": [{
                "path": "/repo/src/lib.rs",
                "relative": "src/lib.rs",
                "status": "modified",
                "additions": 2,
                "deletions": 1,
                "exact": true,
                "undoable": true
            }]
        },
        "session": {
            "id": "child",
            "harness": "claude",
            "model": "claude:sonnet-5",
            "modelSettings": {},
            "runtimeMode": "supervised",
            "title": "Worker",
            "cwd": "/repo",
            "parentSessionId": "parent",
            "blocks": [{
                "role": "user",
                "id": "u1",
                "text": "Run review",
                "turn": {
                    "runId": "run-1",
                    "state": "settled",
                    "endedAt": 500,
                    "provenance": {
                        "initiatedBy": { "kind": "agent", "sessionId": "parent" },
                        "exchangeId": "u1",
                        "task": {
                            "senderSessionId": "parent",
                            "requestId": "task-1",
                            "generation": 1
                        }
                    }
                }
            }]
        }
    }))
    .unwrap();
    child.session.usage_limit = Some(minicode_protocol::sessions::UsageLimit {
        resets_at: Some(9_000_000_000_000),
        resume_at_reset: false,
        rotation_error: None,
        account_block: None,
    });
    save_session(&conn, &child);
    let outcome = serde_json::json!([{
        "version": 1,
        "kind": "outcome",
        "from": "child",
        "to": "parent",
        "deliveryId": "child:u1:outcome:parent",
        "requestId": "task-1",
        "status": "settled",
        "body": "VERY_LONG_PREVIOUS_RESULT_BODY_SHOULD_NOT_DUPLICATE"
    }]);
    conn.execute(
        "INSERT INTO agent_batches(delivery_id, watcher_id, target_id, anchor_id, kind, messages, state, policy, route) \
         VALUES ('child:u1:outcome:parent', 'parent', 'child', 'u1', 'outcome', ?1, 'pending', 'wake', 'watch')",
        [outcome.to_string()],
    )
    .unwrap();

    let inspected = AgentStore::new(&conn).inspection(&child, "parent").unwrap();
    let summary = &inspected["recoverySummary"];
    assert_eq!(summary["workState"], "quota_limited");
    assert_eq!(summary["assignments"]["latest"]["requestId"], "task-1");
    assert_eq!(summary["editCheckpoint"]["kind"], "edit_undo_state");
    assert_eq!(summary["editCheckpoint"]["revision"], "rev-7");
    assert_eq!(summary["editCheckpoint"]["fileCount"], 1);
    assert_eq!(
        summary["previousResultRef"]["deliveryId"],
        "child:u1:outcome:parent"
    );
    assert!(
        !summary
            .to_string()
            .contains("VERY_LONG_PREVIOUS_RESULT_BODY_SHOULD_NOT_DUPLICATE"),
        "recoverySummary must not duplicate previousResult body"
    );
}

#[test]
fn a_thousand_accumulated_children_and_pending_outcomes_stay_fast_and_accurate() {
    let conn = conn(&[("parent", "orchestrate")], &[]);
    let parent = host_session("parent", "idle", serde_json::json!({}));
    save_session(&conn, &parent);
    let body = "x".repeat(2_000);
    {
        let mut insert_session = conn
            .prepare(
                "INSERT INTO sessions (id, project_id, app, status, revision, created_at, \
                 updated_at, title, harness, archived, has_user_message, needs_input, \
                 turn_block_id, turn_run_id, turn_state, body) \
                 VALUES (?1, 'p', 'minicode', 'idle', 1, 0, ?2, ?1, 'claude', 0, 1, 0, \
                 'u1', ?3, 'settled', ?4)",
            )
            .unwrap();
        let mut insert_creation = conn
            .prepare(
                "INSERT INTO agent_creations (session_id, creator_id, creator_harness, parent_id, \
                 kind, depth, may_orchestrate, reports_at_creation) \
                 VALUES (?1, 'parent', 'claude', 'parent', 'attached', 1, 0, 1)",
            )
            .unwrap();
        let mut insert_watch = conn
            .prepare(
                "INSERT INTO agent_watches (watcher_id, session_id, creation, revision) \
                 VALUES ('parent', ?1, 1, 1)",
            )
            .unwrap();
        let mut insert_batch = conn
            .prepare(
                "INSERT INTO agent_batches (delivery_id, watcher_id, target_id, anchor_id, kind, \
                 messages, state, wake, policy, route, created_at, updated_at) \
                 VALUES (?1, 'parent', ?2, 'u1', 'outcome', ?3, 'pending', 0, 'wake', 'watch', 1000, 1000)",
            )
            .unwrap();
        for i in 0..1_000 {
            let cid = format!("child-{i:04}");
            let run_id = format!("run-{i:04}");
            let did = format!("out-{i:04}");
            let session_json = serde_json::json!({
                "projectId": "p",
                "app": "minicode",
                "revision": 1,
                "status": "idle",
                "createdAt": 0,
                "updatedAt": 1000 + i,
                "session": {
                    "id": cid,
                    "parentSessionId": "parent",
                    "harness": "claude",
                    "model": "claude:sonnet-5",
                    "modelSettings": {},
                    "runtimeMode": "supervised",
                    "title": cid,
                    "cwd": "/repo",
                }
            })
            .to_string();
            insert_session
                .execute(params![cid, 1000 + i as i64, run_id, session_json])
                .unwrap();
            insert_creation.execute([&cid]).unwrap();
            insert_watch.execute([&cid]).unwrap();
            let msg = serde_json::json!([{
                "version": 1,
                "kind": "outcome",
                "from": cid,
                "to": "parent",
                "deliveryId": did,
                "attemptId": run_id,
                "status": "settled",
                "policy": "wake",
                "body": body,
            }])
            .to_string();
            insert_batch.execute(params![did, cid, msg]).unwrap();
        }
    }

    let mut store = AgentStore::new(&conn);
    let t_reeval = std::time::Instant::now();
    let changed = store.reevaluate().unwrap();
    let reeval_ms = t_reeval.elapsed().as_millis();
    assert!(!changed);

    let t_watchers = std::time::Instant::now();
    let watchers = store.pending_watchers().unwrap();
    let watchers_ms = t_watchers.elapsed().as_millis();
    assert_eq!(watchers, ["parent"]);

    let t_deliverable = std::time::Instant::now();
    let deliverable = store.deliverable("parent", &|_| false).unwrap();
    let deliverable_ms = t_deliverable.elapsed().as_millis();
    assert_eq!(deliverable.len(), 1_000);
    assert_eq!(deliverable[0].delivery_id, "out-0000");
    assert_eq!(deliverable[999].delivery_id, "out-0999");

    let t_status = std::time::Instant::now();
    let status = store.work_status(&parent, false, "parent").unwrap();
    let status_ms = t_status.elapsed().as_millis();
    assert_eq!(status.state, "queued");
    assert_eq!(status.reason, "queued_report");

    let t_inspect = std::time::Instant::now();
    let inspected = store.inspection(&parent, "parent").unwrap();
    let inspect_ms = t_inspect.elapsed().as_millis();
    assert_eq!(inspected["recoverySummary"]["workState"], "queued");
    assert!(
        inspected["recoverySummary"]["blockers"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.children("parent").unwrap().len(), 1_000);
    eprintln!(
        "scale_store_1000: reeval_ms={reeval_ms} watchers_ms={watchers_ms} \
         deliverable_ms={deliverable_ms} status_ms={status_ms} inspect_ms={inspect_ms}"
    );
}

#[test]
fn a_remote_outcome_stays_deliverable_when_another_session_saves_first() {
    let mut conn = conn(&[("parent", "orchestrate")], &[]);
    let outcome = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Outcome,
        from: "remote-child".into(),
        to: "parent".into(),
        delivery_id: Some("remote:remote-child:turn".into()),
        body: "Finished".into(),
        ..Default::default()
    };
    let tx = conn.transaction().unwrap();
    assert!(
        crate::ledger::enqueue_remote_outcome(
            &tx,
            "remote:remote-child:turn",
            "parent",
            "remote-child",
            "turn",
            &outcome,
        )
        .unwrap()
    );
    tx.commit().unwrap();

    let mut store = AgentStore::new(&conn);
    store.reevaluate().unwrap();

    let ready = store.deliverable("parent", &|_| false).unwrap();
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].delivery_id, "remote:remote-child:turn");
}

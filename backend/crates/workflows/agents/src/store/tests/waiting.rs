use super::*;
use serde_json::json;

fn family() -> Connection {
    let conn = conn(
        &[
            ("parent", "orchestrate"),
            ("a", "off"),
            ("b", "off"),
            ("c", "off"),
        ],
        &[
            ("a", "attached", Some("parent")),
            ("b", "attached", Some("parent")),
            ("c", "attached", Some("parent")),
        ],
    );
    for id in ["a", "b", "c"] {
        let mut value = turn("idle", json!([]));
        value.session.id = id.into();
        value.session.parent_session_id = Some("parent".into());
        conn.execute(
            "UPDATE sessions SET body=?1 WHERE id=?2",
            params![json!(value).to_string(), id],
        )
        .unwrap();
    }
    conn
}

#[test]
fn unrelated_saves_never_decode_another_prerequisites_history() {
    check_history_scope("c", "settled");
}

#[test]
fn a_running_prerequisite_never_decodes_history_on_progress() {
    check_history_scope("a", "running");
}

fn check_history_scope(saved: &str, state: &str) {
    let conn = family();
    let mut store = AgentStore::new(&conn);
    admitted(&mut store, "a", "first", &[]);
    admitted(&mut store, "b", "dependent", &["a"]);
    conn.execute(
        "UPDATE sessions SET body=json_set(body,'$.session.backgroundAgents',1) WHERE id='a'",
        [],
    )
    .unwrap();
    finish(&mut store, "a", "first", state, 1);
    let value = SessionStore::find(&conn, saved).unwrap().unwrap();
    conn.execute("INSERT INTO session_blocks(session_id,block_id,ord,revision,body) VALUES('a','trap',0,1,'{}')",[]).unwrap();
    assert!(SessionStore::find(&conn, "a").is_err());
    store
        .on_session_saved(&value, None, None, false)
        .expect("a save outside the terminal dependency must not decode its history");
    assert!(store.waiting("b").unwrap().is_some());
}

fn task(id: &str, request: &str) -> AgentMessage {
    AgentMessage {
        version: 1,
        kind: AgentMessageKind::Task,
        from: "parent".into(),
        to: id.into(),
        request_id: Some(request.into()),
        delivery_id: Some(request.into()),
        queue_after_turn: true,
        policy: Some(DeliveryPolicy::Wake),
        body: format!("Do {request}"),
        ..Default::default()
    }
}

fn admitted(store: &mut AgentStore<'_>, id: &str, request: &str, after: &[&str]) {
    let bound = after
        .iter()
        .map(|source| store.bind("parent", source).unwrap().unwrap())
        .collect();
    store
        .admit_after(task(id, request), request, bound)
        .unwrap();
}

fn finish(store: &mut AgentStore<'_>, id: &str, request: &str, state: &str, at: i64) {
    let mut provenance = task_provenance();
    provenance["task"]["requestId"] = json!(request);
    let mut turn = record(&format!("r{at}"), state, provenance);
    if state == "owner-stop" {
        turn["state"] = json!("stopped");
        turn["stoppedBy"] = json!({"kind":"agent","sessionId":"parent"});
    }
    if state == "stopped" {
        turn["stoppedBy"] = json!({"kind":"user"});
    }
    if state == "interrupted" {
        turn["quota"] = json!({"reason":"usageLimit"});
    }
    let anchor = format!("u{at}");
    let block = json!({"role":"user","id":anchor,"text":"Task","startedAt":at,"turn":turn,"agentMessages":[task(id,request)]});
    for (ord, row) in [
        (at * 2, block),
        (
            at * 2 + 1,
            said(&format!("answer{at}"), &format!("reply {request}")),
        ),
    ] {
        store.conn.execute("INSERT INTO session_blocks(session_id,block_id,ord,revision,body) VALUES(?1,?2,?3,1,?4)",params![id,row["id"].as_str(),ord,row.to_string()]).unwrap();
    }
    store
        .conn
        .execute(
            "UPDATE sessions SET turn_block_id=?1,turn_state=?2 WHERE id=?3",
            params![anchor, turn["state"].as_str(), id],
        )
        .unwrap();
    store.set_one(request, BatchState::Accepted).unwrap();
    store.dependency_changed(id).unwrap();
}

fn pending(store: &AgentStore<'_>, id: &str) -> Vec<String> {
    store
        .deliverable(id, &|_| false)
        .unwrap()
        .into_iter()
        .map(|r| r.delivery_id)
        .collect()
}

#[test]
fn the_admitted_assignment_is_bound_even_if_a_second_one_queues() {
    let conn = family();
    let mut store = AgentStore::new(&conn);
    admitted(&mut store, "a", "first", &[]);
    admitted(&mut store, "b", "depends-first", &["a"]);
    admitted(&mut store, "a", "second", &[]);
    admitted(&mut store, "c", "depends-second", &["a"]);
    finish(&mut store, "a", "first", "settled", 1);
    assert_eq!(pending(&store, "b"), ["depends-first"]);
    assert!(pending(&store, "c").is_empty());
    store.reconcile_boot().unwrap();
    let packet = store.claim("b", &["depends-first".into()], None).unwrap();
    assert_eq!(packet[0].messages[0].body, "reply first");
    assert_eq!(packet[0].messages[1].body, "Do depends-first");
    store.reconcile_boot().unwrap();
    assert_eq!(pending(&store, "b"), ["depends-first"]);
    store
        .set_one("depends-first", BatchState::Accepted)
        .unwrap();
    finish(&mut store, "a", "second", "settled", 2);
    store.reconcile_boot().unwrap();
    assert!(pending(&store, "b").is_empty());
    assert_eq!(pending(&store, "c"), ["depends-second"]);
}

#[test]
fn failure_and_stop_latch_even_if_a_later_attempt_succeeds() {
    for state in ["stopped", "failed"] {
        let conn = family();
        let mut store = AgentStore::new(&conn);
        admitted(&mut store, "a", "first", &[]);
        admitted(&mut store, "b", "dependent", &["a"]);
        finish(&mut store, "a", "first", state, 1);
        assert!(store.bind("parent", "a").unwrap().unwrap().blocked());
        finish(&mut store, "a", "first", "settled", 2);
        admitted(&mut store, "a", "later", &[]);
        finish(&mut store, "a", "later", "settled", 3);
        store.reconcile_boot().unwrap();
        assert_eq!(pending(&store, "parent"), ["blocked:dependent"]);
        assert!(pending(&store, "b").is_empty());
        let mut held = store.waiting("b").unwrap().unwrap();
        held.task.body = format!("Override\n\n{}", held.task.body);
        store.promote(&held).unwrap();
        assert!(pending(&store, "parent").is_empty());
        let packet = store.claim("b", &["dependent".into()], None).unwrap();
        assert_eq!(
            packet[0].messages.last().unwrap().body,
            "Override\n\nDo dependent"
        );
    }
}

#[test]
fn stale_stop_reservation_cannot_consume_a_later_blocker() {
    let conn = family();
    let mut store = AgentStore::new(&conn);
    admitted(&mut store, "a", "first", &[]);
    admitted(&mut store, "b", "dependent", &["a"]);
    let signature = crate::receipts::signature(
        minicode_protocol::AppId::MINICODE,
        "sessions.stop",
        json!({"sessionId":"a"}).as_object().unwrap(),
    );
    conn.execute(
        "INSERT INTO agent_receipts(session_id,request_id,signature) VALUES('parent','old',?1)",
        [signature],
    )
    .unwrap();
    store.reconcile_boot().unwrap();
    finish(&mut store, "a", "first", "owner-stop", 1);
    assert_eq!(pending(&store, "parent"), ["blocked:dependent"]);
}

#[test]
fn only_a_stop_that_can_return_the_blocker_suppresses_its_wake() {
    for (command, returned) in [
        ("sessions.stop", true),
        ("sessions.stop", false),
        ("sessions.pause", false),
    ] {
        let conn = family();
        let mut store = AgentStore::new(&conn);
        admitted(&mut store, "a", "first", &[]);
        admitted(&mut store, "b", "dependent", &["a"]);
        let input = if command == "sessions.stop" {
            json!({"sessionId":"a"})
        } else {
            json!({})
        };
        let signature = crate::receipts::signature(
            minicode_protocol::AppId::MINICODE,
            command,
            input.as_object().unwrap(),
        );
        conn.execute("INSERT INTO agent_receipts(session_id,request_id,signature) VALUES('parent','request',?1)",[signature]).unwrap();
        if command == "sessions.stop" {
            store
                .block_references("parent", "a", "request", Some("first"))
                .unwrap();
            store
                .block_references("parent", "a", "other", Some("first"))
                .unwrap();
        }
        finish(&mut store, "a", "first", "owner-stop", 1);
        assert!(
            store
                .finish_stop(Some(("parent", "other")), true)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            pending(&store, "parent").is_empty(),
            command == "sessions.stop"
        );
        if returned {
            let blocked = store
                .finish_stop(Some(("parent", "request")), true)
                .unwrap();
            assert_eq!(
                blocked,
                [json!({"sessionId":"b","deliveryId":"dependent","prerequisite":"a"})]
            );
        }
        store.reconcile_boot().unwrap();
        store.reconcile_boot().unwrap();
        if returned {
            assert!(pending(&store, "parent").is_empty());
        } else {
            assert_eq!(pending(&store, "parent"), ["blocked:dependent"]);
        }
    }
}

#[test]
fn failed_stop_completion_wakes_the_owner_without_waiting_for_a_restart() {
    let conn = family();
    let mut store = AgentStore::new(&conn);
    admitted(&mut store, "a", "first", &[]);
    admitted(&mut store, "b", "dependent", &["a"]);
    store
        .block_references("parent", "a", "actual", Some("first"))
        .unwrap();
    finish(&mut store, "a", "first", "owner-stop", 1);
    assert!(pending(&store, "parent").is_empty());
    assert!(
        store
            .finish_stop(Some(("parent", "other")), true)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .finish_stop(Some(("parent", "actual")), false)
            .unwrap()
            .is_empty()
    );
    assert_eq!(pending(&store, "parent"), ["blocked:dependent"]);
    store.reconcile_boot().unwrap();
    assert_eq!(pending(&store, "parent"), ["blocked:dependent"]);
}

#[test]
fn quota_then_success_releases_a_chain_or_a_drop_blocks_it_once() {
    for drop_middle in [false, true] {
        let conn = family();
        let mut store = AgentStore::new(&conn);
        admitted(&mut store, "a", "first", &[]);
        admitted(&mut store, "b", "middle", &["a"]);
        admitted(&mut store, "c", "last", &["b"]);
        finish(&mut store, "a", "first", "interrupted", 1);
        assert!(pending(&store, "b").is_empty());
        assert!(pending(&store, "parent").is_empty());
        if drop_middle {
            assert_eq!(
                store
                    .drop_waiting("parent", "b", "middle", "drop")
                    .unwrap()
                    .as_deref(),
                Some("middle")
            );
            let blocked = store.finish_stop(Some(("parent", "drop")), true).unwrap();
            assert_eq!(blocked[0]["deliveryId"], "last");
            assert!(
                store
                    .finish_stop(Some(("parent", "drop")), true)
                    .unwrap()
                    .is_empty()
            );
        }
        finish(&mut store, "a", "first", "settled", 2);
        if !drop_middle {
            assert_eq!(pending(&store, "b"), ["middle"]);
            finish(&mut store, "b", "middle", "settled", 3);
            assert_eq!(pending(&store, "c"), ["last"]);
        } else {
            assert!(pending(&store, "b").is_empty());
            assert!(pending(&store, "c").is_empty());
            assert!(pending(&store, "parent").is_empty());
        }
    }
}

#[test]
fn discard_archive_or_deletion_of_a_prerequisite_wakes_the_parent_once() {
    for cause in ["discard", "archive", "delete"] {
        let conn = family();
        let mut store = AgentStore::new(&conn);
        admitted(&mut store, "a", "first", &[]);
        admitted(&mut store, "b", "next", &["a"]);
        match cause {
            "discard" => {
                store.set_one("first", BatchState::Accepted).unwrap();
                store.mark_discarded(&[task("a", "first")]).unwrap();
            }
            "archive" => {
                conn.execute("UPDATE sessions SET archived=1,body=json_set(body,'$.archived',json('true')) WHERE id='a'",[]).unwrap();
                store.archive_changed("a", true).unwrap();
            }
            _ => {
                conn.execute("DELETE FROM sessions WHERE id='a'", [])
                    .unwrap();
                store.dependency_changed("a").unwrap();
            }
        }
        store.reevaluate().unwrap();
        store.reconcile_boot().unwrap();
        assert_eq!(pending(&store, "parent"), ["blocked:next"], "{cause}");
        assert!(pending(&store, "b").is_empty());
    }
}

#[test]
fn unrelated_work_on_a_busy_recipient_neither_releases_nor_replaces_its_wait() {
    let conn = family();
    let mut store = AgentStore::new(&conn);
    admitted(&mut store, "a", "first", &[]);
    admitted(&mut store, "b", "current", &[]);
    finish(&mut store, "b", "current", "running", 1);
    admitted(&mut store, "b", "later", &["a"]);
    let mut note = task("b", "aside");
    note.kind = AgentMessageKind::Message;
    note.queue_after_turn = false;
    store
        .enqueue_coordination(&note, "aside", "another-run")
        .unwrap();
    assert_eq!(pending(&store, "b"), ["aside"]);
    store
        .set_state(&["aside".into()], BatchState::Accepted)
        .unwrap();
    assert_eq!(store.waiting("b").unwrap().unwrap().delivery, "later");
    store
        .conn
        .execute(
            "UPDATE sessions SET body=json_set(body,'$.session.backgroundAgents',1) WHERE id='a'",
            [],
        )
        .unwrap();
    finish(&mut store, "a", "first", "settled", 1);
    assert!(pending(&store, "b").is_empty());
    store
        .conn
        .execute(
            "UPDATE sessions SET body=json_set(body,'$.session.backgroundAgents',0) WHERE id='a'",
            [],
        )
        .unwrap();
    store.dependency_changed("a").unwrap();
    assert_eq!(pending(&store, "b"), ["later"]);
    assert!(
        store
            .drop_waiting("parent", "b", "later", "drop")
            .unwrap()
            .is_none()
    );
    store.reconcile_boot().unwrap();
    assert_eq!(pending(&store, "b"), ["later"]);
}

#[test]
fn copies_follow_the_requested_order_and_share_only_the_recipients_page() {
    let conn = family();
    let mut store = AgentStore::new(&conn);
    for id in ["a", "b"] {
        admitted(&mut store, id, id, &[]);
        finish(&mut store, id, id, "settled", 1);
    }
    admitted(&mut store, "c", "joint", &["b", "a"]);
    let packet = store.claim("c", &["joint".into()], None).unwrap();
    let messages = &packet[0].messages;
    assert_eq!(
        messages.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
        ["reply b", "reply a", "Do joint"]
    );
    assert_eq!(
        messages
            .iter()
            .filter_map(|m| m.delivery_id.as_deref())
            .collect::<Vec<_>>(),
        ["joint"]
    );
    assert!(messages.iter().all(|m| m.to == "c"));
}

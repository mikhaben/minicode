use super::*;
use minicode_protocol::sessions::Coordination;

#[test]
fn a_stop_still_wakes_the_watcher_that_did_not_request_it() {
    let conn = watched_child("u", "stopped");
    conn.execute_batch("INSERT INTO sessions(id,project_id,app,status,revision,created_at,updated_at,title,harness,archived,has_user_message,needs_input,body)
        VALUES ('other','p','minicode','idle',1,0,0,'','claude',0,0,0,'{\"agentMode\":\"operator\"}');
        INSERT INTO agent_watches(watcher_id,session_id,creation,revision) VALUES ('other','child',0,1)").unwrap();
    let mut store = AgentStore::new(&conn);
    let mut outcome = outcome_message(&child_with_user_turn("stopped"), "u2", TurnState::Stopped);
    outcome.message.stopped_by = Some(Actor::agent("parent"));
    store
        .enqueue_outcome("child", &outcome, "u", false)
        .unwrap();
    for (watcher, passive) in [("parent", true), ("other", false)] {
        let reports = store.deliverable(watcher, &|_| false).unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].passive, passive);
        assert_eq!(
            reports[0].messages[0].policy == Some(DeliveryPolicy::Passive),
            passive
        );
    }
}

#[test]
fn a_large_routine_result_makes_room_for_a_question_and_remains_readable_in_full() {
    let conn = watched_child("u", "settled");
    let mut store = AgentStore::new(&conn);
    let result = AgentMessage {
        kind: AgentMessageKind::Outcome,
        status: Some(AgentMessageStatus::Settled),
        coordination: None,
        ..message("result", Coordination::Question, "é&".repeat(7_500))
    };
    let question = message("ask", Coordination::Question, "x".repeat(230_000));
    for entry in [&result, &question] {
        store
            .enqueue_coordination(entry, entry.delivery_id.as_deref().unwrap(), "run")
            .unwrap();
    }
    let packet = store
        .claim("parent", &["result".into(), "ask".into()], None)
        .unwrap();
    assert_eq!(packet.len(), 2);
    let messages: Vec<_> = packet
        .into_iter()
        .flat_map(|report| report.messages)
        .collect();
    let mut session = turn(
        "idle",
        serde_json::json!([{"role":"user","id":"u","text":"short","agentMessages":messages}]),
    )
    .session;
    session.id = "parent".into();
    let mut read = String::new();
    let mut offset = 0;
    loop {
        let args = serde_json::json!({"deliveryId":"result","offset":offset,"maxChars":6000});
        let page = crate::actions::conversation_page(&session, args.as_object().unwrap()).unwrap();
        read.push_str(page["text"].as_str().unwrap());
        let Some(next) = page["nextOffset"].as_u64() else {
            break;
        };
        offset = next;
    }
    assert_eq!(
        read,
        minicode_transcript::agent_app::agent_turn_text(&messages)
    );
}

#[test]
fn an_overflowing_routine_prefix_shrinks_together_to_reach_the_question() {
    let conn = watched_child("u", "settled");
    let mut store = AgentStore::new(&conn);
    let mut ids = Vec::new();
    for at in 0..5 {
        let id = format!("result-{at}");
        let result = AgentMessage {
            kind: AgentMessageKind::Outcome,
            status: Some(AgentMessageStatus::Settled),
            coordination: None,
            ..message(&id, Coordination::Question, "&".repeat(15_000))
        };
        store.enqueue_coordination(&result, &id, "run").unwrap();
        ids.push(id);
    }
    let ask = message("ask", Coordination::Question, "DECIDE".into());
    store.enqueue_coordination(&ask, "ask", "run").unwrap();
    ids.push("ask".into());
    let packet = store.claim("parent", &ids, None).unwrap();
    let rendered = minicode_sessions::agents::reports::delivery_text(
        &packet
            .into_iter()
            .flat_map(|report| report.messages)
            .collect::<Vec<_>>(),
    );
    assert!(rendered.contains("DECIDE") && rendered.contains("sessions read"));
    assert!(rendered.chars().count() <= 256_000);
}

#[test]
fn closing_needs_a_waiting_receipt_and_no_real_wake_even_after_restart() {
    use minicode_transcript::agent_app::{BatchPart, agent_batch_text};
    use serde_json::json;
    for (part, early) in [
        (BatchPart::More, true),
        (BatchPart::More, false),
        (BatchPart::Later, false),
    ] {
        let conn = watched_child("u", "settled");
        let mut store = AgentStore::new(&conn);
        let first = message("part", Coordination::Question, "First".into());
        let next = message("next", Coordination::Question, "Next".into());
        let passive = message("fyi", Coordination::Finding, "FYI".into());
        let block = json!({"role":"user","id":"start","text":agent_batch_text(std::slice::from_ref(&first),part),"dispatchedAt":1,"agentMessages":[first]});
        let mut parent = turn("idle", json!([]));
        parent.session.id = "parent".into();
        conn.execute(
            "UPDATE sessions SET body=?1 WHERE id='parent'",
            [json!(parent).to_string()],
        )
        .unwrap();
        let write = |store: &mut AgentStore<'_>, block: serde_json::Value| {
            conn.execute("INSERT OR REPLACE INTO session_blocks(session_id,block_id,ord,revision,body) VALUES ('parent',?1,?2,1,?3)", params![block["id"].as_str(),if block["id"]=="start"{1}else{2},block.to_string()]).unwrap();
            let saved = SessionStore::find(&conn, "parent").unwrap().unwrap();
            store.on_session_saved(&saved, None, None, false).unwrap();
        };
        let closes = |store: &AgentStore<'_>| {
            store
                .deliverable("parent", &|_| false)
                .unwrap()
                .iter()
                .filter(|r| r.delivery_id == "close:part")
                .count()
        };
        store.enqueue_coordination(&next, "next", "run").unwrap();
        store.enqueue_coordination(&passive, "fyi", "run").unwrap();
        write(&mut store, block.clone());
        if early {
            store.set_one("next", BatchState::Closed).unwrap();
            store.reconcile_boot().unwrap();
        }
        assert_eq!(closes(&store), 0);
        let mut accepted = block;
        accepted["acceptedAt"] = json!(2);
        write(&mut store, accepted);
        if !early {
            assert_eq!(closes(&store), 0);
            store.set_one("next", BatchState::Closed).unwrap();
        }
        store.reconcile_boot().unwrap();
        assert_eq!(closes(&store), usize::from(part == BatchPart::More));
        if part == BatchPart::More {
            let claimed = store.claim("parent", &["close:part".into()], None).unwrap();
            let closing = &claimed[0].messages[0];
            store.reconcile_boot().unwrap();
            assert_eq!(closes(&store), 1);
            store.set_one("close:part", BatchState::Accepted).unwrap();
            assert!(store.close_due("parent", "close:part").unwrap());
            assert!(store.uncertain_report("parent", closing).unwrap());
            assert!(!store.exists("uncertain:close:part").unwrap());
            assert!(!store.resolve_report("parent", closing, false).unwrap());
            assert_eq!(closes(&store), 1);
            store.set_one("close:part", BatchState::Accepted).unwrap();
            let revived = message("revived", Coordination::Question, "A new wake".into());
            store
                .enqueue_coordination(&revived, "revived", "run")
                .unwrap();
            assert!(!store.close_due("parent", "close:part").unwrap());
            assert!(!store.uncertain_report("parent", closing).unwrap());
            let saved = SessionStore::find(&conn, "parent").unwrap().unwrap();
            store.on_session_saved(&saved, None, None, false).unwrap();
            store.set_one("revived", BatchState::Closed).unwrap();
            store.reevaluate().unwrap();
            assert_eq!(closes(&store), 1);
            if early {
                store
                    .claim("parent", &["close:part".into()], Some("offered"))
                    .unwrap();
                write(
                    &mut store,
                    json!({"role":"user","id":"offered","text":"Follow up","actor":{"kind":"daemon"},"turn":{"runId":"offered","state":"interrupted","dispatchedAt":3}}),
                );
                store.reconcile_boot().unwrap();
                store.reconcile_boot().unwrap();
                assert_eq!(closes(&store), 0);
                assert_eq!(
                    conn.query_row(
                        "SELECT state FROM agent_batches WHERE delivery_id='close:part'",
                        [],
                        |row| row.get::<_, String>(0)
                    )
                    .unwrap(),
                    "uncertain"
                );
                continue;
            }
            write(
                &mut store,
                json!({"role":"user","id":"owner","text":"Move on","actor":{"kind":"user"},"turn":{"runId":"next","state":"settled"}}),
            );
            assert!(!store.close_due("parent", "close:part").unwrap());
        }
    }
}

fn message(id: &str, kind: Coordination, body: String) -> AgentMessage {
    AgentMessage {
        version: 1,
        kind: AgentMessageKind::Notice,
        coordination: Some(kind),
        from: "child".into(),
        to: "parent".into(),
        request_id: Some(id.into()),
        delivery_id: Some(id.into()),
        question_id: (kind == Coordination::Question).then(|| id.into()),
        body,
        policy: Some(if kind == Coordination::Finding {
            DeliveryPolicy::Passive
        } else {
            DeliveryPolicy::Wake
        }),
        ..Default::default()
    }
}

#[test]
fn large_questions_are_claimed_in_deliverable_order_for_queue_and_context() {
    for offered in [None, Some("recovered")] {
        let conn = watched_child("u", "settled");
        let mut store = AgentStore::new(&conn);
        for id in ["first", "second"] {
            store
                .enqueue_coordination(
                    &message(id, Coordination::Question, "x".repeat(140_000)),
                    id,
                    "run",
                )
                .unwrap();
        }
        let ids = vec!["first".to_owned(), "second".to_owned()];
        let first = store.claim("parent", &ids, offered).unwrap();
        assert_eq!(
            first
                .iter()
                .map(|r| r.delivery_id.as_str())
                .collect::<Vec<_>>(),
            ["first"]
        );
        let rest = store.claim("parent", &ids, offered).unwrap();
        assert_eq!(
            rest.iter()
                .map(|r| r.delivery_id.as_str())
                .collect::<Vec<_>>(),
            ["second"]
        );
    }
}

#[test]
fn an_outcome_waits_when_prompt_capacity_leaves_its_prior_findings_claimed_and_pending() {
    let conn = watched_child("u", "settled");
    let mut store = AgentStore::new(&conn);
    for id in ["first", "second"] {
        let progress = AgentMessage {
            kind: AgentMessageKind::Message,
            coordination: None,
            policy: Some(DeliveryPolicy::Wake),
            attempt_id: Some("r".into()),
            ..message(
                id,
                Coordination::Finding,
                "x".repeat(minicode_sessions::command::PROMPT_CHARS as usize / 2),
            )
        };
        store.enqueue_coordination(&progress, id, "r").unwrap();
    }
    let outcome = AgentMessage {
        kind: AgentMessageKind::Outcome,
        coordination: None,
        attempt_id: Some("r".into()),
        ..message("outcome", Coordination::Finding, "Stopped".into())
    };
    store
        .insert(ReportBatch {
            delivery_id: "outcome",
            watcher: "parent",
            target: "child",
            anchor: Some("u"),
            kind: BatchKind::Outcome,
            messages: &[outcome],
            state: BatchState::Pending,
            wake: false,
            route: Route::Watch,
        })
        .unwrap();
    let pending = store.deliverable("parent", &|_| false).unwrap();
    assert_eq!(pending[2].prior_findings, ["first", "second"]);
    let ids: Vec<_> = pending
        .into_iter()
        .map(|report| report.delivery_id)
        .collect();
    let first = store.claim("parent", &ids, Some("resume")).unwrap();
    assert_eq!(
        first
            .iter()
            .map(|report| report.delivery_id.as_str())
            .collect::<Vec<_>>(),
        ["first"]
    );
    let waiting = store.deliverable("parent", &|_| false).unwrap();
    assert_eq!(
        waiting
            .iter()
            .map(|report| report.delivery_id.as_str())
            .collect::<Vec<_>>(),
        ["second"]
    );
    store
        .set_state(&["first".into()], BatchState::Accepted)
        .unwrap();
    let next = store.deliverable("parent", &|_| false).unwrap();
    assert_eq!(next[1].prior_findings, ["second"]);
    let ids: Vec<_> = next.into_iter().map(|report| report.delivery_id).collect();
    let last = store.claim("parent", &ids, None).unwrap();
    assert_eq!(
        last.iter()
            .map(|report| report.delivery_id.as_str())
            .collect::<Vec<_>>(),
        ["second", "outcome"]
    );
}

#[test]
fn deletion_retains_the_finding_and_closes_the_delivered_question() {
    let conn = watched_child("u", "settled");
    let mut store = AgentStore::new(&conn);
    for (id, kind) in [
        ("finding", Coordination::Finding),
        ("question", Coordination::Question),
    ] {
        store
            .enqueue_coordination(&message(id, kind, id.to_owned()), id, "run")
            .unwrap();
    }
    let mut downward = message("down", Coordination::Question, "Parent asks".into());
    std::mem::swap(&mut downward.from, &mut downward.to);
    store
        .enqueue_coordination(&downward, "down", "parent-run")
        .unwrap();
    let mut queued = message("queued", Coordination::Finding, "Previously urgent".into());
    queued.policy = Some(DeliveryPolicy::Wake);
    store
        .enqueue_coordination(&queued, "queued", "run")
        .unwrap();
    store
        .set_state(
            &["question".into(), "down".into(), "queued".into()],
            BatchState::Accepted,
        )
        .unwrap();
    store
        .deleting(
            &["child".into()],
            &Deletion {
                operation: "remove".into(),
                actor: Actor::user(),
            },
        )
        .unwrap();
    conn.execute("DELETE FROM sessions WHERE id='child'", [])
        .unwrap();
    store
        .set_state(&["question".into()], BatchState::Accepted)
        .unwrap();
    assert!(store.returned(&["queued".into()]).unwrap());
    let ids: Vec<_> = store
        .deliverable("parent", &|_| false)
        .unwrap()
        .into_iter()
        .map(|r| r.delivery_id)
        .collect();
    let history = store.claim("parent", &ids, None).unwrap();
    assert!(history.iter().flat_map(|b| &b.messages).any(|m| {
        m.delivery_id.as_deref() == Some("queued")
            && m.historical
            && m.policy == Some(DeliveryPolicy::Passive)
    }));
    assert!(
        history
            .iter()
            .flat_map(|b| &b.messages)
            .any(|m| m.delivery_id.as_deref() == Some("finding")
                && m.historical
                && m.policy == Some(DeliveryPolicy::Passive))
    );
    assert!(
        store
            .question_source("parent", "question")
            .unwrap()
            .is_none()
    );
    let mut parent = turn("idle", serde_json::json!([]));
    parent.session.id = "parent".into();
    let inspected = store.inspection(&parent, "parent").unwrap();
    assert_eq!(inspected["openQuestions"], serde_json::json!([]));
    let closed = inspected["closedQuestions"].as_array().unwrap();
    assert_eq!(
        closed
            .iter()
            .map(|q| q["questionId"].as_str())
            .collect::<Vec<_>>(),
        [Some("question"), Some("down")]
    );
    assert!(closed.iter().all(|q| q["reason"] == "participantDeleted"));
}

#[test]
fn claim_counts_envelope_escaping_and_annotations_added_after_submission() {
    let conn = watched_child("new-anchor", "settled");
    let block = serde_json::json!({"role":"user","id":"new-anchor","text":"Recovered","turn":{"state":"settled","runId":"later-run"}});
    conn.execute("INSERT INTO session_blocks(session_id,block_id,ord,revision,body) VALUES('child','new-anchor',1,1,?1)",[block.to_string()]).unwrap();
    let mut store = AgentStore::new(&conn);
    let mut first = message("a", Coordination::Question, "<minicode".repeat(10_000));
    let mut second = message("b", Coordination::Question, "x".into());
    first.attempt_id = Some("old-run".into());
    second.attempt_id = Some("old-run".into());
    let existing =
        minicode_transcript::agent_app::agent_turn_text(&[first.clone(), second.clone()])
            .chars()
            .count();
    second.body.push_str(&"x".repeat(255_999 - existing));
    assert_eq!(
        minicode_transcript::agent_app::agent_turn_text(&[first.clone(), second.clone()])
            .chars()
            .count(),
        255999
    );
    assert!(first.body.len() + second.body.len() < 240_000);
    for msg in [first, second] {
        store
            .enqueue_coordination(&msg, msg.delivery_id.as_deref().unwrap(), "old-run")
            .unwrap();
    }
    let group = store
        .claim("parent", &["a".into(), "b".into()], None)
        .unwrap();
    assert_eq!(group.len(), 1);
    assert_eq!(
        group[0].messages[0].newer_attempt_id.as_deref(),
        Some("later-run")
    );
}

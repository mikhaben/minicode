use super::*;

mod coordination_recovery;
mod status_and_deliveries;
mod team;
mod waiting;

fn conn(sessions: &[(&str, &str)], creations: &[(&str, &str, Option<&str>)]) -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(minicode_sessions::SCHEMA).unwrap();
    conn.execute_batch(include_str!("../schema.sql")).unwrap();
    conn.pragma_update(None, "foreign_keys", false).unwrap();
    for (id, mode) in sessions {
        conn.execute(
            "INSERT INTO sessions (id, project_id, app, status, revision, created_at, \
                 updated_at, title, harness, archived, has_user_message, needs_input, \
                 body) VALUES (?1, 'p', 'minicode', 'idle', 1, 0, 0, '', 'claude', 0, 0, 0, ?2)",
            params![id, serde_json::json!({ "agentMode": mode }).to_string()],
        )
        .unwrap();
    }
    for (id, kind, parent) in creations {
        conn.execute(
            "INSERT INTO agent_creations (session_id, creator_id, creator_harness, \
                 parent_id, kind, depth, may_orchestrate, reports_at_creation) \
                 VALUES (?1, 'creator', 'claude', ?2, ?3, 1, 0, 1)",
            params![id, parent, kind],
        )
        .unwrap();
    }
    conn
}

#[test]
fn background_work_keeps_a_session_working_or_background() {
    let conn = conn(&[("child", "off")], &[]);
    let value = |tasks: &[&str], agents: u32| -> HostSession {
        serde_json::from_value(serde_json::json!({
                "projectId": "p", "app": "minicode", "revision": 1, "status": "idle", "createdAt": 0, "updatedAt": 0,
                "session": {"id": "child", "harness": "claude", "model": "claude:sonnet-5",
                    "modelSettings": {}, "runtimeMode": "supervised", "title": "", "cwd": "/repo",
                    "backgroundTasks": tasks, "backgroundAgents": agents},
            }))
            .unwrap()
    };
    let store = AgentStore::new(&conn);
    let state = |tasks: &[&str], agents| store.work_state(&value(tasks, agents), false).unwrap();
    assert_eq!(state(&["Review the change", "pnpm dev"], 1), "working");
    assert_eq!(state(&["pnpm dev"], 0), "background");
    assert_eq!(state(&[], 0), "idle");
}

#[test]
fn only_a_waking_report_in_the_queue_holds_the_subtree() {
    let conn = conn(&[("parent", "off")], &[]);
    let queued = |policy: Option<&str>| {
        let mut message = serde_json::json!({"version": 1, "kind": "notice",
                "from": "child", "to": "parent", "deliveryId": "child:notice:m:message:parent",
                "body": "The user messaged it."});
        if let Some(policy) = policy {
            message["policy"] = serde_json::json!(policy);
        }
        let body = serde_json::json!({"session": {"queuedMessages": [{"id": "q1",
                "text": "notice", "attachments": [], "agentMessages": [message]}]}});
        conn.execute(
            "UPDATE sessions SET body = ?1 WHERE id = 'parent'",
            [body.to_string()],
        )
        .unwrap();
        AgentStore::new(&conn).subtree_settled("parent").unwrap()
    };
    assert!(queued(Some("passive")));
    assert!(!queued(None));
    assert!(!queued(Some("wake")));
}

#[test]
fn a_held_message_keeps_a_session_working_until_it_is_refused() {
    let conn = conn(&[("child", "off")], &[]);
    let value = |sending: serde_json::Value| -> HostSession {
        serde_json::from_value(serde_json::json!({
                "projectId": "p", "app": "minicode", "revision": 1, "status": "idle", "createdAt": 0, "updatedAt": 0,
                "session": {"id": "child", "harness": "claude", "model": "claude:sonnet-5",
                    "modelSettings": {}, "runtimeMode": "supervised", "title": "", "cwd": "/repo",
                    "sending": [sending]},
            }))
            .unwrap()
    };
    let held = serde_json::json!({"id": "m1", "method": "send", "text": "Ship it", "until": 0});
    let mut refused = held.clone();
    refused["refused"] = serde_json::json!({"code": "busy", "message": "Session is busy",
            "retryable": false, "uncertain": false});
    let store = AgentStore::new(&conn);
    assert_eq!(store.work_state(&value(held), false).unwrap(), "working");
    assert_eq!(store.work_state(&value(refused), false).unwrap(), "idle");
}

fn turn(state: &str, blocks: serde_json::Value) -> HostSession {
    serde_json::from_value(serde_json::json!({
            "projectId": "p", "app": "minicode", "revision": 1, "status": state, "createdAt": 0, "updatedAt": 0,
            "session": {"id": "child", "harness": "claude", "model": "claude:sonnet-5",
                "modelSettings": {}, "runtimeMode": "supervised", "title": "", "cwd": "/repo",
                "blocks": blocks},
        }))
        .unwrap()
}

fn said(id: &str, text: &str) -> serde_json::Value {
    serde_json::json!({"role": "assistant", "id": id, "text": text})
}

fn tool(id: &str) -> serde_json::Value {
    serde_json::json!({"role": "tool", "id": id, "title": "Read src/app.ts"})
}

fn outcome(blocks: &[serde_json::Value], state: TurnState) -> AgentMessage {
    let mut all = vec![serde_json::json!({"role": "user", "id": "u", "text": "Fix it"})];
    all.extend_from_slice(blocks);
    outcome_message(&turn("idle", serde_json::Value::Array(all)), "u", state).message
}

#[test]
fn inspection_requires_recipient_acceptance_and_keeps_the_observing_run() {
    let conn = conn(
        &[("parent", "orchestrate"), ("child", "off")],
        &[("child", "attached", Some("parent"))],
    );
    let result = serde_json::json!({"version":1,"kind":"outcome","from":"child","to":"parent",
        "deliveryId":"result","requestId":"assignment","body":"Complete"});
    conn.execute("INSERT INTO agent_batches(delivery_id,watcher_id,target_id,anchor_id,kind,messages,state,policy,route)
        VALUES ('result','parent','child','source','outcome',?1,'accepted','wake','watch')",
        [serde_json::json!([result]).to_string()]).unwrap();
    let block = |id, ord, body: serde_json::Value| {
        conn.execute("INSERT INTO session_blocks(session_id,block_id,ord,revision,body) VALUES ('parent',?1,?2,1,?3)",
            params![id,ord,body.to_string()]).unwrap();
    };
    block(
        "start",
        1,
        serde_json::json!({"role":"user","id":"start","turn":{"runId":"observer","acceptedAt":100}}),
    );
    block(
        "context",
        2,
        serde_json::json!({"role":"user","id":"context","dispatchedAt":101,"agentMessages":[result]}),
    );
    block(
        "later",
        3,
        serde_json::json!({"role":"user","id":"later","turn":{"runId":"later-run","acceptedAt":110}}),
    );
    let child = turn("idle", serde_json::json!([]));
    let store = AgentStore::new(&conn);
    let inspect = || store.inspection(&child, "parent").unwrap()["previousResult"].clone();
    let uncertain = inspect();
    assert_eq!(uncertain["deliveryState"], "uncertain");
    assert!(uncertain["observingRunId"].is_null());
    conn.execute("UPDATE session_blocks SET body=json_set(body,'$.acceptedAt',102) WHERE session_id='parent' AND block_id='context'",[]).unwrap();
    let accepted = inspect();
    assert_eq!(accepted["deliveryState"], "harnessAccepted");
    assert_eq!(accepted["observingRunId"], "observer");
}

#[test]
fn inspection_shows_a_later_legacy_steer_after_a_coordination_message() {
    let conn = watched_child("original", "running");
    let note = serde_json::json!([{"version":1,"kind":"notice","from":"child","to":"parent",
        "coordination":"finding","deliveryId":"finding","body":"Earlier"}]);
    conn.execute(
        "INSERT INTO agent_batches(delivery_id,watcher_id,target_id,kind,messages,state,policy,route,created_at)
         VALUES ('finding','parent','child','coordination',?1,'pending','passive','linked',100)",
        [note.to_string()],
    ).unwrap();
    let child = turn(
        "running",
        serde_json::json!([{"role":"user","id":"steer","text":"Later","acceptedAt":101,
        "agentMessages":[{"version":1,"kind":"message","from":"parent","to":"child","requestId":"redirect","body":"Later"}]}]),
    );
    let detail = AgentStore::new(&conn).inspection(&child, "parent").unwrap();
    assert_eq!(detail["latestMaterialMessage"]["requestId"], "redirect");
}

#[test]
fn an_outcome_is_the_final_reply() {
    let first = outcome(
        &[
            said("a1", "Reading…"),
            tool("t1"),
            said("a2", "Now the fix"),
            tool("t2"),
            said("a3", "DONE: x"),
        ],
        TurnState::Settled,
    );
    assert_eq!(first.body, "DONE: x");
    assert!(!first.truncated);
    let joined = outcome(
        &[
            said("a1", "A"),
            tool("t1"),
            said("a2", "B"),
            said("a3", "C"),
        ],
        TurnState::Settled,
    );
    assert_eq!(joined.body, "B\n\nC");
    let last = outcome(
        &[said("a1", "A"), said("a2", "B"), tool("t1")],
        TurnState::Settled,
    );
    assert_eq!(last.body, "B");
    let failed = outcome(
        &[
            said("a1", "Reading…"),
            tool("t1"),
            said("a2", "Half done"),
            serde_json::json!({"role": "system", "id": "s", "text": "Claude exited"}),
        ],
        TurnState::Failed,
    );
    assert_eq!(failed.body, "Claude exited\n\nHalf done");
}

#[test]
fn a_final_reply_past_the_limit_is_cut_with_a_note() {
    let long = "x".repeat(20_000);
    let cut = outcome(&[said("a", &long)], TurnState::Settled);
    assert!(cut.truncated);
    assert_eq!(
        cut.body,
        format!(
            "{}\n\n[cut: outcome_chars=16000, the reply has 20000; write long reports with \
                 minicode-cli artifacts write and name the id]",
            "x".repeat(16_000)
        )
    );
    let exact = outcome(&[said("a", &"y".repeat(16_000))], TurnState::Settled);
    assert!(!exact.truncated);
    assert_eq!(exact.body.chars().count(), 16_000);
}

#[test]
fn background_wake_milestones_stay_passive_and_assignment_results_still_wake() {
    let conn = watched_child("latest", "settled");
    let mut store = AgentStore::new(&conn);
    for (anchor, reason, state, task, quota, passive) in [
        ("one", "background", TurnState::Settled, false, false, true),
        ("two", "background", TurnState::Settled, false, false, true),
        (
            "assignment",
            "background",
            TurnState::Settled,
            true,
            false,
            false,
        ),
        (
            "limit",
            "background",
            TurnState::Settled,
            false,
            true,
            false,
        ),
        (
            "failure",
            "background",
            TurnState::Failed,
            false,
            false,
            false,
        ),
        (
            "harness",
            "harness",
            TurnState::Settled,
            false,
            false,
            false,
        ),
    ] {
        let anchor = format!("background-wake:{anchor}");
        let anchor = anchor.as_str();
        let mut provenance =
            serde_json::json!({"initiatedBy":{"kind":"daemon"},"exchangeId":"exchange"});
        if task {
            provenance["task"] =
                serde_json::json!({"senderSessionId":"parent","requestId":"review"});
        }
        let mut record = serde_json::json!({"state":state,"runId":anchor,"provenance":provenance});
        if quota {
            record["quota"] = serde_json::json!({"reason":"usageLimit","resumeAtReset":false});
        }
        let value = turn(
            "idle",
            serde_json::json!([
                {"role":"user","id":"owner","text":"Check background jobs","startedAt":1,"turn":{"runId":"owner-run","state":"settled","provenance":{"initiatedBy":{"kind":"user"},"exchangeId":"owner"}}},
                {"role":"user","id":anchor,"text":"Background event","wake":{"reason":reason},"turn":record},
                {"role":"assistant","id":"reply","text":"Recorded the result"}
            ]),
        );
        let result = crate::run_sessions::reported_outcome(
            &value,
            &LatestTurn {
                anchor: anchor.to_owned(),
                state,
            },
        )
        .unwrap();
        store
            .enqueue_outcome("child", &result, anchor, false)
            .unwrap();
        let pending = store.deliverable("parent", &|_| false).unwrap();
        assert_eq!(pending.last().unwrap().passive, passive, "{anchor}");
        let (_, _, messages) = batch_row(&conn, anchor);
        assert!(messages[0].body.contains("Recorded the result"), "{anchor}");
        assert_eq!(messages[0].attempt_id.as_deref(), Some(anchor));
        if task {
            assert_eq!(messages[0].request_id.as_deref(), Some("review"));
        }
    }
}

fn record(run: &str, state: &str, provenance: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"runId": run, "state": state, "provenance": provenance})
}

#[test]
fn a_settled_background_turn_with_an_alert_keeps_normal_delivery() {
    let anchor = "background-wake:alert";
    let mut value = turn(
        "idle",
        serde_json::json!([
            {"role":"user","id":anchor,"text":"Background work","wake":{"reason":"background"},"turn":{
                "runId":"r","state":"settled","provenance":{"initiatedBy":{"kind":"daemon"},"exchangeId":anchor}}},
            {"role":"system","id":"alert","text":"","notice":"error"}
        ]),
    );
    value.session.background_tasks = vec!["another task".to_owned()];
    let result = outcome_message(&value, anchor, TurnState::Settled);
    assert_eq!(result.message.policy, None);
    assert_eq!(result.message.status, Some(AgentMessageStatus::Settled));
}

fn task_provenance() -> serde_json::Value {
    serde_json::json!({"initiatedBy": {"kind": "agent", "sessionId": "parent"},
            "exchangeId": "u1", "task": {"senderSessionId": "parent", "requestId": "task-1",
                "generation": 1, "exchangeId": "parent-turn"}})
}

fn user_provenance(exchange: &str) -> serde_json::Value {
    serde_json::json!({"initiatedBy": {"kind": "user"}, "exchangeId": exchange})
}

fn child_turns(state: &str, more: &[serde_json::Value]) -> HostSession {
    let mut blocks = vec![
        serde_json::json!({"role": "user", "id": "u1", "text": "<minicode kind=\"task\">",
                "startedAt": 1, "turn": record("r1", "settled", task_provenance()),
                "agentMessages": [{"version": 1, "kind": "task", "from": "parent",
                    "to": "child", "generation": 1, "requestId": "task-1",
                    "body": "Fix it"}]}),
        said("a1", "Task done"),
        serde_json::json!({"role": "user", "id": "u2", "text": "Look at the edge case too",
                "startedAt": 2, "turn": record("r2", state, user_provenance("u2"))}),
        said("a2", "Looked at it"),
    ];
    blocks.extend_from_slice(more);
    serde_json::from_value(serde_json::json!({
            "projectId": "p", "app": "minicode", "revision": 1, "status": "idle", "createdAt": 0, "updatedAt": 0,
            "session": {"id": "child", "harness": "claude", "model": "claude:sonnet-5",
                "modelSettings": {}, "runtimeMode": "supervised", "title": "", "cwd": "/repo",
                "parentSessionId": "parent", "blocks": blocks},
        }))
        .unwrap()
}

fn child_with_user_turn(state: &str) -> HostSession {
    child_turns(state, &[])
}

#[test]
fn a_user_turns_outcome_answers_no_task() {
    let value = child_with_user_turn("settled");
    let user = outcome_message(&value, "u2", TurnState::Settled).addressed("parent");
    assert_eq!((user.generation, user.request_id.as_deref()), (None, None));
    assert_eq!(user.origin, Some(Actor::user()));
    assert_eq!(
        user.body,
        "Session child finished a turn the user started there. This is the user's exchange \
             with it, not the result of a task of yours.\n\nLooked at it"
    );
    let mut before = value.clone();
    before.session.blocks.truncate(2);
    let task = outcome_message(&before, "u1", TurnState::Settled);
    let parent = task.addressed("parent");
    assert_eq!(
        (
            parent.generation,
            parent.request_id.as_deref(),
            parent.exchange_id.as_deref(),
            parent.body.as_str()
        ),
        (Some(1), Some("task-1"), Some("parent-turn"), "Task done")
    );
    let operator = task.addressed("operator");
    assert_eq!(operator.request_id, None);
    assert_eq!(
        operator.body,
        "This turn worked on task task-1 from session parent.\n\nTask done"
    );
}

#[test]
fn a_user_turns_attention_answers_no_task() {
    let value = child_with_user_turn("running");
    let pending = PendingInteraction {
        kind: InteractionKind::Approval,
        request_id: minicode_protocol::sessions::RequestId("q".to_owned()),
        label: "Bash".to_owned(),
        detail: "rm -rf build".to_owned(),
    };
    let message = attention_message(&value, "r2:q", &pending).addressed("parent");
    assert_eq!(
        (message.generation, message.request_id.as_deref()),
        (None, None)
    );
    assert!(message.body.starts_with(
        "This waits in a turn the user started in session child, not on a task of yours."
    ));
}

#[test]
fn an_archive_ends_its_watches_and_keeps_only_the_users_notice() {
    let conn = watched_child("a1", "failed");
    conn.execute_batch(
        "INSERT INTO sessions (id, project_id, status, revision, created_at, updated_at, \
             title, harness, archived, has_user_message, needs_input, body, app) \
             SELECT 'watched', project_id, status, revision, created_at, updated_at, title, \
             harness, archived, has_user_message, needs_input, body, app \
             FROM sessions WHERE id = 'child'; \
             INSERT INTO agent_watches (watcher_id, session_id, creation, revision) \
             VALUES ('parent', 'watched', 0, 1), ('child', 'watched', 0, 1);",
    )
    .unwrap();
    let mut store = AgentStore::new(&conn);
    assert_eq!(store.failed_turns(None).unwrap(), ["child"]);
    for (delivery, kind) in [("outcome", "outcome"), ("notice", "notice")] {
        conn.execute(
            "INSERT INTO agent_batches (delivery_id, watcher_id, target_id, kind, state, \
                 messages, policy, route) \
                 VALUES (?1, 'parent', 'child', ?2, 'pending', '[]', 'passive', 'watch')",
            [delivery, kind],
        )
        .unwrap();
    }

    conn.execute("UPDATE sessions SET archived = 1 WHERE id = 'child'", [])
        .unwrap();
    store.archive_changed("child", true).unwrap();
    let listed: Vec<String> = store
        .watching("parent")
        .unwrap()
        .into_iter()
        .map(|entry| entry.session_id)
        .collect();
    assert_eq!(listed, ["watched"]);
    assert_eq!(store.failed_turns(None).unwrap(), Vec::<String>::new());
    assert!(store.watches_of("child").unwrap().is_empty());
    assert!(store.watched_by("child").unwrap().is_empty());
    let left: Vec<String> = conn
        .prepare("SELECT delivery_id FROM agent_batches WHERE target_id = 'child'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(left, ["notice"]);
}

#[test]
fn a_sticky_reply_waiting_for_dispatch_survives_archive_and_restore() {
    let conn = conn(&[("s", "off")], &[]);
    let mut store = AgentStore::new(&conn);
    store
        .enqueue_note_response("s", "q", "Keep CSV".into())
        .unwrap();
    conn.execute("UPDATE sessions SET archived = 1 WHERE id = 's'", [])
        .unwrap();
    store.archive_changed("s", true).unwrap();
    conn.execute("UPDATE sessions SET archived = 0 WHERE id = 's'", [])
        .unwrap();
    store.archive_changed("s", false).unwrap();
    let reports = store.deliverable("s", &|_| false).unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].delivery_id, "sticky:q");
    let ids = [reports[0].delivery_id.clone()];
    let claimed = store.claim("s", &ids, None).unwrap();
    assert_eq!(claimed[0].messages[0].body, "Keep CSV");
    assert!(store.claim("s", &ids, None).unwrap().is_empty());
}

#[test]
fn coming_back_restores_only_the_parents_watch() {
    let conn = watched_child("a1", "settled");
    conn.execute_batch(
        "INSERT INTO agent_watches (watcher_id, session_id, creation, revision) \
             VALUES ('operator', 'child', 0, 1);",
    )
    .unwrap();
    let mut store = AgentStore::new(&conn);
    conn.execute("UPDATE sessions SET archived = 1 WHERE id = 'child'", [])
        .unwrap();
    store.archive_changed("child", true).unwrap();
    assert!(store.subtree_settled("parent").unwrap());

    conn.execute("UPDATE sessions SET archived = 0 WHERE id = 'child'", [])
        .unwrap();
    store.archive_changed("child", false).unwrap();
    let watches = store.watches_of("child").unwrap();
    assert_eq!(watches.len(), 1, "{watches:?}");
    assert_eq!(watches[0].watcher_id, "parent");
    assert_eq!(watches[0].skip_anchor.as_deref(), Some("a1"));
    assert!(store.subtree_settled("parent").unwrap());
}

fn watched_child(anchor: &str, state: &str) -> Connection {
    let conn = conn(
        &[("parent", "orchestrate"), ("child", "off")],
        &[("child", "attached", Some("parent"))],
    );
    conn.execute(
        "UPDATE sessions SET turn_block_id = ?1, turn_run_id = 'r', turn_state = ?2 \
             WHERE id = 'child'",
        params![anchor, state],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_watches (watcher_id, session_id, creation, revision) \
             VALUES ('parent', 'child', 1, 1)",
        [],
    )
    .unwrap();
    conn
}

fn batch(conn: &Connection, anchor: &str, state: &str, wake: bool) {
    let message = serde_json::json!([{"version": 1, "kind": "outcome", "from": "child",
            "to": "parent", "requestId": "task-1", "body": "Task done"}]);
    conn.execute(
        "INSERT INTO agent_batches (delivery_id, watcher_id, target_id, anchor_id, kind, \
             messages, state, wake, policy, route) \
             VALUES (?1, 'parent', 'child', ?2, 'outcome', ?3, ?4, ?5, 'wake', 'watch')",
        params![
            format!("child:{anchor}:outcome:parent"),
            anchor,
            message.to_string(),
            state,
            wake
        ],
    )
    .unwrap();
}

fn batch_row(conn: &Connection, anchor: &str) -> (String, bool, Vec<AgentMessage>) {
    let (state, wake, messages): (String, Option<bool>, String) = conn
        .query_row(
            "SELECT state, wake, messages FROM agent_batches WHERE anchor_id = ?1 \
                 AND kind = 'outcome'",
            [anchor],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    (
        state,
        wake.unwrap_or(false),
        serde_json::from_str(&messages).unwrap(),
    )
}

fn batch_state(conn: &Connection, anchor: &str) -> String {
    batch_row(conn, anchor).0
}

#[test]
fn restart_retries_only_report_context_that_never_reached_dispatch() {
    let conn = watched_child("latest", "settled");
    let mut store = AgentStore::new(&conn);
    for (anchor, recipient_run) in [("before", "never-dispatched"), ("after", "dispatched")] {
        batch(&conn, anchor, "pending", false);
        let id = format!("child:{anchor}:outcome:parent");
        store.claim("parent", &[id], Some(recipient_run)).unwrap();
    }
    let block = serde_json::json!({"role":"user","id":"resumed","text":"Continue","turn":{
        "state":"interrupted","runId":"dispatched","dispatchedAt":100}});
    conn.execute("INSERT INTO session_blocks(session_id,block_id,ord,revision,body) VALUES ('parent','resumed',1,1,?1)",[block.to_string()]).unwrap();
    store.reconcile_boot().unwrap();
    assert_eq!(batch_state(&conn, "before"), "pending");
    assert_eq!(batch_state(&conn, "after"), "uncertain");
    assert_eq!(
        store
            .deliverable("parent", &|_| false)
            .unwrap()
            .iter()
            .map(|r| r.delivery_id.as_str())
            .collect::<Vec<_>>(),
        ["child:before:outcome:parent"]
    );
}

fn started(conn: &Connection, saved: &HostSession, previous: &str, anchor: &str) {
    conn.execute(
        "UPDATE sessions SET turn_block_id = ?1, turn_state = 'running' WHERE id = 'child'",
        [anchor],
    )
    .unwrap();
    let turn = LatestTurn {
        anchor: anchor.to_owned(),
        state: TurnState::Running,
    };
    AgentStore::new(conn)
        .on_session_saved(saved, Some(previous), Some(&turn), false)
        .unwrap();
}

#[test]
fn a_user_turn_releases_the_held_task_outcome_as_interim() {
    let conn = watched_child("u1", "settled");
    batch(&conn, "u1", "held", true);
    started(&conn, &child_with_user_turn("running"), "u1", "u2");
    let (state, wake, messages) = batch_row(&conn, "u1");
    assert_eq!((state.as_str(), wake), ("pending", false));
    let released = messages.last().unwrap();
    assert!(released.interim);
    assert!(
        released.body.starts_with(
            "Interim result from session child for your task task-1: the user started a \
                 separate turn in it before this result was delivered."
        ),
        "{}",
        released.body
    );
    assert!(released.body.ends_with("Task done"));
}

#[test]
fn a_resumed_exchange_delivers_the_earlier_quota_as_passive_history() {
    let conn = watched_child("original", "settled");
    let actor = serde_json::json!({"kind":"agent","sessionId":"parent"});
    let user = |id, run, state| {
        serde_json::json!({"role":"user","id":id,"text":"Review","turn":{
        "state":state,"runId":run,"provenance":{"initiatedBy":actor,"exchangeId":"original"}}})
    };
    let quota = serde_json::json!({"reason":"usageLimit","resetsAt":10000,"resumeAtReset":true});
    let mut original = user("original", "limited-run", "settled");
    original["turn"]["quota"] = quota.clone();
    let resumed = user("continuation", "new-run", "running");
    let first = turn("idle", serde_json::json!([original]));
    let report = outcome_message(&first, "original", TurnState::Settled);
    let mut store = AgentStore::new(&conn);
    store
        .enqueue_outcome("child", &report, "original", false)
        .unwrap();
    conn.execute("INSERT INTO session_blocks(session_id,block_id,ord,revision,body) VALUES ('child','continuation',2,2,?1)",[resumed.to_string()]).unwrap();
    let current = turn("running", serde_json::json!([original, resumed]));
    started(&conn, &current, "original", "continuation");
    let pending = store.deliverable("parent", &|_| false).unwrap();
    assert_eq!(pending.len(), 1);
    assert!(pending[0].passive);
    let claimed = store
        .claim(
            "parent",
            std::slice::from_ref(&pending[0].delivery_id),
            None,
        )
        .unwrap();
    let notice = &claimed[0].messages[0];
    assert_eq!(notice.attempt_id.as_deref(), Some("limited-run"));
    assert_eq!(serde_json::json!(notice.quota), quota);
    assert_eq!(notice.newer_attempt_id.as_deref(), Some("new-run"));
    assert_eq!(notice.newer_attempt_state, Some(TurnState::Running));
    assert_eq!(batch_row(&conn, "original").2[0].newer_attempt_id, None);
}

#[test]
fn an_interim_result_names_who_started_the_displacing_turn() {
    for (initiator, said) in [
        (
            serde_json::json!({"kind": "agent", "sessionId": "other"}),
            "session other started a separate turn in it",
        ),
        (
            serde_json::json!({"kind": "automation", "automationId": "nightly"}),
            "automation nightly started a separate turn in it",
        ),
        (
            serde_json::json!({"kind": "daemon"}),
            "Minicode started a separate turn in it",
        ),
    ] {
        let displacing = serde_json::json!({"role": "user", "id": "u3", "text": "Next",
                "startedAt": 3, "turn": record("r3", "running",
                    serde_json::json!({"initiatedBy": initiator, "exchangeId": "u3"}))});
        let conn = watched_child("u2", "settled");
        batch(&conn, "u1", "held", true);
        started(&conn, &child_turns("settled", &[displacing]), "u2", "u3");
        let (state, _, messages) = batch_row(&conn, "u1");
        assert_eq!(state, "pending");
        let body = &messages.last().unwrap().body;
        assert!(
            body.starts_with(&format!(
                "Interim result from session child for your task task-1: {said} before \
                     this result was delivered."
            )),
            "{body}"
        );
    }
}

#[test]
fn a_newer_turn_leaves_the_pending_task_outcome_on_reevaluation() {
    let conn = watched_child("u2", "running");
    batch(&conn, "u1", "pending", false);
    AgentStore::new(&conn).reevaluate().unwrap();
    assert_eq!(batch_state(&conn, "u1"), "pending");
}

#[test]
fn only_a_continuation_supersedes_and_only_its_own_exchange() {
    let wake = |exchange: serde_json::Value| {
        vec![
            serde_json::json!({"role": "user", "id": "u3", "text": "", "startedAt": 3,
                "wake": {"reason": "background"},
                "turn": record("r3", "running", exchange)}),
        ]
    };
    let continued = serde_json::json!({"initiatedBy": {"kind": "daemon"},
            "exchangeId": "u1", "task": task_provenance()["task"]});
    let conn = watched_child("u2", "settled");
    batch(&conn, "u1", "held", true);
    batch(&conn, "u2", "held", true);
    started(&conn, &child_turns("settled", &wake(continued)), "u2", "u3");
    assert_eq!(batch_state(&conn, "u1"), "superseded");
    let (state, _, messages) = batch_row(&conn, "u2");
    assert_eq!(state, "pending");
    assert!(messages.last().unwrap().interim);

    let conn = watched_child("u2", "settled");
    batch(&conn, "u1", "held", true);
    batch(&conn, "u2", "held", true);
    let unknown = serde_json::json!({"initiatedBy": {"kind": "daemon"}, "exchangeId": "u3"});
    started(&conn, &child_turns("settled", &wake(unknown)), "u2", "u3");
    assert_eq!(batch_state(&conn, "u1"), "pending");
    assert_eq!(batch_state(&conn, "u2"), "pending");
}

fn setting(kind: SettingKind, key: Option<&str>, from: &str, to: &str) -> SettingChange {
    SettingChange {
        kind,
        key: key.map(str::to_owned),
        from: Some(from.to_owned()),
        to: Some(to.to_owned()),
    }
}

fn configured(conn: &Connection, operation: &str, changes: Vec<SettingChange>, boundary: &str) {
    let fact = ActionFact {
        subject: "child".to_owned(),
        actor: Actor::user(),
        operation: operation.to_owned(),
        action: ActionDetail::Configure {
            changes,
            boundary: Some(boundary.to_owned()),
        },
    };
    AgentStore::new(conn).action_committed(&fact).unwrap();
}

fn waiting_changes(conn: &Connection) -> Vec<(Option<String>, Option<String>)> {
    AgentStore::new(conn)
        .batches(&[BatchState::Pending])
        .unwrap()
        .into_iter()
        .filter_map(|batch| batch.report()?.change.clone())
        .map(|change| (change.from, change.to))
        .collect()
}

#[test]
fn a_settings_notice_is_the_net_change_until_the_next_turn() {
    let conn = watched_child("u1", "settled");
    let model = |from, to| setting(SettingKind::Model, None, from, to);
    let effort = |from, to| setting(SettingKind::ModelSetting, Some("effort"), from, to);
    configured(
        &conn,
        "c1",
        vec![model("a", "b"), effort("low", "high")],
        "u1",
    );
    configured(&conn, "c2", vec![model("b", "c")], "u1");
    assert_eq!(
        waiting_changes(&conn),
        [
            (Some("low".into()), Some("high".into())),
            (Some("a".into()), Some("c".into()))
        ]
    );
    configured(&conn, "c3", vec![model("c", "a")], "u1");
    assert_eq!(
        waiting_changes(&conn),
        [(Some("low".into()), Some("high".into()))],
        "the change back is withdrawn, the other setting's stays"
    );
    let taken: Vec<String> = AgentStore::new(&conn)
        .batches(&[BatchState::Pending])
        .unwrap()
        .into_iter()
        .map(|batch| batch.delivery_id)
        .collect();
    AgentStore::new(&conn)
        .claim("parent", &taken, None)
        .unwrap();
    configured(&conn, "c4", vec![effort("high", "low")], "u1");
    assert_eq!(
        waiting_changes(&conn),
        [(Some("high".into()), Some("low".into()))]
    );
    configured(&conn, "c5", vec![effort("low", "high")], "u2");
    assert_eq!(
        waiting_changes(&conn),
        [
            (Some("high".into()), Some("low".into())),
            (Some("low".into()), Some("high".into()))
        ]
    );
    configured(&conn, "c5", vec![effort("low", "high")], "u2");
    assert_eq!(
        waiting_changes(&conn).len(),
        2,
        "a retry told the parent twice"
    );
}

#[test]
fn a_deletion_leaves_each_surviving_watcher_a_tombstone_and_its_history() {
    let conn = conn(
        &[
            ("parent", "orchestrate"),
            ("child", "orchestrate"),
            ("grandchild", "off"),
        ],
        &[
            ("child", "attached", Some("parent")),
            ("grandchild", "attached", Some("child")),
        ],
    );
    conn.execute_batch(
        "UPDATE sessions SET title = 'Builder', created_at = 42, harness = 'codex'
             WHERE id = 'child';
             INSERT INTO session_attributes VALUES
                 ('child', 'module:agents', 'mascot', 'string', 'frog');
             INSERT INTO agent_watches (watcher_id, session_id, creation, revision)
             VALUES ('parent', 'child', 1, 1), ('child', 'grandchild', 1, 1);",
    )
    .unwrap();
    batch(&conn, "u1", "held", false);
    conn.execute(
        "INSERT INTO agent_batches (delivery_id, watcher_id, target_id, kind, messages, state, \
             policy, route) VALUES ('ask', 'parent', 'child', 'attention', '[]', 'pending', \
             'wake', 'watch')",
        [],
    )
    .unwrap();
    let members = ["child".to_owned(), "grandchild".to_owned()];
    let deletion = Deletion {
        operation: "delete-1".to_owned(),
        actor: Actor::user(),
    };
    AgentStore::new(&conn)
        .deleting(&members, &deletion)
        .unwrap();
    let groups: Vec<Batch> = AgentStore::new(&conn)
        .batches(&[BatchState::Pending])
        .unwrap();
    let [group] = &groups[..] else {
        panic!("{groups:?}")
    };
    assert_eq!(
        (
            group.watcher_id.as_str(),
            group.route,
            group.passive,
            group.kind
        ),
        ("parent", Route::Deleted, true, BatchKind::Notice)
    );
    let [tombstone, history] = &group.messages[..] else {
        panic!("{:?}", group.messages)
    };
    assert_eq!(
        (tombstone.action, tombstone.affected),
        (Some(AgentAction::Delete), Some(1))
    );
    assert!(history.historical && history.request_id.as_deref() == Some("task-1"));
    assert!(history.body.ends_with("Task done"));
    assert_eq!(batch_state(&conn, "u1"), "superseded");
    let attentions: i64 = conn
        .query_row(
            "SELECT count(*) FROM agent_batches WHERE kind = 'attention'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(attentions, 0);
    conn.execute_batch(
        "DELETE FROM agent_watches WHERE session_id IN ('child', 'grandchild') \
                 OR watcher_id IN ('child', 'grandchild');
             DELETE FROM agent_creations WHERE session_id IN ('child', 'grandchild');
             DELETE FROM sessions WHERE id IN ('child', 'grandchild');",
    )
    .unwrap();
    assert!(AgentStore::new(&conn).routes(group).unwrap());
    let listed = AgentStore::new(&conn).watching("parent").unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|entry| (
                entry.session_id.as_str(),
                entry.relation,
                entry.tombstone.as_ref().map(|tomb| (
                    tomb.title.as_str(),
                    tomb.affected,
                    tomb.created_at,
                    tomb.mascot.as_deref(),
                    tomb.harness
                ))
            ))
            .collect::<Vec<_>>(),
        [(
            "child",
            WatchRelation::Child,
            Some((
                "Builder",
                1,
                Some(42),
                Some("frog"),
                Some(HarnessId::new("codex"))
            ))
        )]
    );
}

#[test]
fn a_non_string_mascot_is_ignored_on_delete() {
    let tombstone_mascot = |seed: &str| {
        let conn = conn(
            &[("parent", "orchestrate"), ("child", "orchestrate")],
            &[("child", "attached", Some("parent"))],
        );
        conn.execute_batch(&format!(
            "INSERT INTO agent_watches (watcher_id, session_id, creation, revision)
                 VALUES ('parent', 'child', 1, 1);
                 {seed}"
        ))
        .unwrap();
        let deletion = Deletion {
            operation: "delete-1".to_owned(),
            actor: Actor::user(),
        };
        AgentStore::new(&conn)
            .deleting(&["child".to_owned()], &deletion)
            .unwrap();
        conn.query_row(
            "SELECT mascot FROM agent_subject_history WHERE subject_id = 'child'",
            [],
            |row| row.get::<_, Option<String>>(0),
        )
        .unwrap()
    };
    assert_eq!(
        tombstone_mascot(
            "INSERT INTO session_attributes VALUES ('child', 'app:minicode', 'mascot', 'bool', 1);"
        ),
        None
    );
    assert_eq!(
        tombstone_mascot(
            "INSERT INTO session_attributes VALUES
                     ('child', 'app:minicode', 'mascot', 'string', 'owl'),
                     ('child', 'module:agents', 'mascot', 'string', 'frog');"
        )
        .as_deref(),
        Some("owl")
    );
}

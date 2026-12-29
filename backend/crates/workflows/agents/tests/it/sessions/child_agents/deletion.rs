use super::*;

fn last_report(value: &HostSession) -> Vec<AgentMessage> {
    value
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(user) if !user.agent_messages.is_empty() => {
                Some(user.agent_messages.clone())
            }
            _ => None,
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn discarding_a_parents_queued_task_tells_the_parent() {
    let harness =
        ScriptedHarness::new(Vec::new()).then(vec![submit(), ScriptStep::Interrupt, cancelled()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    engine.send(&child, "work", "Work").await.unwrap();
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.queue",
            "mine",
            json!({ "sessionId": child, "text": "Mine", "followUp": "queue" }),
        )
        .await
        .unwrap();
    engine
        .command(SessionsCancel::NAME, "stop", json!({ "sessionId": child }))
        .await
        .unwrap();
    engine
        .until(&child, "the user's stop paused the queue", |value| {
            !value.session.busy
                && value.session.queue_status
                    == Some(minicode_protocol::sessions::QueueStatus::Paused)
        })
        .await;
    engine
        .module
        .core()
        .command(
            "sessions.queue",
            json!({ "sessionId": child, "text": "Build it", "followUp": "queue" }),
            CommandContext {
                messages: vec![AgentMessage {
                    version: 1,
                    kind: AgentMessageKind::Task,
                    from: parent.clone(),
                    to: child.clone(),
                    generation: Some(1),
                    request_id: Some("build".to_owned()),
                    body: "Build it".to_owned(),
                    ..AgentMessage::default()
                }],
                ..CommandContext::system(CommandId("task-build".to_owned()), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
    let queued = engine
        .until(
            &child,
            "the parent's task waits in the paused queue",
            |value| value.session.queued_messages.len() == 2,
        )
        .await;
    let id = queued.session.queued_messages[1].id.clone();
    engine
        .command(
            "sessions.queue.remove",
            "discard",
            json!({ "sessionId": child, "queueId": id }),
        )
        .await
        .unwrap();
    let told = engine
        .fixture
        .rows(
            "SELECT json_extract(messages, '$[0].requestId'), json_extract(messages, '$[0].body') \
             FROM agent_batches WHERE kind = 'notice' \
             AND json_extract(messages, '$[0].action') = 'discard'",
        )
        .await;
    assert_eq!(
        told,
        [[
            Some("build".to_owned()),
            Some(format!(
                "The user discarded your queued message build to session {child} before it was \
                 delivered."
            ))
        ]]
    );
    engine.stop().await;
}

#[tokio::test]
async fn resuming_a_stopped_task_turn_reports_it_to_the_task_once() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Interrupt,
            cancelled(),
            submit(),
            delta("Built"),
            completed(),
            submit(),
            completed(),
        ])
        .then(vec![submit(), completed(), submit(), completed()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.queue",
            "then",
            json!({ "sessionId": child, "text": "Then this", "followUp": "queue" }),
        )
        .await
        .unwrap();
    engine
        .command(SessionsCancel::NAME, "stop", json!({ "sessionId": child }))
        .await
        .unwrap();
    engine
        .until(&child, "the user's stop paused the queue", |value| {
            !value.session.busy
                && value.session.queue_status
                    == Some(minicode_protocol::sessions::QueueStatus::Paused)
        })
        .await;
    engine
        .command(
            "sessions.queue.resume",
            "resume",
            json!({ "sessionId": child }),
        )
        .await
        .unwrap();
    let woke = engine
        .until(&parent, "the resumed turn's report", |value| {
            received(value)
                .iter()
                .any(|message| message.kind == AgentMessageKind::Outcome)
        })
        .await;
    let report = last_report(&woke);
    let kinds: Vec<_> = report[..2]
        .iter()
        .map(|message| (message.kind, message.action, message.request_id.as_deref()))
        .collect();
    assert_eq!(
        kinds,
        [
            (
                AgentMessageKind::Notice,
                Some(minicode_protocol::sessions::AgentAction::Resume),
                None
            ),
            (AgentMessageKind::Outcome, None, Some("build")),
        ]
    );
    assert!(report[1].body.contains("Built"));
    let after = engine
        .until(&parent, "the follow-up's report", |value| {
            !value.session.busy
                && received(value)
                    .iter()
                    .filter(|message| message.kind == AgentMessageKind::Outcome)
                    .count()
                    == 2
        })
        .await;
    assert!(
        received(&after).iter().all(|message| message.status
            != Some(minicode_protocol::sessions::AgentMessageStatus::Stopped)),
        "the replaced stopped result reached the parent"
    );
    engine.stop().await;
}

#[tokio::test]
async fn deleting_a_child_tells_its_running_parent_once_with_its_history() {
    let done = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Wait(done.clone()),
            completed(),
        ])
        .then(vec![submit(), ScriptStep::Interrupt, cancelled()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    engine
        .send(&parent, "parent-turn", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent running", |value| value.session.busy)
        .await;
    let child = child(&engine, &parent, "create-child").await;
    engine
        .module
        .api()
        .attributes_for("agents")
        .patch(
            AppId::MINICODE,
            &SessionId(child.clone()),
            CommandId("mascot".to_owned()),
            std::collections::BTreeMap::from([(
                "mascot".to_owned(),
                Some(minicode_protocol::sessions::AttrValue::Text(
                    "frog".to_owned(),
                )),
            )]),
        )
        .await
        .unwrap();
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    let before = summary(&engine, &child).await;
    assert_eq!(crate::flow::mascot(&before.attributes), Some("frog"));
    engine
        .core()
        .delete_session(&SessionId(child.clone()))
        .await
        .unwrap();
    let told = engine
        .until(
            &parent,
            "the deletion reached the running parent",
            |value| !received(value).is_empty(),
        )
        .await;
    let messages = received(&told);
    let [tombstone, history] = &messages[..] else {
        panic!("{messages:?}")
    };
    assert_eq!(
        (tombstone.kind, tombstone.action, tombstone.affected),
        (
            AgentMessageKind::Notice,
            Some(minicode_protocol::sessions::AgentAction::Delete),
            Some(0)
        )
    );
    assert_eq!(
        tombstone.body,
        format!(
            "The user deleted session {child}. It can't receive more work. What it reported \
             before its deletion and you hadn't received follows, as history."
        )
    );
    assert!(history.historical && history.request_id.as_deref() == Some("build"));
    assert_eq!(
        history.status,
        Some(minicode_protocol::sessions::AgentMessageStatus::Stopped)
    );
    assert_eq!(
        engine
            .fixture
            .rows(
                "SELECT watcher_id, subject_id, relation, CAST(affected AS TEXT), \
                 CAST(created_at AS TEXT), mascot, harness FROM agent_subject_history"
            )
            .await,
        [[
            Some(parent.clone()),
            Some(child.clone()),
            Some("child".to_owned()),
            Some("0".to_owned()),
            Some(before.created_at.to_string()),
            crate::flow::mascot(&before.attributes).map(str::to_owned),
            Some(before.harness.to_string()),
        ]]
    );
    let id = parent.clone();
    let settled = engine
        .fixture
        .store
        .read(move |conn| Ok(Ledger::new().subtree_settled(conn, &id)?))
        .await
        .unwrap();
    assert!(settled, "the parent waits on its deleted child");
    done.release();
    engine.stop().await;
}

#[tokio::test]
async fn a_deleted_childs_held_result_reaches_its_parent_as_history() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), ScriptStep::Interrupt, cancelled()])
        .then(vec![submit(), delta("Built"), completed()])
        .then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    let grandchild = attached(&engine, &child, 2, "create-grandchild").await;
    task(&engine, &child, &grandchild, "test", "Test it").await;
    engine
        .until(&grandchild, "grandchild running", |value| {
            value.session.busy
        })
        .await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child settled", |value| !value.session.busy)
        .await;
    assert_eq!(
        engine
            .fixture
            .rows(&format!(
                "SELECT state FROM agent_batches WHERE kind = 'outcome' AND watcher_id = '{parent}'"
            ))
            .await,
        [[Some("held".to_owned())]]
    );
    engine
        .core()
        .delete_session(&SessionId(child.clone()))
        .await
        .unwrap();
    let rows = engine
        .fixture
        .rows(
            "SELECT watcher_id, policy, route, state, CAST(json_array_length(messages) AS TEXT) \
             FROM agent_batches WHERE delivery_id LIKE '%:deleted:%'",
        )
        .await;
    assert_eq!(
        rows,
        [[
            Some(parent.clone()),
            Some("passive".to_owned()),
            Some("deleted".to_owned()),
            Some("pending".to_owned()),
            Some("2".to_owned())
        ]]
    );
    assert_eq!(
        submits(&engine.harness.calls()).len(),
        2,
        "the deletion woke the parent"
    );
    engine.send(&parent, "parent-turn", "Go on").await.unwrap();
    let told = engine
        .until(&parent, "the history rode the parent's turn", |value| {
            !value.session.busy && received(value).len() == 2
        })
        .await;
    let messages = received(&told);
    assert_eq!(messages[0].affected, Some(1));
    assert!(messages[1].historical);
    assert_eq!(messages[1].request_id.as_deref(), Some("build"));
    assert!(messages[1].body.ends_with("Built"), "{}", messages[1].body);
    assert!(
        messages[1]
            .body
            .starts_with(&format!("History from deleted session {child}"))
    );
    let text = &last_block_text(&told);
    assert!(text.contains("historical=\"true\""), "{text}");
    engine.stop().await;
}

fn last_block_text(value: &HostSession) -> String {
    value
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(user) if !user.agent_messages.is_empty() => Some(user.text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn a_failed_deletion_leaves_only_the_childs_stop() {
    let harness =
        ScriptedHarness::new(Vec::new()).then(vec![submit(), ScriptStep::Interrupt, cancelled()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    engine
        .fixture
        .sql(
            "CREATE TRIGGER refuse_delete BEFORE DELETE ON sessions \
             BEGIN SELECT RAISE(ABORT, 'the test refuses the deletion'); END",
        )
        .await;
    let deleted = engine
        .core()
        .delete_session(&SessionId(child.clone()))
        .await;
    assert!(deleted.is_err(), "{deleted:?}");
    assert!(engine.fixture.find(&child).await.is_some());
    assert_eq!(
        engine
            .fixture
            .rows("SELECT kind, policy, route, state FROM agent_batches")
            .await,
        [[
            Some("outcome".to_owned()),
            Some("passive".to_owned()),
            Some("watch".to_owned()),
            Some("pending".to_owned())
        ]]
    );
    assert!(
        engine
            .fixture
            .rows("SELECT subject_id FROM agent_subject_history")
            .await
            .is_empty()
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_notices_steps_and_a_deletions_are_logged() {
    let captured = crate::support::logs::Captured::install();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![submit(), completed()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    let (sonnet, opus) = ("claude:sonnet-5", "claude:opus-5");
    let steps = || -> Vec<(String, String)> {
        captured
            .of("agents.notice")
            .iter()
            .map(|record| {
                assert_eq!(record["session_id"], parent.as_str(), "{record}");
                assert_eq!(record["target"], child.as_str(), "{record}");
                let delivery = record["delivery"].as_str().unwrap();
                let step = record["outcome"].as_str().unwrap();
                (
                    step.to_owned(),
                    delivery.split(':').nth(2).unwrap().to_owned(),
                )
            })
            .collect()
    };
    configure(&engine, &child, "c1", opus, json!({})).await;
    configure(&engine, &child, "c2", sonnet, json!({})).await;
    configure(&engine, &child, "c3", opus, json!({})).await;
    assert_eq!(
        steps(),
        [("pending", "c1"), ("withdrawn", "c1"), ("pending", "c3")]
            .map(|(step, operation)| (step.to_owned(), operation.to_owned()))
    );
    engine.send(&parent, "parent-turn", "Go on").await.unwrap();
    engine
        .until(&parent, "the notice rode the parent's turn", |value| {
            !value.session.busy && received(value).len() == 1
        })
        .await;
    assert_eq!(
        steps()[3..],
        [("claimed", "c3"), ("accepted", "c3")]
            .map(|(step, operation)| (step.to_owned(), operation.to_owned()))
    );
    assert!(
        captured
            .of("agents.notice")
            .iter()
            .all(|record| record["action"].is_null() || record["action"] == "configure")
    );
    assert!(!captured.text().contains("The user changed"));

    engine
        .fixture
        .sql(
            "CREATE TRIGGER refuse_delete BEFORE DELETE ON sessions \
             BEGIN SELECT RAISE(ABORT, 'the test refuses the deletion'); END",
        )
        .await;
    let deleted = engine
        .core()
        .delete_session(&SessionId(child.clone()))
        .await;
    assert!(deleted.is_err(), "{deleted:?}");
    let records = captured.of("sessions.delete");
    let steps: Vec<_> = records
        .iter()
        .map(|record| (record["outcome"].as_str(), record["session"].as_str()))
        .collect();
    assert_eq!(
        steps,
        [
            (Some("preparing"), Some(child.as_str())),
            (Some("error"), Some(child.as_str()))
        ]
    );
    assert_eq!(records[0]["members"], 1);
    engine.stop().await;
}

const DELETE_BEFORE_COLLECT: &str = "sessions.delete.before_collect";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deletions_history_reaches_the_parent_while_the_deletion_finishes() {
    if std::env::var_os(PROBE).is_none() {
        return crate::support::pause::run_alone(
            module_path!(),
            PROBE,
            "a_deletions_history_reaches_the_parent_while_the_deletion_finishes",
            DELETE_BEFORE_COLLECT,
        );
    }
    let done = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Wait(done.clone()),
            completed(),
        ])
        .then(vec![submit(), ScriptStep::Interrupt, cancelled()]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    engine
        .send(&parent, "parent-turn", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent running", |value| value.session.busy)
        .await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child running", |value| value.session.busy)
        .await;
    let core = engine.core().clone();
    let deleted = SessionId(child.clone());
    let deleting = tokio::spawn(async move { core.delete_session(&deleted).await });
    crate::support::pause::reached(DELETE_BEFORE_COLLECT).await;
    assert!(engine.core().is_retiring(&SessionId(child.clone())));
    let told = engine
        .until(
            &parent,
            "the tombstone reached the running parent",
            |value| !received(value).is_empty(),
        )
        .await;
    assert_eq!(
        received(&told)[0].action,
        Some(minicode_protocol::sessions::AgentAction::Delete)
    );
    crate::support::pause::release(DELETE_BEFORE_COLLECT);
    deleting.await.unwrap().unwrap();
    done.release();
    engine.stop().await;
}

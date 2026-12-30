use std::sync::Arc;

use minicode_platform::store::StoreError;
use minicode_protocol::AppId;
use minicode_protocol::sessions::{
    ApprovalBlock, Block, LatestTurn, NativeAgent, NativeAvailability, NativeControlProfile,
    NativeExecution, NativeExecutionState, NativeInteraction, NativeInteractionKind, RequestId,
    SessionStatus, ToolBlock, TurnState,
};
use minicode_sessions::errors::SessionError;
use minicode_sessions::store::SaveEvent;
use minicode_sessions::store::SessionStore;

use super::{Fixture, assistant, changed, fields, next, user};

const BLOCK_WRITE_LOG: &str = "
    CREATE TABLE block_writes (kind TEXT, session_id TEXT, block_id TEXT);
    CREATE TRIGGER log_insert AFTER INSERT ON session_blocks
        BEGIN INSERT INTO block_writes VALUES ('insert', new.session_id, new.block_id); END;
    CREATE TRIGGER log_body AFTER UPDATE OF body ON session_blocks
        BEGIN INSERT INTO block_writes VALUES ('body', new.session_id, new.block_id); END;
    CREATE TRIGGER log_ord AFTER UPDATE OF ord ON session_blocks
        BEGIN INSERT INTO block_writes VALUES ('ord', new.session_id, new.block_id); END;
    CREATE TRIGGER log_delete AFTER DELETE ON session_blocks
        BEGIN INSERT INTO block_writes VALUES ('delete', old.session_id, old.block_id); END;
";

const ROW_WRITE_LOG: &str = "
    CREATE TABLE row_writes (id TEXT);
    CREATE TRIGGER log_row_insert AFTER INSERT ON sessions
        BEGIN INSERT INTO row_writes VALUES (new.id); END;
    CREATE TRIGGER log_row_update AFTER UPDATE ON sessions
        BEGIN INSERT INTO row_writes VALUES (new.id); END;
";

async fn block_writes(f: &Fixture) -> Vec<String> {
    let mut writes: Vec<String> = f
        .rows("SELECT kind, session_id, block_id FROM block_writes")
        .await
        .into_iter()
        .map(|row| {
            format!(
                "{}:{}/{}",
                row[0].as_deref().unwrap(),
                row[1].as_deref().unwrap(),
                row[2].as_deref().unwrap()
            )
        })
        .collect();
    writes.sort();
    f.sql("DELETE FROM block_writes").await;
    writes
}

async fn content_writes(f: &Fixture) -> Vec<String> {
    let mut writes = block_writes(f).await;
    writes.retain(|write| !write.starts_with("ord:"));
    writes
}

fn blocks(prefix: &str, count: usize) -> Vec<Block> {
    (0..count)
        .map(|n| assistant(&format!("{prefix}{n}"), &format!("text {n}")))
        .collect()
}

fn set_text(block: &mut Arc<Block>, text: &str) {
    match Arc::make_mut(block) {
        Block::Assistant(assistant) => assistant.text = text.to_owned(),
        other => panic!("not an assistant block: {other:?}"),
    }
}

async fn latest_turn(f: &Fixture, id: &str) -> Option<LatestTurn> {
    let project_id = f.project.id.clone();
    let summaries = SessionStore::read(&f.store, move |conn| {
        SessionStore::summaries(conn, AppId::MINICODE, &project_id, false)
    })
    .await
    .unwrap();
    summaries
        .into_iter()
        .find(|summary| summary.id == id)
        .unwrap()
        .latest_turn
}

#[tokio::test]
async fn one_row_write_per_save() {
    let f = Fixture::new().await;
    let first = f.session("long", vec![user("u", "message")]);
    f.save(&first, None, changed(&["u"]), SaveEvent::Changed)
        .await;
    f.sql(ROW_WRITE_LOG).await;

    let renamed = next(&first, |value| {
        value.archived = true;
        value.session.title = "Renamed".to_owned();
    });
    f.save(&renamed, Some(&first), fields(), SaveEvent::Changed)
        .await;

    assert_eq!(f.rows("SELECT id FROM row_writes").await.len(), 1);
    assert_eq!(
        f.rows("SELECT title, archived, revision FROM sessions WHERE id = 'long'")
            .await,
        [[Some("Renamed".into()), Some("1".into()), Some("2".into())]]
    );
}

#[tokio::test]
async fn save_writes_only_the_given_ids() {
    let f = Fixture::new().await;
    let first = f.session("s", blocks("b", 500));
    f.sql(BLOCK_WRITE_LOG).await;
    f.save(&first, None, fields(), SaveEvent::Changed).await;
    assert_eq!(block_writes(&f).await.len(), 500);

    let edited = next(&first, |value| {
        set_text(&mut value.session.blocks[250], "edited");
    });
    f.save(
        &edited,
        Some(&first),
        changed(&["b250"]),
        SaveEvent::Changed,
    )
    .await;
    assert_eq!(content_writes(&f).await, ["body:s/b250"]);
    assert_eq!(
        f.rows(
            "SELECT block_id, revision FROM session_blocks \
             WHERE block_id IN ('b249', 'b250') ORDER BY block_id"
        )
        .await,
        [
            [Some("b249".into()), Some("1".into())],
            [Some("b250".into()), Some("2".into())]
        ]
    );

    let removed = next(&edited, |value| {
        value.session.blocks.remove(100);
    });
    f.save(&removed, Some(&edited), fields(), SaveEvent::Changed)
        .await;
    assert_eq!(content_writes(&f).await, ["delete:s/b100"]);

    let swapped = next(&removed, |value| value.session.blocks.swap(10, 20));
    f.save(&swapped, Some(&removed), fields(), SaveEvent::Changed)
        .await;
    assert_eq!(content_writes(&f).await, Vec::<String>::new());

    assert_eq!(f.find("s").await.unwrap(), swapped);
}

#[tokio::test]
async fn unnamed_new_ids_persist_even_when_the_block_count_is_unchanged() {
    let f = Fixture::new().await;
    let first = f.session("s", blocks("b", 3));
    f.save(&first, None, fields(), SaveEvent::Changed).await;
    f.sql(BLOCK_WRITE_LOG).await;

    let renamed = next(&first, |value| value.session.title = "Renamed".to_owned());
    f.save(&renamed, Some(&first), fields(), SaveEvent::Changed)
        .await;
    assert!(block_writes(&f).await.is_empty());
    assert_eq!(f.find("s").await.unwrap(), renamed);

    let replaced = next(&renamed, |value| {
        value.session.blocks[1] = Arc::new(assistant("new", "unnamed replacement"));
    });
    f.save(
        &replaced,
        Some(&renamed),
        changed(&["b1"]),
        SaveEvent::Changed,
    )
    .await;
    assert_eq!(content_writes(&f).await, ["delete:s/b1", "insert:s/new"]);
    assert_eq!(f.find("s").await.unwrap(), replaced);

    let grown = next(&replaced, |value| {
        value
            .session
            .blocks
            .push(Arc::new(assistant("extra", "unnamed insertion")));
    });
    f.save(&grown, Some(&replaced), fields(), SaveEvent::Changed)
        .await;
    assert_eq!(content_writes(&f).await, ["insert:s/extra"]);
    assert_eq!(f.find("s").await.unwrap(), grown);
}

#[tokio::test]
async fn a_save_costs_the_same_beside_any_history() {
    let f = Fixture::new().await;
    let mut other = f.session("other", blocks("o", 300));
    f.save(&other, None, fields(), SaveEvent::Changed).await;
    let mut target = f.session("target", blocks("t", 300));
    f.save(&target, None, fields(), SaveEvent::Changed).await;
    f.sql(BLOCK_WRITE_LOG).await;
    f.sql(ROW_WRITE_LOG).await;

    for round in 0..3 {
        let grown = next(&other, |value| {
            let id = format!("o-more-{round}");
            value.session.blocks.push(Arc::new(assistant(&id, "more")));
        });
        let id = format!("o-more-{round}");
        f.save(&grown, Some(&other), changed(&[&id]), SaveEvent::Changed)
            .await;
        other = grown;
        block_writes(&f).await;
        f.sql("DELETE FROM row_writes").await;

        let edited = next(&target, |value| {
            set_text(&mut value.session.blocks[7], &format!("round {round}"));
        });
        f.save(&edited, Some(&target), changed(&["t7"]), SaveEvent::Changed)
            .await;
        target = edited;
        assert_eq!(block_writes(&f).await, ["body:target/t7"]);
        assert_eq!(
            f.rows("SELECT id FROM row_writes").await,
            [[Some("target".into())]]
        );
        f.sql("DELETE FROM row_writes").await;
    }
}

fn sent(id: &str, text: &str, run_id: &str) -> Block {
    let Block::User(mut block) = user(id, text) else {
        unreachable!("user() builds a user block")
    };
    block.started_at = Some(1_000);
    block.turn = Some(minicode_transcript::turns::running_turn(run_id));
    Block::User(block)
}

#[tokio::test]
async fn latest_turn_follows_the_save_event() {
    let f = Fixture::new().await;
    let blank = f.session("s", vec![assistant("a0", "hello")]);
    let mut value = next(&blank, |value| value.run_id = Some("r0".to_owned()));
    f.save(&value, None, fields(), SaveEvent::Changed).await;
    assert_eq!(latest_turn(&f, "s").await, None, "a run with no user turn");

    let unrecorded = next(&value, |value| {
        let mut block = sent("unrecorded", "no turn record", "r0");
        let Block::User(user) = &mut block else {
            unreachable!();
        };
        user.turn = None;
        value.session.blocks.push(Arc::new(block));
    });
    f.save(
        &unrecorded,
        Some(&value),
        changed(&["unrecorded"]),
        SaveEvent::Changed,
    )
    .await;
    assert_eq!(
        latest_turn(&f, "s").await,
        None,
        "a block without a turn record is not an anchor"
    );
    value = unrecorded;

    let steps = [
        (
            SessionStatus::Running,
            SaveEvent::Changed,
            TurnState::Running,
        ),
        (
            SessionStatus::Idle,
            SaveEvent::Settled {
                error: None,
                cancelled: false,
            },
            TurnState::Settled,
        ),
        (
            SessionStatus::Idle,
            SaveEvent::Settled {
                error: None,
                cancelled: true,
            },
            TurnState::Stopped,
        ),
        (
            SessionStatus::Idle,
            SaveEvent::Settled {
                error: Some("the harness exited".to_owned()),
                cancelled: false,
            },
            TurnState::Failed,
        ),
        (SessionStatus::Idle, SaveEvent::Changed, TurnState::Failed),
        (
            SessionStatus::Idle,
            SaveEvent::Settled {
                error: Some("the harness exited".to_owned()),
                cancelled: true,
            },
            TurnState::Stopped,
        ),
        (
            SessionStatus::Interrupted,
            SaveEvent::Changed,
            TurnState::Interrupted,
        ),
        (
            SessionStatus::Idle,
            SaveEvent::Changed,
            TurnState::Interrupted,
        ),
    ];
    let mut previous = value.clone();
    value = next(&value, |value| {
        value.run_id = Some("r1".to_owned());
        value
            .session
            .blocks
            .push(Arc::new(sent("u1", "do it", "r1")));
    });
    for (status, event, expected) in steps {
        value.status = status;
        f.save(&value, Some(&previous), changed(&["u1"]), event.clone())
            .await;
        let error = (expected == TurnState::Failed).then(|| "the harness exited".to_owned());
        assert_eq!(
            latest_turn(&f, "s").await,
            Some(LatestTurn {
                run_id: "r1".to_owned(),
                state: expected,
                error,
                dispatched_at: None,
                accepted_at: None,
                ..LatestTurn::default()
            }),
            "{status:?} saved with {event:?}"
        );
        previous = value.clone();
        value = next(&value, |_| {});
    }

    let second = next(&previous, |value| {
        value.run_id = Some("r2".to_owned());
        value.status = SessionStatus::Running;
        value
            .session
            .blocks
            .push(Arc::new(sent("u2", "again", "r2")));
    });
    f.save(
        &second,
        Some(&previous),
        changed(&["u2"]),
        SaveEvent::Changed,
    )
    .await;
    assert_eq!(
        f.rows("SELECT turn_block_id, turn_run_id, turn_state FROM sessions WHERE id = 's'")
            .await,
        [[Some("u2".into()), Some("r2".into()), Some("running".into())]]
    );
}

#[tokio::test]
async fn a_block_that_does_not_decode_fails_naming_it() {
    let f = Fixture::new().await;
    let value = f.session("s", vec![user("u", "hi"), assistant("a", "hello")]);
    f.save(&value, None, fields(), SaveEvent::Changed).await;
    f.sql("UPDATE session_blocks SET body = '{\"role\":\"assistant\",\"id\":\"a\"}' WHERE block_id = 'a'")
        .await;

    let error = SessionStore::read(&f.store, |conn| SessionStore::find(conn, "s"))
        .await
        .unwrap_err();
    let SessionError::Store(StoreError::Decode { what }) = &error else {
        panic!("expected a decode failure, got {error:?}");
    };
    assert!(what.starts_with("block a of session s: "), "{what}");
}

#[tokio::test]
async fn summaries_come_from_the_rows() {
    let f = Fixture::new().await;
    let blank = f.session("blank", vec![]);
    let mut asking = f.session(
        "asking",
        vec![
            user("u", "go"),
            Block::Approval(ApprovalBlock {
                id: "ap".to_owned(),
                text: "Run rm?".to_owned(),
                request_id: RequestId("q1".to_owned()),
                decided: None,
            }),
        ],
    );
    asking.updated_at = 300;
    let mut inbox = f.session("inbox", vec![user("u", "triage")]);
    inbox.updated_at = 200;
    for value in [&blank, &asking, &inbox] {
        f.save(value, None, fields(), SaveEvent::Changed).await;
    }
    f.sql("UPDATE sessions SET inbox_ask = 1 WHERE id = 'inbox'")
        .await;

    let project_id = f.project.id.clone();
    let (all, listed) = SessionStore::read(&f.store, move |conn| {
        Ok((
            SessionStore::summaries(conn, AppId::MINICODE, &project_id, false)?,
            SessionStore::summaries(conn, AppId::MINICODE, &project_id, true)?,
        ))
    })
    .await
    .unwrap();
    let ids: Vec<&str> = all.iter().map(|summary| summary.id.as_str()).collect();
    assert_eq!(ids, ["asking", "blank"]);
    assert!(all[0].needs_input);
    assert!(!all[1].needs_input);
    assert_eq!(all[0].title, "Title");
    let listed: Vec<&str> = listed.iter().map(|summary| summary.id.as_str()).collect();
    assert_eq!(listed, ["asking"]);
}

#[tokio::test]
async fn a_row_counts_the_subagents_a_working_session_runs() {
    let f = Fixture::new().await;
    let spawn = Block::Tool(ToolBlock {
        id: "t".to_owned(),
        call_id: Some("c".to_owned()),
        title: "Task: audit hooks".to_owned(),
        kind: Some("task".to_owned()),
        status: Some("in_progress".to_owned()),
        detail: None,
        preview: None,
        background: false,
        streaming: false,
        approval: None,
        agent_run: None,
    });
    let mut value = f.session("s", vec![user("u", "go"), spawn]);
    value.status = SessionStatus::Running;
    f.save(&value, None, fields(), SaveEvent::Changed).await;
    let row = |f: &Fixture| {
        let project_id = f.project.id.clone();
        let store = f.store.clone();
        async move {
            SessionStore::read(&store, move |conn| {
                SessionStore::summaries(conn, AppId::MINICODE, &project_id, false)
            })
            .await
            .unwrap()
            .remove(0)
        }
    };
    assert_eq!(row(&f).await.running_subagents, Some(1));

    let previous = value.clone();
    value.status = SessionStatus::Idle;
    value.revision += 1;
    f.save(&value, Some(&previous), fields(), SaveEvent::Changed)
        .await;
    assert_eq!(row(&f).await.running_subagents, None);
}

#[tokio::test]
async fn saved_summary_running_subagents_matches_detailed_native_agents_and_unlinked_tools() {
    let f = Fixture::new().await;
    let spawn = Block::Tool(ToolBlock {
        id: "t-spawn".into(),
        call_id: Some("call-1".into()),
        title: "Spawn".into(),
        kind: Some("agent".into()),
        status: Some("in_progress".into()),
        detail: None,
        preview: None,
        background: false,
        streaming: false,
        approval: None,
        agent_run: None,
    });
    let unlinked = Block::Tool(ToolBlock {
        id: "t-unlinked".into(),
        call_id: Some("call-2".into()),
        title: "Task: audit".into(),
        kind: Some("task".into()),
        status: Some("in_progress".into()),
        detail: None,
        preview: None,
        background: false,
        streaming: false,
        approval: None,
        agent_run: None,
    });
    let native = |id: &str, interactions: Vec<NativeInteraction>| NativeAgent {
        id: id.into(),
        parent_agent_id: None,
        source_call_ids: vec!["call-1".into()],
        name: format!("Agent {id}"),
        agent_type: None,
        model: None,
        effort: None,
        profile: NativeControlProfile::StopOnly,
        availability: NativeAvailability::Addressable,
        execution: Some(NativeExecution {
            id: format!("exec-{id}"),
            state: NativeExecutionState::Running,
            started_at: Some(10),
            ended_at: None,
            stopped_by: None,
        }),
        interactions,
        last_operation: None,
    };

    let mut value = f.session("s-native", vec![user("u", "fan out"), spawn]);
    value.status = SessionStatus::Idle;
    value.session.native_agents = vec![native("na-1", Vec::new()), native("na-2", Vec::new())];
    f.save(&value, None, fields(), SaveEvent::Changed).await;

    let row = |f: &Fixture| {
        let project_id = f.project.id.clone();
        let store = f.store.clone();
        async move {
            SessionStore::read(&store, move |conn| {
                SessionStore::summaries(conn, AppId::MINICODE, &project_id, false)
            })
            .await
            .unwrap()
            .remove(0)
        }
    };
    assert_eq!(row(&f).await.running_subagents, Some(2));

    let previous = value.clone();
    value.status = SessionStatus::Running;
    value.revision += 1;
    value.session.blocks.push(Arc::new(unlinked));
    value.session.native_agents = vec![
        native("na-1", Vec::new()),
        native(
            "na-2",
            vec![NativeInteraction {
                request_id: RequestId("req-1".into()),
                kind: NativeInteractionKind::Approval,
                title: "Approve".into(),
                command: None,
                questions: Vec::new(),
                execution_id: "exec-na-2".into(),
            }],
        ),
    ];
    f.save(&value, Some(&previous), fields(), SaveEvent::Changed)
        .await;
    assert_eq!(row(&f).await.running_subagents, Some(2));

    let previous = value.clone();
    value.status = SessionStatus::Idle;
    value.revision += 1;
    value.session.native_agents = vec![native(
        "na-2",
        vec![NativeInteraction {
            request_id: RequestId("req-1".into()),
            kind: NativeInteractionKind::Approval,
            title: "Approve".into(),
            command: None,
            questions: Vec::new(),
            execution_id: "exec-na-2".into(),
        }],
    )];
    f.save(&value, Some(&previous), fields(), SaveEvent::Changed)
        .await;
    assert_eq!(row(&f).await.running_subagents, None);
}

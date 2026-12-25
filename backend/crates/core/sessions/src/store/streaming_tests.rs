use std::path::Path;
use std::sync::Arc;

use minicode_kernel::ManualClock;
use minicode_platform::store::{ModuleSchema, Store};
use minicode_protocol::AppId;
use minicode_protocol::history::{SearchHitKind, SessionSearchParams, SessionsHistoryParams};
use minicode_protocol::sessions::{
    AssistantBlock, Block, HostSession, ReasoningBlock, SessionStatus, SessionSync, SessionView,
    UserBlock,
};
use minicode_runtime::WorkFence;
use minicode_transcript::apply::ChangedBlocks;
use rusqlite::Connection;
use tokio_util::sync::CancellationToken;

use super::{SaveEvent, SessionStore};
use crate::api::SessionEvents;
use crate::core::fixtures::{PROJECT, value};
use crate::history::{page, search};
use crate::recovery::recover;
use crate::sync::{Base, Outgoing};

const SAVE_BYTES: usize = 2_000;

fn open(path: &Path) -> Store {
    Store::open(
        path,
        &[
            ModuleSchema {
                id: "backend",
                schema: minicode_runtime::backend::SCHEMA,
                migrations: &[],
            },
            ModuleSchema {
                id: "sessions",
                schema: crate::SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap()
}

fn reply(text: &str, streaming: bool) -> Block {
    Block::Assistant(AssistantBlock {
        id: "reply".to_owned(),
        text: text.to_owned(),
        streaming,
    })
}

fn reasoning(text: &str, streaming: bool) -> Block {
    Block::Reasoning(ReasoningBlock {
        id: "reply".to_owned(),
        text: text.to_owned(),
        streaming,
    })
}

fn prompt() -> Block {
    Block::User(UserBlock {
        id: "prompt".to_owned(),
        text: "Write".to_owned(),
        ..UserBlock::default()
    })
}

fn with_reply(previous: &HostSession, block: Block) -> HostSession {
    let mut next = previous.clone();
    next.revision += 1;
    next.session.blocks.truncate(1);
    next.session.blocks.push(Arc::new(block));
    next
}

fn changed(id: &str) -> ChangedBlocks {
    ChangedBlocks {
        ids: vec![id.to_owned()],
        fields: false,
    }
}

async fn seeded(store: &Store) -> HostSession {
    let first = value("s", vec![prompt()]);
    let saved = first.clone();
    SessionStore::write(store, move |tx| {
        tx.execute(
            "INSERT INTO projects (id, cwd, name) VALUES (?1, '/repo', 'repo')",
            [PROJECT],
        )?;
        SessionStore::save(
            tx,
            &saved,
            None,
            &ChangedBlocks::default(),
            &SaveEvent::Changed,
            None,
        )
    })
    .await
    .unwrap();
    first
}

async fn save(store: &Store, next: &HostSession, previous: &HostSession, id: &str) {
    let (next, previous, changed) = (next.clone(), previous.clone(), changed(id));
    SessionStore::write(store, move |tx| {
        SessionStore::save(
            tx,
            &next,
            Some(&previous),
            &changed,
            &SaveEvent::Changed,
            None,
        )
    })
    .await
    .unwrap();
}

async fn stored(store: &Store) -> (String, Option<String>) {
    store
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT body, search_text FROM session_blocks WHERE ord = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .await
        .unwrap()
}

async fn message_hits(store: &Store, query: &str) -> Vec<String> {
    let params = SessionSearchParams {
        app: None,
        query: query.to_owned(),
        project_id: None,
        include_archived: false,
        per_session: false,
        limit: 80,
    };
    search(store, AppId::MINICODE, params, CancellationToken::new())
        .await
        .unwrap()
        .hits
        .into_iter()
        .filter(|hit| hit.kind == SearchHitKind::Message)
        .map(|hit| format!("{}: {}", hit.block_id.unwrap(), hit.preview))
        .collect()
}

fn wal_bytes_of_stream(saves: usize, block: fn(String) -> Block) -> u64 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.db");
    let mut conn = Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    conn.execute_batch(minicode_runtime::backend::SCHEMA)
        .unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    conn.execute(
        "INSERT INTO projects (id, cwd, name) VALUES (?1, '/repo', 'repo')",
        [PROJECT],
    )
    .unwrap();
    let mut previous = value("s", vec![prompt()]);
    let wal = dir.path().join("host.db-wal");
    let mut before = 0;
    for index in 0..=saves {
        let next = if index == 0 {
            previous.clone()
        } else {
            with_reply(&previous, block("x".repeat(index * SAVE_BYTES)))
        };
        let tx = conn.transaction().unwrap();
        SessionStore::save(
            &tx,
            &next,
            (index > 0).then_some(&previous),
            &changed("reply"),
            &SaveEvent::Changed,
            None,
        )
        .unwrap();
        tx.commit().unwrap();
        previous = next;
        if index == 0 {
            before = wal.metadata().unwrap().len();
        }
    }
    wal.metadata().unwrap().len() - before
}

#[test]
fn bytes_written_while_streaming_grow_with_the_text_not_its_square() {
    let assistant = |text: String| reply(&text, true);
    let thought = |text: String| reasoning(&text, true);
    for block in [assistant as fn(String) -> Block, thought] {
        let short = wal_bytes_of_stream(100, block);
        let long = wal_bytes_of_stream(400, block);
        assert!(
            long < short * 5,
            "four times the text wrote {long} bytes after {short}"
        );
    }
}

#[tokio::test]
async fn a_streaming_reply_reads_and_searches_as_its_text_at_every_save() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir.path().join("host.db"));
    let mut previous = seeded(&store).await;
    let mut text = String::from("  opening \u{e9}\"quoted\"\n");
    for step in 0..12 {
        text.push_str(&"filler ".repeat(200));
        text.push_str(&format!("needle-{step}. "));
        let next = with_reply(&previous, reply(&text, true));
        save(&store, &next, &previous, "reply").await;
        let found = SessionStore::read(&store, |conn| SessionStore::find(conn, "s"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.session.blocks, next.session.blocks);
        let Outgoing::Stored(snapshot) = SessionStore::read(&store, |conn| {
            SessionStore::outgoing(conn, "s", None, SessionView::Full, None)
        })
        .await
        .unwrap() else {
            panic!("a first read is a stored snapshot");
        };
        assert_eq!(
            &*snapshot.blocks[1].json,
            serde_json::to_string(&*next.session.blocks[1]).unwrap()
        );
        let hits = message_hits(&store, &format!("NEEDLE-{step}.")).await;
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!(hits[0].starts_with("reply: "), "{hits:?}");
        assert!(message_hits(&store, "streaming").await.is_empty());
        previous = next;
    }
}

#[tokio::test]
async fn a_finished_reply_is_stored_byte_for_byte_with_its_search_text() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir.path().join("host.db"));
    let first = seeded(&store).await;
    let text = format!(" {}end \n", "word ".repeat(2_000));
    let streaming = with_reply(&first, reply(&text, true));
    save(&store, &streaming, &first, "reply").await;
    let finished = with_reply(&streaming, reply(&text, false));
    save(&store, &finished, &streaming, "reply").await;
    assert_eq!(
        stored(&store).await,
        (
            serde_json::to_string(&*finished.session.blocks[1]).unwrap(),
            Some(text.trim().to_owned())
        )
    );
    assert_eq!(message_hits(&store, "word end").await.len(), 1);
}

#[tokio::test]
async fn a_database_cut_off_anywhere_in_a_stream_reopens_at_its_last_whole_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.db");
    let wal = dir.path().join("host.db-wal");
    let store = open(&path);
    let mut previous = seeded(&store).await;
    let mut saves = vec![(wal.metadata().unwrap().len(), String::new())];
    let mut text = String::new();
    for step in 0..24 {
        text.push_str(&format!("part {step} {}", "y".repeat(900)));
        let next = with_reply(&previous, reply(&text, true));
        save(&store, &next, &previous, "reply").await;
        saves.push((wal.metadata().unwrap().len(), text.clone()));
        previous = next;
    }
    assert!(
        saves.windows(2).all(|pair| pair[0].0 < pair[1].0),
        "each save appends to the log, so a shorter log is an earlier crash"
    );
    let log = std::fs::read(&wal).unwrap();
    let mut recovered = 0;
    for pair in saves.windows(2) {
        let ((start, before), (end, after)) = (&pair[0], &pair[1]);
        let middle = start + (end - start) / 2;
        for (cut, expected) in [(middle, before), (end - 1, before), (*end, after)] {
            let crashed = tempfile::tempdir().unwrap();
            let copy = crashed.path().join("host.db");
            std::fs::copy(&path, &copy).unwrap();
            std::fs::write(
                crashed.path().join("host.db-wal"),
                &log[..usize::try_from(cut).unwrap()],
            )
            .unwrap();
            let reopened = open(&copy);
            let found = SessionStore::read(&reopened, |conn| SessionStore::find(conn, "s"))
                .await
                .unwrap()
                .unwrap();
            let shown = match found.session.blocks.get(1).map(|block| &**block) {
                Some(Block::Assistant(block)) => block.text.clone(),
                None => String::new(),
                other => panic!("not the reply: {other:?}"),
            };
            assert_eq!(&shown, expected, "cut at byte {cut}");
            recovered += 1;
            reopened.close().await.unwrap();
        }
    }
    assert_eq!(recovered, 72);
}

const PAGE: usize = 4_096;

const ENDINGS: [&str; 8] = [
    "end ",
    "end\n",
    "end\t \n  ",
    "end\r\n\r\n",
    "end\u{a0} \u{2003} ",
    "end\\n \\",
    "end\"} ",
    "end\",\"streaming\":true} ",
];

type Reply = fn(&str, bool) -> Block;

fn filled_to(stored_bytes: usize, ending: &str, block: Reply) -> String {
    let empty = serde_json::to_string(&block(ending, true)).unwrap().len();
    format!("{}{ending}", "w".repeat(stored_bytes - empty))
}

fn texts_that_end_in_space(block: Reply) -> Vec<String> {
    let mut texts: Vec<String> = [PAGE - 1, PAGE, PAGE + 1, 2 * PAGE, 2 * PAGE + 1]
        .into_iter()
        .flat_map(|bytes| ENDINGS.map(|ending| filled_to(bytes, ending, block)))
        .collect();
    texts.push(format!("end{}", " ".repeat(3 * PAGE)));
    texts.push(format!("end{}", "\n".repeat(3 * PAGE)));
    texts
}

fn with_follow_up(previous: &HostSession, block: Block) -> HostSession {
    let mut next = with_reply(previous, block);
    next.session.blocks.push(Arc::new(Block::User(UserBlock {
        id: "follow-up".to_owned(),
        text: "And then".to_owned(),
        ..UserBlock::default()
    })));
    next
}

async fn assert_every_reader_returns(store: &Store, block: &Block, revision: u64) {
    let json = serde_json::to_string(block).unwrap();
    let wanted = block.clone();
    SessionStore::read(store, move |conn| {
        let found = SessionStore::find(conn, "s")?.unwrap();
        assert_eq!(*found.session.blocks[1], wanted);
        assert_eq!(*SessionStore::blocks(conn, "s")?[1], wanted);
        assert_eq!(SessionStore::block(conn, "s", "reply")?.unwrap(), wanted);
        for view in [SessionView::Full, SessionView::Chat] {
            let Outgoing::Stored(snapshot) = SessionStore::outgoing(conn, "s", None, view, None)?
            else {
                panic!("a first read is a stored snapshot");
            };
            assert_eq!(&*snapshot.blocks[1].json, json);
            assert!(snapshot.to_json()?.contains(&format!(",{json},")));
        }
        let base = Base {
            revision: revision - 1,
            first: None,
        };
        let Outgoing::Sync(SessionSync::Delta { blocks, .. }) =
            SessionStore::outgoing(conn, "s", Some(&base), SessionView::Full, None)?
        else {
            panic!("one revision behind is a delta");
        };
        assert!(blocks.iter().any(|block| **block == wanted));
        Ok(())
    })
    .await
    .unwrap();
    let history = page(
        store,
        AppId::MINICODE,
        SessionsHistoryParams {
            session_id: "s".to_owned(),
            before: "follow-up".to_owned(),
            limit: 1,
            view: SessionView::Full,
            app: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(*history.blocks[0], *block);
}

#[tokio::test]
async fn whitespace_a_reply_ends_in_survives_streaming_and_its_final_save() {
    let wordless = " ".repeat(3 * PAGE);
    for block in [reply as Reply, reasoning] {
        for text in [texts_that_end_in_space(block), vec![wordless.clone()]].concat() {
            let dir = tempfile::tempdir().unwrap();
            let store = open(&dir.path().join("host.db"));
            let first = seeded(&store).await;

            let streaming = with_follow_up(&first, block(&text, true));
            save(&store, &streaming, &first, "reply").await;
            let (body, _) = stored(&store).await;
            let exact = serde_json::to_string(&*streaming.session.blocks[1]).unwrap();
            let padded = if exact.len() > PAGE {
                exact.len().next_power_of_two()
            } else {
                exact.len()
            };
            assert_eq!(body.len(), padded);
            assert_every_reader_returns(&store, &streaming.session.blocks[1], streaming.revision)
                .await;
            let while_streaming = message_hits(&store, "end").await;

            let finished = with_follow_up(&streaming, block(&text, false));
            save(&store, &finished, &streaming, "reply").await;
            let (body, _) = stored(&store).await;
            assert_eq!(
                body,
                serde_json::to_string(&*finished.session.blocks[1]).unwrap()
            );
            assert_every_reader_returns(&store, &finished.session.blocks[1], finished.revision)
                .await;
            assert_eq!(while_streaming, message_hits(&store, "end").await);
            store.close().await.unwrap();
        }
    }
}

#[tokio::test]
async fn whitespace_a_reply_ends_in_survives_a_crash_and_the_restart_after_it() {
    for block in [reply as Reply, reasoning] {
        for text in texts_that_end_in_space(block) {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("host.db");
            let wal = dir.path().join("host.db-wal");
            let store = open(&path);
            let first = seeded(&store).await;
            let mut streaming = with_reply(&first, block(&text, true));
            streaming.status = SessionStatus::Running;
            streaming.run_id = Some("run".to_owned());
            save(&store, &streaming, &first, "reply").await;
            let whole = wal.metadata().unwrap().len();
            let longer = with_reply(&streaming, block(&format!("{text}more"), true));
            save(&store, &longer, &streaming, "reply").await;
            let log = std::fs::read(&wal).unwrap();
            let torn = (usize::try_from(whole).unwrap() + log.len()) / 2;

            let crashed = tempfile::tempdir().unwrap();
            let copy = crashed.path().join("host.db");
            std::fs::copy(&path, &copy).unwrap();
            std::fs::write(crashed.path().join("host.db-wal"), &log[..torn]).unwrap();
            let reopened = open(&copy);
            let shown = SessionStore::read(&reopened, |conn| SessionStore::find(conn, "s"))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(*shown.session.blocks[1], block(&text, true));

            let fence = WorkFence::open(reopened.clone()).await.unwrap();
            recover(
                &reopened,
                &SessionEvents::new(),
                &fence,
                &ManualClock::new(10_000).clock(),
                &None,
                &Arc::from([]),
            )
            .await
            .unwrap();
            let recovered = SessionStore::read(&reopened, |conn| SessionStore::find(conn, "s"))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(recovered.status, SessionStatus::Interrupted);
            assert_eq!(*recovered.session.blocks[1], block(&text, false));
            let (body, _) = stored(&reopened).await;
            assert_eq!(body, serde_json::to_string(&block(&text, false)).unwrap());
            reopened.close().await.unwrap();
            store.close().await.unwrap();
        }
    }
}

use std::path::Path;
use std::sync::Arc;

use minicode_platform::store::{ModuleSchema, Store};
use minicode_protocol::AppId;
use minicode_protocol::history::{SearchHitKind, SessionSearchParams, SessionsHistoryParams};
use minicode_protocol::sessions::{
    AgentRun, Block, HostSession, PreviewKind, PreviewLine, PreviewLineKind, RequestId,
    SessionSync, SessionView, ToolApproval, ToolBlock, ToolPreview, UserBlock,
};
use minicode_transcript::apply::ChangedBlocks;
use rusqlite::Connection;
use tokio_util::sync::CancellationToken;

use super::{SaveEvent, SessionStore};
use crate::core::fixtures::{PROJECT, value};
use crate::history::{page, search};
use crate::sync::{Base, Outgoing};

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

async fn init_project(store: &Store) {
    SessionStore::write(store, |tx| {
        tx.execute(
            "INSERT INTO projects (id, cwd, name) VALUES (?1, '/repo', 'repo')",
            [PROJECT],
        )?;
        Ok(())
    })
    .await
    .unwrap();
}

fn prompt(id: &str, text: &str) -> Block {
    Block::User(UserBlock {
        id: id.to_owned(),
        text: text.to_owned(),
        ..UserBlock::default()
    })
}

fn tool(id: &str, title: &str, detail: Option<&str>) -> Block {
    Block::Tool(ToolBlock {
        id: id.to_owned(),
        call_id: Some(format!("call-{id}")),
        title: title.to_owned(),
        kind: Some("execute".to_owned()),
        status: Some("completed".to_owned()),
        detail: detail.map(str::to_owned),
        preview: None,
        background: false,
        streaming: false,
        approval: None,
        agent_run: None,
    })
}

async fn save_new(store: &Store, session: &HostSession) {
    let session = session.clone();
    SessionStore::write(store, move |tx| {
        SessionStore::save(
            tx,
            &session,
            None,
            &ChangedBlocks::default(),
            &SaveEvent::Changed,
            None,
        )
    })
    .await
    .unwrap();
}

async fn save_update(store: &Store, next: &HostSession, previous: &HostSession, block_id: &str) {
    let (next, previous) = (next.clone(), previous.clone());
    let changed = ChangedBlocks {
        ids: vec![block_id.to_owned()],
        fields: false,
    };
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

async fn stored_row(store: &Store, session_id: &str, block_id: &str) -> (String, Option<String>) {
    let (session_id, block_id) = (session_id.to_owned(), block_id.to_owned());
    store
        .read(move |conn| {
            Ok(conn.query_row(
                "SELECT body, search_text FROM session_blocks \
                 WHERE session_id = ?1 AND block_id = ?2",
                [session_id.as_str(), block_id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .await
        .unwrap()
}

async fn message_hits(store: &Store, query: &str) -> Vec<(String, String, String)> {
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
        .map(|hit| (hit.session_id, hit.block_id.unwrap(), hit.preview))
        .collect()
}

#[tokio::test]
async fn tool_detail_is_stored_once_in_body_and_round_trips_across_all_readers() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir.path().join("host.db"));
    init_project(&store).await;

    let large_detail = format!(
        "start {} unique_detail_marker_42",
        "output line\n".repeat(400)
    );
    let mut full_preview = ToolPreview::new(PreviewKind::Shell);
    full_preview.query = Some("find_query".to_owned());
    full_preview.path = Some("src/main.rs".to_owned());
    full_preview.output = Some("short_output".to_owned());
    full_preview.title = Some("Shell preview".to_owned());
    full_preview.lines = Some(vec![PreviewLine {
        number: Some(1),
        kind: PreviewLineKind::Context,
        text: "preview_line_only".to_owned(),
    }]);

    let heavy_tool = Block::Tool(ToolBlock {
        id: "t-heavy".to_owned(),
        call_id: Some("call-heavy".to_owned()),
        title: "Run cargo test".to_owned(),
        kind: Some("execute".to_owned()),
        status: Some("completed".to_owned()),
        detail: Some(large_detail.clone()),
        preview: Some(full_preview),
        background: false,
        streaming: false,
        approval: None,
        agent_run: None,
    });
    let approval_tool = Block::Tool(ToolBlock {
        id: "t-approval".to_owned(),
        call_id: Some("call-approval".to_owned()),
        title: "Run deploy".to_owned(),
        kind: Some("execute".to_owned()),
        status: Some("pending".to_owned()),
        detail: Some("approve_me_secret_command".to_owned()),
        preview: None,
        background: false,
        streaming: false,
        approval: Some(ToolApproval {
            request_id: RequestId("req-1".to_owned()),
            decided: None,
        }),
        agent_run: None,
    });
    let empty_title_tool = tool("t-empty-title", "", Some("detail_without_title"));
    let plain_tool = tool("t-plain", "Read README.md", None);
    let follow_up = prompt("u-end", "done");

    let session = value(
        "s",
        vec![
            prompt("u-start", "begin"),
            heavy_tool.clone(),
            approval_tool.clone(),
            empty_title_tool.clone(),
            plain_tool.clone(),
            follow_up,
        ],
    );
    save_new(&store, &session).await;

    let (heavy_body, heavy_search) = stored_row(&store, "s", "t-heavy").await;
    assert_eq!(heavy_body, serde_json::to_string(&heavy_tool).unwrap());
    let heavy_search = heavy_search.expect("tool with metadata and detail has search_text");
    assert!(
        !heavy_search.contains("unique_detail_marker_42"),
        "detail must not be duplicated into search_text: {heavy_search:?}"
    );
    assert!(
        heavy_search.len() < 128,
        "search_text should hold only compact metadata, got {} bytes",
        heavy_search.len()
    );
    assert_eq!(
        heavy_search,
        "\nRun cargo test\nfind_query\nsrc/main.rs\nshort_output\nShell preview"
    );

    let (_, empty_title_search) = stored_row(&store, "s", "t-empty-title").await;
    assert_eq!(empty_title_search.as_deref(), Some("\n"));
    let (_, plain_search) = stored_row(&store, "s", "t-plain").await;
    assert_eq!(plain_search.as_deref(), Some("Read README.md"));

    let expected_blocks = session.session.blocks.clone();
    SessionStore::read(&store, move |conn| {
        let found = SessionStore::find(conn, "s")?.unwrap();
        assert_eq!(found.session.blocks, expected_blocks);
        assert_eq!(SessionStore::blocks(conn, "s")?, expected_blocks);
        assert_eq!(
            SessionStore::block(conn, "s", "t-heavy")?.unwrap(),
            heavy_tool
        );
        assert_eq!(
            SessionStore::block(conn, "s", "t-approval")?.unwrap(),
            approval_tool
        );

        let Outgoing::Stored(full_snap) =
            SessionStore::outgoing(conn, "s", None, SessionView::Full, None)?
        else {
            panic!("expected stored full snapshot");
        };
        assert_eq!(
            &*full_snap.blocks[1].json,
            serde_json::to_string(&heavy_tool).unwrap()
        );

        let Outgoing::Stored(chat_snap) =
            SessionStore::outgoing(conn, "s", None, SessionView::Chat, None)?
        else {
            panic!("expected stored chat snapshot");
        };
        let chat_heavy: Block = serde_json::from_str(&chat_snap.blocks[1].json).unwrap();
        let Block::Tool(chat_heavy) = chat_heavy else {
            panic!("expected tool block");
        };
        assert_eq!(chat_heavy.detail, None);
        let chat_approval: Block = serde_json::from_str(&chat_snap.blocks[2].json).unwrap();
        let Block::Tool(chat_approval) = chat_approval else {
            panic!("expected approval tool block");
        };
        assert_eq!(
            chat_approval.detail.as_deref(),
            Some("approve_me_secret_command")
        );
        Ok(())
    })
    .await
    .unwrap();

    let history = page(
        &store,
        AppId::MINICODE,
        SessionsHistoryParams {
            session_id: "s".to_owned(),
            before: "u-end".to_owned(),
            limit: 4,
            view: SessionView::Full,
            app: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(history.blocks.len(), 4);
    assert_eq!(
        *history.blocks[0],
        session.session.blocks[1].as_ref().clone()
    );
    assert_eq!(
        *history.blocks[1],
        session.session.blocks[2].as_ref().clone()
    );
    assert_eq!(
        *history.blocks[2],
        session.session.blocks[3].as_ref().clone()
    );
    assert_eq!(
        *history.blocks[3],
        session.session.blocks[4].as_ref().clone()
    );
}

#[tokio::test]
async fn tool_detail_search_preserves_metadata_escaping_unicode_and_rejects_json_keys() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir.path().join("host.db"));
    init_project(&store).await;

    let long_prefix_tail = format!("{}exact_tail_205", "q".repeat(205));
    let mut rich_preview = ToolPreview::new(PreviewKind::Search);
    rich_preview.query = Some("preview_query_hit".to_owned());
    rich_preview.path = Some("crates/demo/preview_path_hit.rs".to_owned());
    rich_preview.output = Some("preview_output_hit\nsecond line".to_owned());
    rich_preview.title = Some("preview_title_hit".to_owned());
    rich_preview.lines = Some(vec![PreviewLine {
        number: Some(7),
        kind: PreviewLineKind::Context,
        text: "unsearchable_preview_line_xyz".to_owned(),
    }]);

    let special_detail = format!(
        "both_match_detail\n\
         quoted \"alpha\\beta\" and wild 100%_raw\n\
         tab\tctrl\x01end\n\
         unicode café 日本語 😀\n\
         {long_prefix_tail}"
    );
    let rich_tool = Block::Tool(ToolBlock {
        id: "t-rich".to_owned(),
        call_id: Some("unsearchable_call_id_xyz".to_owned()),
        title: "both_match_title".to_owned(),
        kind: Some("execute".to_owned()),
        status: Some("completed".to_owned()),
        detail: Some(special_detail),
        preview: Some(rich_preview),
        background: false,
        streaming: false,
        approval: None,
        agent_run: None,
    });
    let empty_title = tool("t-notitle", "", Some("empty_title_detail_hit"));
    let approval_tool = Block::Tool(ToolBlock {
        id: "t-approve".to_owned(),
        call_id: None,
        title: "Approve".to_owned(),
        kind: Some("execute".to_owned()),
        status: Some("pending".to_owned()),
        detail: Some("approval_detail_hit".to_owned()),
        preview: None,
        background: false,
        streaming: false,
        approval: Some(ToolApproval {
            request_id: RequestId("perm-2".to_owned()),
            decided: None,
        }),
        agent_run: None,
    });

    let mut session = value(
        "main",
        vec![prompt("u", "start"), rich_tool, empty_title, approval_tool],
    );
    session.updated_at = 100;
    save_new(&store, &session).await;

    let mut broken = value(
        "corrupt",
        vec![
            prompt("u", "broken"),
            tool("t-bad", "Bad", Some("some_detail")),
        ],
    );
    broken.updated_at = 200;
    save_new(&store, &broken).await;
    store
        .write(|tx| {
            tx.execute(
                "UPDATE session_blocks SET body = 'not json' \
                 WHERE session_id = 'corrupt' AND block_id = 't-bad'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();

    for (query, expected_block) in [
        ("both_match_title", "t-rich"),
        ("preview_query_hit", "t-rich"),
        ("preview_path_hit.rs", "t-rich"),
        ("preview_output_hit", "t-rich"),
        ("preview_output_hit\nsecond line", "t-rich"),
        ("preview_title_hit", "t-rich"),
        ("BOTH_MATCH_DETAIL", "t-rich"),
        ("quoted \"alpha\\beta\"", "t-rich"),
        ("100%_raw", "t-rich"),
        ("tab\tctrl\x01end", "t-rich"),
        ("and wild 100%_raw\ntab", "t-rich"),
        ("CAFé 日本語 😀", "t-rich"),
        (&long_prefix_tail, "t-rich"),
        ("empty_title_detail_hit", "t-notitle"),
        ("approval_detail_hit", "t-approve"),
    ] {
        let hits = message_hits(&store, query).await;
        assert_eq!(
            hits.len(),
            1,
            "query {query:?} expected 1 hit, got {hits:?}"
        );
        assert_eq!(hits[0].0, "main", "query {query:?}");
        assert_eq!(hits[0].1, expected_block, "query {query:?}");
    }

    let both_hits = message_hits(&store, "both_match").await;
    assert_eq!(both_hits.len(), 1);
    assert_eq!(both_hits[0].2, "both_match_title");

    for non_match in [
        "unsearchable_preview_line_xyz",
        "unsearchable_call_id_xyz",
        "completed",
        "execute",
        "streaming",
        "background",
        "both_match_title\nboth_match_detail",
    ] {
        let hits = message_hits(&store, non_match).await;
        assert!(
            hits.is_empty(),
            "non-searchable query {non_match:?} should not match, got {hits:?}"
        );
    }

    let mut legacy = value(
        "legacy-row",
        vec![
            prompt("u", "old"),
            tool("t-legacy", "Legacy", Some("pre_change_duplicated_detail")),
        ],
    );
    legacy.updated_at = 50;
    save_new(&store, &legacy).await;
    store
        .write(|tx| {
            tx.execute(
                "UPDATE session_blocks SET search_text = 'Legacy\npre_change_duplicated_detail' \
                 WHERE session_id = 'legacy-row' AND block_id = 't-legacy'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        message_hits(&store, "pre_change_duplicated_detail").await,
        vec![(
            "legacy-row".to_owned(),
            "t-legacy".to_owned(),
            "pre_change_duplicated_detail".to_owned(),
        )]
    );

    let mut older_real = value(
        "older-real",
        vec![
            prompt("u", "old"),
            tool("t-real", "Check", Some("actual status in detail")),
            tool("t-lines", "Check", Some("ls -la\nls -la")),
        ],
    );
    older_real.updated_at = 1;
    save_new(&store, &older_real).await;
    let mut command = tool("t-decoy", "ls -la", Some("plain output without keyword"));
    if let Block::Tool(tool) = &mut command {
        let mut preview = ToolPreview::new(PreviewKind::Shell);
        preview.title = Some(tool.title.clone());
        tool.preview = Some(preview);
    }
    for index in 0..405 {
        let mut decoy = value(
            &format!("decoy-{index:03}"),
            vec![prompt("u", "decoy"), command.clone()],
        );
        decoy.updated_at = 1_000 + index as i64;
        save_new(&store, &decoy).await;
    }
    let status_hits = message_hits(&store, "status").await;
    assert_eq!(
        message_hits(&store, "ls -la\nls -la").await,
        vec![(
            "older-real".to_owned(),
            "t-lines".to_owned(),
            "ls -la ls -la".to_owned(),
        )]
    );
    assert_eq!(
        status_hits,
        vec![(
            "older-real".to_owned(),
            "t-real".to_owned(),
            "actual status in detail".to_owned(),
        )]
    );
}

#[tokio::test]
async fn live_tool_rewrites_update_and_clear_detail_without_duplicating_search_text() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir.path().join("host.db"));
    init_project(&store).await;

    let s1 = value("s", vec![prompt("u", "go"), tool("t", "Build", None)]);
    save_new(&store, &s1).await;
    assert_eq!(
        stored_row(&store, "s", "t").await.1.as_deref(),
        Some("Build")
    );

    let mut s2 = s1.clone();
    s2.revision += 1;
    s2.session.blocks[1] = Arc::new(tool("t", "Build", Some("first_live_detail")));
    save_update(&store, &s2, &s1, "t").await;
    assert_eq!(
        stored_row(&store, "s", "t").await.1.as_deref(),
        Some("\nBuild")
    );
    assert_eq!(message_hits(&store, "first_live_detail").await.len(), 1);

    let mut s3 = s2.clone();
    s3.revision += 1;
    s3.session.blocks[1] = Arc::new(tool("t", "Build", Some("second_live_detail")));
    save_update(&store, &s3, &s2, "t").await;
    assert_eq!(
        stored_row(&store, "s", "t").await.1.as_deref(),
        Some("\nBuild")
    );
    assert!(message_hits(&store, "first_live_detail").await.is_empty());
    assert_eq!(message_hits(&store, "second_live_detail").await.len(), 1);

    let base = Base {
        revision: s2.revision,
        first: None,
    };
    let delta = SessionStore::read(&store, move |conn| {
        SessionStore::outgoing(conn, "s", Some(&base), SessionView::Full, None)
    })
    .await
    .unwrap();
    let Outgoing::Sync(SessionSync::Delta { blocks, .. }) = delta else {
        panic!("expected delta after live tool rewrite");
    };
    assert_eq!(blocks, vec![Arc::clone(&s3.session.blocks[1])]);

    let mut s4 = s3.clone();
    s4.revision += 1;
    s4.session.blocks[1] = Arc::new(tool("t", "Build", Some("   ")));
    save_update(&store, &s4, &s3, "t").await;
    assert_eq!(
        stored_row(&store, "s", "t").await.1.as_deref(),
        Some("Build")
    );
    assert!(message_hits(&store, "second_live_detail").await.is_empty());

    let mut s5 = s4.clone();
    s5.revision += 1;
    s5.session.blocks[1] = Arc::new(tool("t", "Build", None));
    save_update(&store, &s5, &s4, "t").await;
    assert_eq!(
        stored_row(&store, "s", "t").await.1.as_deref(),
        Some("Build")
    );
}

#[tokio::test]
async fn tool_without_detail_never_reads_body_overflow_pages_on_miss() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.db");
    let store = open(&path);
    init_project(&store).await;

    let big_prompt = "z".repeat(64 * 1024);
    let session = value(
        "s",
        vec![
            prompt("u", "start"),
            Block::Tool(ToolBlock {
                id: "t-nodetail".to_owned(),
                call_id: None,
                title: "Delegate".to_owned(),
                kind: None,
                status: Some("completed".to_owned()),
                detail: None,
                preview: None,
                background: false,
                streaming: false,
                approval: None,
                agent_run: Some(AgentRun {
                    name: "worker".to_owned(),
                    prompt: Some(big_prompt),
                    ..AgentRun::default()
                }),
            }),
        ],
    );
    save_new(&store, &session).await;
    store.close().await.unwrap();

    let page_size: usize = Connection::open(&path)
        .unwrap()
        .query_row("PRAGMA page_size", [], |row| row.get::<_, i64>(0))
        .unwrap()
        .try_into()
        .unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    let past_eof = u32::try_from(bytes.len() / page_size + 100).unwrap();
    let mut broken = 0;
    for page in bytes.chunks_mut(page_size).skip(1) {
        if page[4..].iter().all(|byte| *byte == b'z') {
            page[..4].copy_from_slice(&past_eof.to_be_bytes());
            broken += 1;
        }
    }
    assert!(broken > 1, "tool body must span overflow pages");
    std::fs::write(&path, bytes).unwrap();

    let reopened = open(&path);
    assert!(message_hits(&reopened, "absent_query_999").await.is_empty());
    reopened.close().await.unwrap();
}

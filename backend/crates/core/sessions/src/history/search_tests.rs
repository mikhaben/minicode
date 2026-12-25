use rusqlite::{Connection, params};
use tokio_util::sync::CancellationToken;

use minicode_platform::store::{ModuleSchema, Store};
use minicode_protocol::AppId;
use minicode_protocol::history::{SearchHitKind, SessionSearchParams};
use minicode_protocol::sessions::{AssistantBlock, Block, ToolBlock, UserBlock};
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;

use super::super::SCHEMA;
use super::legacy::ALL_CANDIDATES;
use super::search::scan;
use super::{search, search_text};

async fn fresh_store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(
        &dir.path().join("host.db"),
        &[
            ModuleSchema {
                id: "backend",
                schema: BACKEND_SCHEMA,
                migrations: &[],
            },
            ModuleSchema {
                id: "sessions",
                schema: SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap();
    store
        .write(|tx| {
            tx.execute_batch("INSERT INTO projects (id, cwd, name) VALUES ('p', '/p', 'p');")?;
            Ok(())
        })
        .await
        .unwrap();
    (dir, store)
}

fn user_block(id: &str, text: &str) -> Block {
    Block::User(UserBlock {
        id: id.to_owned(),
        text: text.to_owned(),
        ..UserBlock::default()
    })
}

fn assistant_block(id: &str, text: &str) -> Block {
    Block::Assistant(AssistantBlock {
        id: id.to_owned(),
        text: text.to_owned(),
        streaming: false,
    })
}

fn tool_block(id: &str, title: &str, detail: &str) -> Block {
    Block::Tool(ToolBlock {
        id: id.to_owned(),
        call_id: None,
        title: title.to_owned(),
        kind: None,
        status: Some("completed".to_owned()),
        detail: Some(detail.to_owned()),
        preview: None,
        background: false,
        streaming: false,
        approval: None,
        agent_run: None,
    })
}

fn insert_session(
    tx: &rusqlite::Transaction<'_>,
    project_id: &str,
    id: &str,
    title: &str,
    updated_at: i64,
    archived: i64,
    body: &str,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO sessions (id, project_id, app, status, revision, created_at, \
         updated_at, title, harness, archived, has_user_message, needs_input, body) \
         VALUES (?1, ?2, 'minicode', 'idle', 1, ?4, ?4, ?3, 'claude', ?5, 1, 0, ?6)",
        params![id, project_id, title, updated_at, archived, body],
    )?;
    Ok(())
}

fn insert_block(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
    ord: i64,
    block: &Block,
) -> rusqlite::Result<()> {
    let body = serde_json::to_string(block).unwrap();
    let st = search_text(block);
    tx.execute(
        "INSERT INTO session_blocks (session_id, block_id, ord, revision, body, search_text) \
         VALUES (?1, ?2, ?3, 1, ?4, ?5)",
        params![session_id, block.id(), ord, body, st],
    )?;
    Ok(())
}

#[tokio::test]
async fn ranked_search_prefers_recent_exact_phrase_over_older_and_looser_sessions() {
    let (_dir, store) = fresh_store().await;
    let day = 24 * 60 * 60 * 1_000_i64;
    let now = 1_800_000_000_000_i64;
    store
        .write(move |tx| {
            insert_session(
                tx,
                "p",
                "old-phrase",
                "Legacy refactor",
                now - 60 * day,
                0,
                "{}",
            )?;
            for n in 0..5 {
                insert_block(
                    tx,
                    "old-phrase",
                    n,
                    &user_block(&format!("u{n}"), "please fix auth refresh token flow"),
                )?;
            }
            insert_session(
                tx,
                "p",
                "recent-phrase",
                "Work item",
                now - 2 * day,
                0,
                "{}",
            )?;
            insert_block(
                tx,
                "recent-phrase",
                0,
                &tool_block("t0", "grep", "fix auth refresh token"),
            )?;
            insert_block(
                tx,
                "recent-phrase",
                1,
                &assistant_block("a1", "working on fix auth refresh token"),
            )?;
            insert_block(
                tx,
                "recent-phrase",
                2,
                &user_block("u2", "we need to fix auth refresh token now"),
            )?;

            insert_session(
                tx,
                "p",
                "recent-auto-archived",
                "Auto archived chat",
                now - day,
                1,
                r#"{"archivedBy":{"kind":"daemon"}}"#,
            )?;
            insert_block(
                tx,
                "recent-auto-archived",
                0,
                &user_block("u0", "fix auth refresh token before release"),
            )?;

            insert_session(
                tx,
                "p",
                "recent-manual-archived",
                "Manually shelved",
                now - day / 2,
                1,
                r#"{"archivedBy":{"kind":"user"}}"#,
            )?;
            insert_block(
                tx,
                "recent-manual-archived",
                0,
                &user_block("u0", "fix auth refresh token experiment"),
            )?;

            insert_session(tx, "p", "recent-tool-only", "Log grep", now, 0, "{}")?;
            insert_block(tx, "recent-tool-only", 0, &user_block("u0", "run grep"))?;
            insert_block(
                tx,
                "recent-tool-only",
                1,
                &tool_block("t1", "Grep", "fix auth refresh token"),
            )?;

            insert_session(tx, "p", "recent-near", "Token work", now, 0, "{}")?;
            insert_block(
                tx,
                "recent-near",
                0,
                &user_block("u0", "fix the broken auth session token refresh quickly"),
            )?;

            insert_session(tx, "p", "recent-cross", "Fix login flow", now, 0, "{}")?;
            insert_block(
                tx,
                "recent-cross",
                0,
                &user_block("u0", "auth refresh token expired"),
            )?;

            insert_session(
                tx,
                "p",
                "old-unrelated",
                "Unrelated old chat",
                now - 30 * day,
                0,
                "{}",
            )?;
            insert_block(
                tx,
                "old-unrelated",
                0,
                &user_block("u0", "only mentions auth here"),
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let ranked = search(
        &store,
        AppId::MINICODE,
        SessionSearchParams {
            app: None,
            query: "fix auth refresh token".to_owned(),
            project_id: None,
            include_archived: true,
            per_session: true,
            limit: 80,
        },
        CancellationToken::new(),
    )
    .await
    .unwrap();

    let messages: Vec<(&str, Option<u8>, bool, Option<&str>)> = ranked
        .hits
        .iter()
        .filter(|hit| hit.kind == SearchHitKind::Message)
        .map(|hit| {
            (
                hit.session_id.as_str(),
                hit.match_tier,
                hit.archived,
                hit.role.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        messages,
        vec![
            ("recent-auto-archived", Some(1), true, Some("user")),
            ("recent-phrase", Some(1), false, Some("user")),
            ("old-phrase", Some(1), false, Some("user")),
            ("recent-manual-archived", Some(1), true, Some("user")),
            ("recent-near", Some(2), false, Some("user")),
            ("recent-cross", Some(4), false, Some("user")),
        ]
    );

    let live_only = search(
        &store,
        AppId::MINICODE,
        SessionSearchParams {
            app: None,
            query: "fix auth refresh token".to_owned(),
            project_id: None,
            include_archived: false,
            per_session: true,
            limit: 80,
        },
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert!(live_only.hits.iter().all(|hit| !hit.archived));
    assert_eq!(
        live_only
            .hits
            .iter()
            .filter(|hit| hit.kind == SearchHitKind::Message)
            .map(|hit| hit.session_id.as_str())
            .collect::<Vec<_>>(),
        vec!["recent-phrase", "old-phrase", "recent-near", "recent-cross"]
    );
}

#[tokio::test]
async fn legacy_search_keeps_all_substring_and_tool_hits_alongside_exact_word_hit() {
    let (_dir, store) = fresh_store().await;
    store
        .write(|tx| {
            insert_session(tx, "p", "exact-word", "Chat A", 300, 0, "{}")?;
            insert_block(tx, "exact-word", 0, &user_block("u0", "needle"))?;

            insert_session(tx, "p", "mid-word", "Chat B", 200, 0, "{}")?;
            insert_block(tx, "mid-word", 0, &user_block("u0", "pinneedle"))?;

            insert_session(tx, "p", "tool-hit", "Chat C", 100, 0, "{}")?;
            insert_block(
                tx,
                "tool-hit",
                0,
                &tool_block("t0", "shell", "run pinneedle"),
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let legacy = search(
        &store,
        AppId::MINICODE,
        SessionSearchParams {
            app: None,
            query: "needle".to_owned(),
            project_id: None,
            include_archived: false,
            per_session: false,
            limit: 80,
        },
        CancellationToken::new(),
    )
    .await
    .unwrap();

    let ids: Vec<&str> = legacy.hits.iter().map(|h| h.session_id.as_str()).collect();
    assert_eq!(ids, vec!["exact-word", "mid-word", "tool-hit"]);
}

#[tokio::test]
async fn ranked_search_scopes_before_limiting_across_projects_and_many_sessions() {
    let (_dir, store) = fresh_store().await;
    let now = 1_800_000_000_000_i64;
    store
        .write(move |tx| {
            tx.execute_batch("INSERT INTO projects (id, cwd, name) VALUES ('q', '/q', 'q');")?;
            insert_session(tx, "p", "p-only", "Target chat", now - 10_000, 0, "{}")?;
            insert_block(tx, "p-only", 0, &user_block("u0", "sharedterm phrase"))?;

            insert_session(tx, "q", "q-flood", "Flood chat", now, 0, "{}")?;
            for b in 0..2_100 {
                insert_block(
                    tx,
                    "q-flood",
                    b,
                    &user_block(&format!("qb{b}"), "sharedterm phrase"),
                )?;
            }

            for s in 0..250 {
                let sid = format!("p-recent-{s:03}");
                insert_session(tx, "p", &sid, "Batch", now - s * 1_000, 0, "{}")?;
                for b in 0..10 {
                    insert_block(tx, &sid, b, &user_block(&format!("b{b}"), "highfreq term"))?;
                }
            }
            Ok(())
        })
        .await
        .unwrap();

    let scoped = search(
        &store,
        AppId::MINICODE,
        SessionSearchParams {
            app: None,
            query: "sharedterm".to_owned(),
            project_id: Some("p".to_owned()),
            include_archived: true,
            per_session: true,
            limit: 80,
        },
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        scoped
            .hits
            .iter()
            .map(|h| h.session_id.as_str())
            .collect::<Vec<_>>(),
        vec!["p-only"]
    );

    let newest = search(
        &store,
        AppId::MINICODE,
        SessionSearchParams {
            app: None,
            query: "highfreq".to_owned(),
            project_id: Some("p".to_owned()),
            include_archived: true,
            per_session: true,
            limit: 5,
        },
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        newest
            .hits
            .iter()
            .map(|h| h.session_id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "p-recent-000",
            "p-recent-001",
            "p-recent-002",
            "p-recent-003",
            "p-recent-004",
        ]
    );
}

#[tokio::test]
async fn ranked_search_matches_diacritics_excludes_tools_from_fts_and_orders_exact_message_before_loose_title()
 {
    let (_dir, store) = fresh_store().await;
    store
        .write(|tx| {
            insert_session(tx, "p", "diacritic", "Accent check", 500, 0, "{}")?;
            insert_block(tx, "diacritic", 0, &user_block("u0", "café"))?;

            insert_session(tx, "p", "tool-session", "Tool work", 600, 0, "{}")?;
            insert_block(tx, "tool-session", 0, &tool_block("t0", "Shell", "tool output"))?;
            let updated_tool = tool_block("t0", "Shell", "tool output streaming update");
            tx.execute(
                "UPDATE session_blocks SET body = ?1, search_text = ?2 WHERE session_id = 'tool-session' AND block_id = 't0'",
                params![serde_json::to_string(&updated_tool).unwrap(), search_text(&updated_tool)],
            )?;

            insert_session(tx, "p", "loose-title", "refresh old broken auth token fix", 900, 0, "{}")?;
            insert_session(tx, "p", "exact-msg", "Daily notes", 800, 0, "{}")?;
            insert_block(tx, "exact-msg", 0, &user_block("u0", "fix auth token"))?;
            Ok(())
        })
        .await
        .unwrap();

    let tool_doc_count: i64 = store
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT count(*) FROM search_block_docs WHERE session_id = 'tool-session'",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(tool_doc_count, 0);

    let accent = search(
        &store,
        AppId::MINICODE,
        SessionSearchParams {
            app: None,
            query: "cafe".to_owned(),
            project_id: None,
            include_archived: true,
            per_session: true,
            limit: 10,
        },
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(
        accent
            .hits
            .iter()
            .map(|h| h.session_id.as_str())
            .collect::<Vec<_>>(),
        vec!["diacritic"]
    );

    let top_one = search(
        &store,
        AppId::MINICODE,
        SessionSearchParams {
            app: None,
            query: "fix auth token".to_owned(),
            project_id: None,
            include_archived: true,
            per_session: true,
            limit: 1,
        },
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(top_one.hits.len(), 1);
    assert_eq!(top_one.hits[0].session_id, "exact-msg");
    assert_eq!(top_one.hits[0].kind, SearchHitKind::Message);
    assert_eq!(top_one.hits[0].match_tier, Some(1));
}

#[tokio::test]
async fn fts_index_survives_vacuum_into_updates_and_deletes() {
    let (dir, store) = fresh_store().await;
    store
        .write(|tx| {
            for n in 1..=4 {
                insert_session(
                    tx,
                    "p",
                    &format!("s{n}"),
                    &format!("Session {n} alpha"),
                    n as i64 * 100,
                    0,
                    "{}",
                )?;
                insert_block(
                    tx,
                    &format!("s{n}"),
                    0,
                    &user_block("u1", &format!("body token number_{n}")),
                )?;
            }
            tx.execute("DELETE FROM sessions WHERE id IN ('s1', 's2')", [])?;
            tx.execute(
                "UPDATE sessions SET title = 'Renamed zebra title' WHERE id = 's3'",
                [],
            )?;
            let updated = user_block("u1", "updated quartz phrase");
            tx.execute(
                "UPDATE session_blocks SET body = ?1, search_text = ?2 WHERE session_id = 's4' AND block_id = 'u1'",
                params![serde_json::to_string(&updated).unwrap(), search_text(&updated)],
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let backup = dir.path().join("vacuumed.db");
    store.close().await.unwrap();
    Connection::open(dir.path().join("host.db"))
        .unwrap()
        .execute("VACUUM INTO ?1", [backup.to_str().unwrap()])
        .unwrap();

    let conn = Connection::open(&backup).unwrap();
    let query_backup = |q: &str| {
        scan(
            &conn,
            AppId::MINICODE,
            &SessionSearchParams {
                app: None,
                query: q.to_owned(),
                project_id: None,
                include_archived: true,
                per_session: true,
                limit: 80,
            },
            &CancellationToken::new(),
        )
        .unwrap()
    };
    assert!(query_backup("number_1").hits.is_empty());
    assert!(query_backup("number_4").hits.is_empty());
    assert_eq!(
        query_backup("Renamed zebra")
            .hits
            .iter()
            .map(|h| h.session_id.as_str())
            .collect::<Vec<_>>(),
        vec!["s3"]
    );
    assert_eq!(
        query_backup("updated quartz phrase")
            .hits
            .iter()
            .map(|h| h.session_id.as_str())
            .collect::<Vec<_>>(),
        vec!["s4"]
    );
}

#[tokio::test]
#[ignore = "manual release benchmark comparing FTS5 search against full LIKE scan"]
async fn fts_search_benchmark_500_sessions_10k_blocks() {
    let (_dir, store) = fresh_store().await;
    let now = 1_800_000_000_000_i64;
    store
        .write(move |tx| {
            let mut sess_stmt = tx.prepare(
                "INSERT INTO sessions (id, project_id, app, status, revision, created_at, \
                 updated_at, title, harness, archived, has_user_message, needs_input, body) \
                 VALUES (?1, 'p', 'minicode', 'idle', 1, ?2, ?2, ?3, 'claude', 0, 1, 0, '{}')",
            )?;
            let mut block_stmt = tx.prepare(
                "INSERT INTO session_blocks (session_id, block_id, ord, revision, body, search_text) \
                 VALUES (?1, ?2, ?3, 1, ?4, ?5)",
            )?;
            for s in 0..500usize {
                let sid = format!("bench-{s:04}");
                let ts = now - (s as i64) * 3_600_000;
                sess_stmt.execute(params![
                    sid,
                    ts,
                    format!("Session {s:04} module_{:02}", s % 40)
                ])?;
                for b in 0..20usize {
                    let text = if s == 250 && b == 10 {
                        "we should optimize minicode search latency significantly today".to_owned()
                    } else if b % 2 == 0 {
                        format!(
                            "ordinary conversation message {s} block {b} discussing build pipeline \
                             with padding {}",
                            "alpha beta gamma delta ".repeat(20)
                        )
                    } else {
                        format!(
                            "ordinary conversation message {s} block {b} checking workspace tests \
                             with padding {}",
                            "epsilon zeta eta theta ".repeat(20)
                        )
                    };
                    let block = user_block(&format!("b{b:02}"), &text);
                    let body = serde_json::to_string(&block).unwrap();
                    block_stmt.execute(params![sid, format!("b{b:02}"), b as i64, body, text])?;
                }
            }
            Ok(())
        })
        .await
        .unwrap();

    let rare_params = SessionSearchParams {
        app: None,
        query: "optimize minicode search latency".to_owned(),
        project_id: None,
        include_archived: true,
        per_session: true,
        limit: 80,
    };
    let mut fts_rare_us = Vec::new();
    for _ in 0..15 {
        let start = std::time::Instant::now();
        let res = search(
            &store,
            AppId::MINICODE,
            rare_params.clone(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(res.hits.len(), 1);
        assert_eq!(res.hits[0].session_id, "bench-0250");
        fts_rare_us.push(start.elapsed().as_micros());
    }
    fts_rare_us.sort();

    let split_params = SessionSearchParams {
        app: None,
        query: "build workspace".to_owned(),
        project_id: None,
        include_archived: true,
        per_session: true,
        limit: 80,
    };
    let mut fts_split_us = Vec::new();
    for _ in 0..15 {
        let start = std::time::Instant::now();
        let res = search(
            &store,
            AppId::MINICODE,
            split_params.clone(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(res.hits.len(), 40);
        assert_eq!(res.hits[0].session_id, "bench-0000");
        fts_split_us.push(start.elapsed().as_micros());
    }
    fts_split_us.sort();

    let like_us = store
        .read(|conn| {
            let mut times = Vec::new();
            for _ in 0..5 {
                let start = std::time::Instant::now();
                let mut stmt = conn.prepare(ALL_CANDIDATES)?;
                let rows: Vec<String> = stmt
                    .query_map(
                        params![
                            "%optimize minicode search latency%",
                            "%optimize minicode search latency%",
                            true,
                            "minicode"
                        ],
                        |row| row.get(0),
                    )?
                    .collect::<Result<_, _>>()?;
                assert_eq!(rows, vec!["bench-0250"]);
                times.push(start.elapsed().as_micros());
            }
            Ok(times)
        })
        .await
        .unwrap();
    let mut like_sorted = like_us;
    like_sorted.sort();
    eprintln!(
        "BENCH backend_10k_blocks: fts_rare_ms={:.3} fts_split_ms={:.3} like_median_ms={:.3}",
        fts_rare_us[fts_rare_us.len() / 2] as f64 / 1000.0,
        fts_split_us[fts_split_us.len() / 2] as f64 / 1000.0,
        like_sorted[like_sorted.len() / 2] as f64 / 1000.0,
    );
}

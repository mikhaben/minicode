use std::sync::Arc;

use minicode_client::{CallError, Client, Subscription};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::AppId;
use minicode_protocol::history::{SessionsHistory, SessionsHistoryParams};
use minicode_protocol::sessions::{
    Block, HostSession, SessionSync, SessionTopic, SessionTopicParams, SessionView, SessionWindow,
    SnapshotWindow, ToolBlock, UserBlock,
};
use minicode_protocol::{EndReason, ServerFrame};
use serde_json::json;

use super::topics::{apply, sync_step};
use super::{Host, assistant, changed, fields, next};
use crate::client::SchemaCheck;
use crate::transport::{Raw, hello, sub};

fn turn(n: usize) -> Block {
    Block::User(UserBlock {
        id: format!("u{n}"),
        text: format!("Turn {n}"),
        started_at: Some(1_000 + n as i64),
        ..UserBlock::default()
    })
}

fn tool(n: usize, title: &str) -> Block {
    Block::Tool(ToolBlock {
        id: format!("t{n}"),
        call_id: Some(format!("call-{n}")),
        title: title.to_owned(),
        kind: Some("execute".to_owned()),
        status: Some("completed".to_owned()),
        detail: None,
        preview: None,
        background: false,
        streaming: false,
        approval: None,
        agent_run: None,
    })
}

fn turns(count: usize) -> Vec<Block> {
    (0..count)
        .flat_map(|n| [turn(n), tool(n, "ls"), assistant(&format!("a{n}"), "Done")])
        .collect()
}

fn ids(value: &HostSession) -> Vec<String> {
    value
        .session
        .blocks
        .iter()
        .map(|block| block.id().to_owned())
        .collect()
}

fn from_turn(value: &HostSession, n: usize) -> Vec<String> {
    ids(value)[n * 3..].to_vec()
}

async fn host_with(count: usize) -> (Host, HostSession) {
    let host = Host::start().await;
    let value = host.fixture.session("s1", turns(count));
    host.publish(&value, None, fields()).await;
    (host, value)
}

struct Subscribed {
    _client: Client,
    subscription: Subscription<SessionTopic>,
}

impl Subscribed {
    async fn open(
        host: &Host,
        check: &SchemaCheck,
        window: Option<u32>,
        cursor: Option<String>,
    ) -> Subscribed {
        let client = host.client("window", check).await;
        let params = SessionTopicParams {
            app: None,
            session_id: "s1".to_owned(),
            view: SessionView::Full,
            window: window.map(|turns| SessionWindow { turns }),
        };
        let subscription = client
            .subscribe::<SessionTopic>(params, cursor)
            .await
            .unwrap();
        Subscribed {
            _client: client,
            subscription,
        }
    }

    async fn next(&mut self) -> (SessionSync, String) {
        sync_step(&mut self.subscription).await
    }

    async fn snapshot(&mut self) -> (HostSession, Option<SnapshotWindow>) {
        match self.next().await.0 {
            SessionSync::Snapshot { value, window } => (value, window),
            other => panic!("expected a snapshot, got {other:?}"),
        }
    }
}

async fn windowed(host: &Host, check: &SchemaCheck) -> (Subscribed, HostSession, String) {
    let mut subscribed = Subscribed::open(host, check, Some(3), None).await;
    let (sync, cursor) = subscribed.next().await;
    (subscribed, apply(None, sync), cursor)
}

#[tokio::test]
async fn a_window_sends_only_the_last_turns_and_says_more_exist() {
    let (host, value) = host_with(10).await;
    let check = SchemaCheck::default();
    let (shown, window) = Subscribed::open(&host, &check, Some(3), None)
        .await
        .snapshot()
        .await;
    assert_eq!(ids(&shown), from_turn(&value, 7));
    assert_eq!(
        window,
        Some(SnapshotWindow {
            first_block_id: Some("u7".to_owned()),
            has_older: true,
        })
    );
    let (all, window) = Subscribed::open(&host, &check, Some(20), None)
        .await
        .snapshot()
        .await;
    assert_eq!(ids(&all), ids(&value));
    assert_eq!(
        window,
        Some(SnapshotWindow {
            first_block_id: Some("u0".to_owned()),
            has_older: false,
        })
    );
    check.assert_clean();
}

#[tokio::test]
async fn a_change_inside_the_window_is_a_delta() {
    let (host, value) = host_with(10).await;
    let check = SchemaCheck::default();
    let (mut subscribed, held, _) = windowed(&host, &check).await;
    let added = next(&value, |value| {
        let blocks = &mut value.session.blocks;
        blocks[29] = Arc::new(assistant("a9", "Done, and more"));
        blocks.push(Arc::new(turn(10)));
    });
    host.publish(&added, Some(&value), changed(&["a9", "u10"]))
        .await;
    let (sync, _) = subscribed.next().await;
    let SessionSync::Delta {
        block_ids, blocks, ..
    } = &sync
    else {
        panic!("expected a delta, got {sync:?}");
    };
    assert_eq!(blocks.len(), 2);
    assert_eq!(block_ids.as_ref().map(|ids| ids[0].as_str()), Some("u7"));
    assert_eq!(ids(&apply(Some(&held), sync)), from_turn(&added, 7));
    check.assert_clean();
}

#[tokio::test]
async fn a_change_before_the_window_sends_a_new_snapshot() {
    let (host, value) = host_with(10).await;
    let check = SchemaCheck::default();
    let (mut subscribed, _, _) = windowed(&host, &check).await;
    let edited = next(&value, |value| {
        value.session.blocks[5] = Arc::new(assistant("a1", "Edited"));
    });
    host.publish(&edited, Some(&value), changed(&["a1"])).await;
    let (shown, window) = subscribed.snapshot().await;
    assert_eq!(ids(&shown), from_turn(&edited, 7));
    assert_eq!(window.map(|window| window.has_older), Some(true));
    check.assert_clean();
}

#[tokio::test]
async fn a_rewind_inside_the_window_converges() {
    let (host, value) = host_with(10).await;
    let check = SchemaCheck::default();
    let (mut subscribed, held, _) = windowed(&host, &check).await;
    let rewound = next(&value, |value| value.session.blocks.truncate(27));
    host.publish(&rewound, Some(&value), fields()).await;
    let (sync, _) = subscribed.next().await;
    assert!(matches!(sync, SessionSync::Delta { .. }), "{sync:?}");
    assert_eq!(ids(&apply(Some(&held), sync)), from_turn(&rewound, 7));
    check.assert_clean();
}

#[tokio::test]
async fn a_reconnect_with_a_windowed_cursor_resumes() {
    let (host, value) = host_with(10).await;
    let check = SchemaCheck::default();
    let (subscribed, held, cursor) = windowed(&host, &check).await;
    drop(subscribed);
    let added = next(&value, |value| {
        value.session.blocks.push(Arc::new(turn(10)))
    });
    host.publish(&added, Some(&value), changed(&["u10"])).await;
    let mut again = Subscribed::open(&host, &check, Some(3), Some(cursor)).await;
    let (sync, _) = again.next().await;
    assert!(matches!(sync, SessionSync::Delta { .. }), "{sync:?}");
    assert_eq!(ids(&apply(Some(&held), sync)), from_turn(&added, 7));
    check.assert_clean();
}

#[tokio::test]
async fn a_reconnect_with_a_larger_window_gets_a_snapshot() {
    let (host, value) = host_with(10).await;
    let check = SchemaCheck::default();
    let (_, _, cursor) = windowed(&host, &check).await;
    let (shown, _) = Subscribed::open(&host, &check, Some(5), Some(cursor))
        .await
        .snapshot()
        .await;
    assert_eq!(ids(&shown), from_turn(&value, 5));
    check.assert_clean();
}

#[tokio::test]
async fn a_windowed_cursor_reconnecting_without_a_window_gets_the_full_snapshot() {
    let (host, value) = host_with(10).await;
    let check = SchemaCheck::default();
    let (_, _, cursor) = windowed(&host, &check).await;
    let (shown, window) = Subscribed::open(&host, &check, None, Some(cursor))
        .await
        .snapshot()
        .await;
    assert_eq!(ids(&shown), ids(&value));
    assert_eq!(window, None);
    check.assert_clean();
}

#[tokio::test]
async fn a_full_cursor_reconnecting_with_a_window_gets_a_windowed_snapshot() {
    let (host, value) = host_with(10).await;
    let check = SchemaCheck::default();
    let mut full = Subscribed::open(&host, &check, None, None).await;
    let (_, cursor) = full.next().await;
    let (shown, window) = Subscribed::open(&host, &check, Some(3), Some(cursor))
        .await
        .snapshot()
        .await;
    assert_eq!(ids(&shown), from_turn(&value, 7));
    assert!(window.is_some());
    check.assert_clean();
}

#[tokio::test]
async fn a_window_over_the_cap_names_the_limit() {
    let (host, _) = host_with(1).await;
    let refused = |turns: u32| {
        let host = &host;
        async move {
            let socket = tokio::net::UnixStream::connect(&host.socket).await.unwrap();
            let mut raw = Raw::over(Box::new(socket)).await;
            raw.send(&hello("window-cap")).await;
            assert!(matches!(raw.frame().await, ServerFrame::Welcome(_)));
            let params = json!({"sessionId": "s1", "window": {"turns": turns}});
            raw.send(&sub(1, "session", params, None)).await;
            loop {
                if let ServerFrame::End { reason, error, .. } = raw.frame().await {
                    return (reason, error.expect("the open's error"));
                }
            }
        }
    };
    let (reason, error) = refused(501).await;
    assert_eq!(reason, EndReason::Failed);
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert!(
        error
            .message
            .ends_with("session_window_turns=500, asked for 501"),
        "{}",
        error.message
    );
    let (_, error) = refused(0).await;
    assert_eq!(error.code, ErrorCode::BadRequest);
}

#[tokio::test]
async fn a_native_link_on_an_out_of_window_tool_block_sends_a_new_snapshot() {
    let (host, value) = host_with(10).await;
    let check = SchemaCheck::default();
    let (mut subscribed, _, _) = windowed(&host, &check).await;
    let linked = next(&value, |value| {
        value.session.blocks[4] = Arc::new(tool(1, "ls, linked to its agent"));
    });
    host.publish(&linked, Some(&value), changed(&["t1"])).await;
    let (shown, _) = subscribed.snapshot().await;
    assert_eq!(ids(&shown), from_turn(&linked, 7));
    check.assert_clean();
}

#[tokio::test]
async fn an_inserted_context_block_inside_the_window_is_a_delta() {
    let (host, value) = host_with(10).await;
    let check = SchemaCheck::default();
    let (mut subscribed, held, _) = windowed(&host, &check).await;
    let context = Block::User(UserBlock {
        id: "run-9:context".to_owned(),
        text: "<minicode kind=\"agent\">report</minicode>".to_owned(),
        ..UserBlock::default()
    });
    let inserted = next(&value, |value| {
        value.session.blocks.insert(28, Arc::new(context));
    });
    host.publish(&inserted, Some(&value), changed(&["run-9:context"]))
        .await;
    let (sync, _) = subscribed.next().await;
    assert!(matches!(sync, SessionSync::Delta { .. }), "{sync:?}");
    assert_eq!(ids(&apply(Some(&held), sync)), from_turn(&inserted, 7));
    check.assert_clean();
}

fn served(error: CallError) -> BackendError {
    match error {
        CallError::Server(error) => error,
        other => panic!("the daemon didn't answer: {other}"),
    }
}

fn page_params(before: &str, limit: u32) -> SessionsHistoryParams {
    SessionsHistoryParams {
        session_id: "s1".to_owned(),
        before: before.to_owned(),
        limit,
        view: SessionView::Full,
        app: None,
    }
}

#[tokio::test]
async fn an_oversized_history_page_names_the_limit_and_how_to_continue() {
    let (host, value) = host_with(10).await;
    let check = SchemaCheck::default();
    let client = host.client("history-cap", &check).await;
    let anchor = value.session.blocks.last().unwrap().id();
    let error = served(
        client
            .call::<SessionsHistory>(page_params(anchor, 1001))
            .await
            .unwrap_err(),
    );
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert!(
        error
            .message
            .ends_with("session_history_blocks=1000, asked for 1001")
    );
    assert!(error.message.contains("before cursor"));
    let page = client
        .call::<SessionsHistory>(page_params(anchor, 1000))
        .await
        .unwrap();
    assert_eq!(page.blocks.len(), value.session.blocks.len() - 1);
}

#[tokio::test]
async fn paging_returns_every_older_block_once() {
    let (host, value) = host_with(10).await;
    let check = SchemaCheck::default();
    let (subscribed, held, _) = windowed(&host, &check).await;
    let client = host.client("pager", &check).await;
    let mut seen = ids(&held);
    let mut before = held.session.blocks[0].id().to_owned();
    let mut pages = 0;
    loop {
        let page = client
            .call::<SessionsHistory>(page_params(&before, 4))
            .await
            .unwrap();
        assert!(page.blocks.len() <= 4);
        let mut ids: Vec<String> = page.blocks.iter().map(|b| b.id().to_owned()).collect();
        ids.append(&mut seen);
        seen = ids;
        pages += 1;
        match page.before {
            Some(next) => {
                assert_eq!(next, seen[0]);
                before = next;
            }
            None => break,
        }
    }
    assert_eq!(seen, ids(&value));
    assert_eq!(pages, 21_usize.div_ceil(4));
    let chat = client
        .call::<SessionsHistory>(SessionsHistoryParams {
            view: SessionView::Chat,
            ..page_params("u7", 3)
        })
        .await
        .unwrap();
    assert_eq!(chat.blocks.len(), 3);
    drop(subscribed);
    check.assert_clean();
}

#[tokio::test]
async fn a_deleted_anchor_is_gone() {
    let (host, value) = host_with(10).await;
    let check = SchemaCheck::default();
    let rewound = next(&value, |value| value.session.blocks.truncate(27));
    host.publish(&rewound, Some(&value), fields()).await;
    let client = host.client("pager", &check).await;
    let error = client
        .call::<SessionsHistory>(page_params("u9", 4))
        .await
        .unwrap_err();
    let error = served(error);
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(error.reason.as_deref(), Some("history_anchor_gone"));
    let over = client
        .call::<SessionsHistory>(page_params("u8", 1_001))
        .await
        .unwrap_err();
    let over = served(over);
    assert_eq!(over.code, ErrorCode::LimitExceeded);
    assert!(
        over.message
            .ends_with("session_history_blocks=1000, asked for 1001"),
        "{}",
        over.message
    );
    let none = client
        .call::<SessionsHistory>(page_params("u8", 0))
        .await
        .unwrap_err();
    assert_eq!(served(none).code, ErrorCode::BadRequest);
    check.assert_clean();
}

#[tokio::test]
async fn another_apps_history_is_not_found() {
    let (host, _) = host_with(10).await;
    let check = SchemaCheck::default();
    let minibot = host
        .client_of("minibot", &check, AppId::new("minibot"))
        .await;
    let error = minibot
        .call::<SessionsHistory>(page_params("u7", 4))
        .await
        .unwrap_err();
    let error = served(error);
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(error.reason.as_deref(), Some("session_not_found"));
    check.assert_clean();
}

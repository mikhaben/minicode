use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use minicode_client::{Step, Subscription};
use minicode_protocol::sessions::{
    ApprovalDecision, Block, Compaction, CompactionOrigin, HostSession, PreviewKind, PreviewLine,
    PreviewLineKind, ReasoningBlock, RequestId, SessionSync, SessionTopic, SessionTopicParams,
    SessionView, SessionsListEvent, SessionsListParams, SessionsListSnapshot, SessionsListTopic,
    ToolApproval, ToolBlock, ToolPreview, UserBlock,
};
use minicode_protocol::{EndReason, Topic};
use minicode_sessions::store::SaveEvent;
use minicode_sessions::store::SessionStore;
use serde::Serialize;

use super::{Host, assistant, changed, fields, next, user};
use crate::client::SchemaCheck;
use crate::support::schema::{SchemaRef, assert_payload};
use crate::support::test_module::WAIT;
use crate::transport::{Raw, hello, sub};
use serde_json::{Value, json};

mod appends;
mod lists;
mod snapshots;
mod sync;
mod views;

async fn append_item(raw: &mut Raw) -> (Value, String) {
    match raw.frame().await {
        minicode_protocol::ServerFrame::Snap { data, cursor, .. }
        | minicode_protocol::ServerFrame::Evt { data, cursor, .. } => (data, cursor),
        other => panic!("expected session data, got {other:?}"),
    }
}

fn streaming(id: &str, text: &str) -> Block {
    Block::Assistant(minicode_protocol::sessions::AssistantBlock {
        id: id.to_owned(),
        text: text.to_owned(),
        streaming: true,
    })
}

fn tool(id: &str, detail: &str) -> Block {
    Block::Tool(ToolBlock {
        id: id.to_owned(),
        call_id: None,
        title: "shell".to_owned(),
        kind: Some("execute".to_owned()),
        status: Some("completed".to_owned()),
        detail: Some(detail.to_owned()),
        preview: None,
        background: false,
        streaming: false,
        approval: None,
        agent_run: None,
    })
}

pub(super) async fn step<T: Topic>(subscription: &mut Subscription<T>) -> Step<T>
where
    T::Snapshot: Serialize,
    T::Event: Serialize,
{
    let step = tokio::time::timeout(WAIT, subscription.next())
        .await
        .expect("the subscription went quiet")
        .expect("the subscription closed")
        .unwrap();
    match &step {
        Step::Snapshot { data, .. } => assert_payload(
            SchemaRef::TopicSnapshot(T::NAME),
            &serde_json::to_value(data).unwrap(),
        ),
        Step::Event { data, .. } => assert_payload(
            SchemaRef::TopicEvent(T::NAME),
            &serde_json::to_value(data).unwrap(),
        ),
        _ => {}
    }
    step
}

pub(super) async fn sync_step(
    subscription: &mut Subscription<SessionTopic>,
) -> (SessionSync, String) {
    match step(subscription).await {
        Step::Snapshot { data, cursor } | Step::Event { data, cursor } => (data, cursor),
        Step::End { reason, .. } => panic!("the session subscription ended {reason:?}"),
        Step::Bytes { .. } | Step::Replay { .. } => panic!("bytes on a session subscription"),
    }
}

pub(super) fn apply(known: Option<&HostSession>, sync: SessionSync) -> HostSession {
    match sync {
        SessionSync::Snapshot { value, .. } => value,
        SessionSync::Unchanged { .. } => known.expect("unchanged needs a known value").clone(),
        SessionSync::Delta {
            mut value,
            block_ids,
            blocks,
            ..
        } => {
            let known = known.expect("a delta needs a known value");
            let mut by_id: HashMap<String, Arc<Block>> = known
                .session
                .blocks
                .iter()
                .map(|block| (block.id().to_owned(), Arc::clone(block)))
                .collect();
            for block in blocks {
                by_id.insert(block.id().to_owned(), block);
            }
            let order = block_ids.unwrap_or_else(|| {
                known
                    .session
                    .blocks
                    .iter()
                    .map(|block| block.id().to_owned())
                    .collect()
            });
            value.session.blocks = order
                .iter()
                .map(|id| {
                    by_id
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| panic!("the delta names {id}, which the client lacks"))
                })
                .collect();
            value
        }
        SessionSync::Unknown => panic!("an unknown sync"),
    }
}

fn subscribe_params(id: &str) -> SessionTopicParams {
    SessionTopicParams {
        app: None,
        session_id: id.to_owned(),
        view: SessionView::Full,
        window: None,
    }
}

fn shell(id: &str, output: &str, approval: Option<ToolApproval>) -> Block {
    Block::Tool(ToolBlock {
        id: id.to_owned(),
        call_id: Some(format!("call-{id}")),
        title: "cargo test".to_owned(),
        kind: Some("execute".to_owned()),
        status: Some("in_progress".to_owned()),
        detail: Some(format!("$ cargo test\n{output}")),
        preview: Some(ToolPreview {
            title: Some("cargo test".to_owned()),
            lines: Some(
                output
                    .lines()
                    .map(|line| PreviewLine {
                        number: None,
                        kind: PreviewLineKind::Context,
                        text: line.to_owned(),
                    })
                    .collect(),
            ),
            output: Some(output.to_owned()),
            ..ToolPreview::new(PreviewKind::Shell)
        }),
        background: false,
        streaming: true,
        approval,
        agent_run: None,
    })
}

fn reasoning(id: &str, text: &str) -> Block {
    Block::Reasoning(ReasoningBlock {
        id: id.to_owned(),
        text: text.to_owned(),
        streaming: false,
    })
}

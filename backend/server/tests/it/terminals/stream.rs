use bytes::Bytes;
use minicode_platform::store::Store;
use minicode_protocol::EndReason;
use minicode_protocol::binary::InputKind;
use minicode_protocol::terminals::{
    TerminalCreateParams, TerminalEvent, TerminalInputAck, TerminalSnapshot,
};
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
use minicode_runtime::{TopicItem, TopicStep, TopicStream, WorkFence};
use minicode_terminal::TestTerminals;

use super::Shell;
use crate::support::daemon::DAEMON_WAIT;

const KEPT: u64 = 2 * 1024 * 1024;

async fn next(stream: &mut dyn TopicStream) -> TopicStep {
    tokio::time::timeout(DAEMON_WAIT, stream.next())
        .await
        .expect("the stream answers")
        .expect("the stream goes on")
}

fn snapshot(item: &TopicItem) -> TerminalSnapshot {
    serde_json::from_value(item.data.to_value()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_behind_the_ring_ends_gap() {
    let shell = Shell::new();
    let sandbox = &shell.sandbox;
    let mut env = sandbox.env();
    for (key, value) in shell.options().env {
        env.0.insert(key.into(), value.into());
    }
    let store = Store::open(
        &sandbox.root().join("host.db"),
        &[minicode_platform::store::ModuleSchema {
            id: "backend",
            schema: BACKEND_SCHEMA,
            migrations: &[],
        }],
    )
    .unwrap();
    let fence = WorkFence::open(store).await.unwrap();
    let terminals = TestTerminals::new(
        crate::support::guard(),
        sandbox.home().to_owned(),
        env,
        fence,
    );
    let created = terminals
        .create(TerminalCreateParams {
            app: None,
            cwd: sandbox.home().display().to_string(),
            cols: 80,
            rows: 24,
            shell: None,
            env: None,
        })
        .await
        .unwrap();
    shell.logged("started ", 1).await;
    let (first, mut stream) = terminals
        .open(&created.terminal_id, None, Some("slow-reader"))
        .unwrap();
    assert_eq!(snapshot(&first).end, 0);

    let input = stream.input().unwrap();
    input
        .input(Bytes::from_static(b"flood 4194304\n"), InputKind::Unit(1))
        .unwrap();
    shell.logged("flood-end 4194304", 1).await;
    let TopicStep::Event(answer) = next(stream.as_mut()).await else {
        panic!("expected the unit's answer");
    };
    let answer: TerminalEvent = serde_json::from_value(answer.data.to_value()).unwrap();
    assert_eq!(
        answer.input_ack,
        Some(TerminalInputAck { seq: 1, applied: 1 })
    );
    assert_eq!(
        next(stream.as_mut()).await,
        TopicStep::End {
            reason: EndReason::Gap,
            resume_cursor: None
        }
    );

    let (first, fresh) = terminals.open(&created.terminal_id, None, None).unwrap();
    let kept = snapshot(&first);
    assert!(kept.truncated);
    assert!(kept.end > KEPT, "the flood fit in what the terminal keeps");
    assert_eq!(kept.replay_bytes, 0);
    drop(fresh);

    terminals.close().await;
}

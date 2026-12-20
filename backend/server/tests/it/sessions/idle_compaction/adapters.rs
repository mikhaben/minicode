use super::native::{native_engine, scenario_lines};
use super::*;
use minicode_protocol::sessions::TurnState;
use minicode_testkit::scenario::{FakeLogRecord, read_log};

struct Adapter {
    native: Box<dyn Harness>,
    model: &'static str,
    lines: Vec<serde_json::Value>,
    compaction: &'static str,
}

fn codex() -> Adapter {
    let mut lines = scenario_lines("codex", "13-compact");
    let compaction = lines.split_off(6);
    lines.extend([
        json!({"expect_stdin":{"method":"turn/start"}}),
        json!({"respond":{"id":"$id","result":{"turn":{"id":"turn_1","status":"inProgress"}}}}),
        json!({"emit":{"method":"turn/completed","params":{"threadId":"thr_1","turn":{"id":"turn_1","status":"completed"}}}}),
    ]);
    lines.extend(compaction);
    Adapter {
        native: minicode_integrations::codex::harness(),
        model: "codex:gpt-5.6",
        lines,
        compaction: "thread/compact/start",
    }
}

fn opencode() -> Adapter {
    let mut lines = scenario_lines("opencode", "daemon-turn");
    let model_choice = lines[12..14].to_vec();
    lines.extend(model_choice);
    lines.extend([
        json!({"expect_http":{"method":"POST","path":"/api/session/fixture_open/compact","auth":{"basic_user":"opencode","password_env":"OPENCODE_SERVER_PASSWORD"}}}),
        json!({"http_respond":{"status":200,"body":{"data":{"id":"compact"}}}}),
        json!({"sse_emit":{"id":"evt","type":"session.execution.started","data":{"sessionID":"fixture_open"}}}),
        json!({"sse_emit":{"id":"evt","type":"session.compaction.ended","data":{"sessionID":"fixture_open","reason":"manual"}}}),
        json!({"sse_emit":{"id":"evt","type":"session.execution.succeeded","data":{"sessionID":"fixture_open"}}}),
    ]);
    Adapter {
        native: minicode_integrations::opencode::harness(),
        model: "opencode:openai/fixture-model",
        lines,
        compaction: "/api/session/fixture_open/compact",
    }
}

fn antigravity() -> Adapter {
    let mut lines = scenario_lines("antigravity", "01-plain-turn");
    lines.extend([
        json!({"expect_stdin":{"method":"session/prompt","params":{"sessionId":"agy_1","prompt":[{"type":"text","text":"/compact"}]}}}),
        json!({"emit":{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"agy_1","update":{"sessionUpdate":"usage_update","used":27952,"size":1_000_000}}}}),
        json!({"respond":{"jsonrpc":"2.0","id":"$id","result":{"stopReason":"end_turn"}}}),
    ]);
    Adapter {
        native: minicode_integrations::antigravity::harness(),
        model: "gemini-3.5-pro",
        lines,
        compaction: "/compact",
    }
}

async fn compacts_once_when_idle(adapter: Adapter) -> minicode_protocol::sessions::HostSession {
    let Adapter {
        native,
        model,
        lines,
        compaction,
    } = adapter;
    let clock = ManualClock::new(START);
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (engine, id) = native_engine(native, model, lines, &clock, count).await;
    let settings = engine
        .fixture
        .sandbox
        .home()
        .join(".gemini/antigravity-cli/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(settings, json!({"toolPermission":"strict"}).to_string()).unwrap();
    engine.send(&id, "first", "hello").await.unwrap();
    engine
        .until(&id, "the first turn settles", |value| {
            value.session.blocks.iter().any(|block| {
                matches!(&**block, Block::User(user)
                    if user.turn.as_ref().is_some_and(|turn| turn.state == TurnState::Settled))
            })
        })
        .await;
    barrier(&engine).await;
    tokio::time::pause();
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    tokio::time::resume();
    let compacted = engine
        .until(&id, "the idle compaction settles", |value| {
            value.session.blocks.iter().any(|block| {
                matches!(&**block, Block::User(user)
                    if user.compaction.as_ref().is_some_and(|compaction| {
                        compaction.origin == CompactionOrigin::Automatic
                    }) && user.turn.as_ref().is_some_and(|turn| turn.state == TurnState::Settled))
            })
        })
        .await;
    barrier(&engine).await;
    tokio::time::pause();
    fire(&engine, &clock, START + 3 * FIFTY_MINUTES).await;
    tokio::time::resume();
    let fixture = engine.stop().await;
    let sent = read_log(&fixture.sandbox.root().join("native.log"))
        .unwrap()
        .into_iter()
        .filter(|record| match record {
            FakeLogRecord::Stdin { stdin, .. } => stdin.contains(&format!("\"{compaction}\"")),
            FakeLogRecord::Http { http, .. } => http.path == compaction,
            _ => false,
        })
        .count();
    assert_eq!(sent, 1, "{model}");
    compacted
}

#[tokio::test]
async fn an_idle_codex_session_is_compacted_once() {
    compacts_once_when_idle(codex()).await;
}

#[tokio::test]
async fn an_idle_opencode_session_is_compacted_once() {
    compacts_once_when_idle(opencode()).await;
}

#[tokio::test]
async fn an_idle_antigravity_session_is_compacted_once_and_forgets_its_old_context() {
    let compacted = compacts_once_when_idle(antigravity()).await;
    assert_eq!(compacted.session.context, None);
}

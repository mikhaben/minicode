use std::sync::Arc;
use std::time::Instant;

use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::api::SessionEvents;
use crate::core::fixtures::{PROJECT, client, value};
use crate::decide::SessionState;
use crate::effects;
use crate::store::{SaveEvent, SessionStore};
use crate::topics::{SessionHandler, SessionsListHandler};
use minicode_harness::api::HarnessEvent;
use minicode_platform::store::{ModuleSchema, Store};
use minicode_protocol::SESSION_APPEND;
use minicode_protocol::sessions::{
    AssistantBlock, Block, HostSession, LatestTurn, PreviewKind, PreviewLine, PreviewLineKind,
    ReasoningBlock, SessionStatus, SessionView, ToolBlock, ToolPreview, TurnState, UserBlock,
};
use minicode_runtime::{CallContext, TopicHandler, TopicItem, TopicStep, TopicStream};
use minicode_transcript::apply::{ChangedBlocks, apply_harness_event};

const CORPUS: [&str; 3] = [
    include_str!("../../../../server/tests/captures/t3code/subagent/codex_transcript.ndjson"),
    include_str!(
        "../../../../server/tests/captures/t3code/claude_background_subagent_lifecycle/claude_transcript.ndjson"
    ),
    include_str!("../../../../server/tests/captures/t3code/pi_compaction/pi_transcript.ndjson"),
];

pub(crate) struct Corpus {
    source: usize,
    at: usize,
}

impl Corpus {
    pub(crate) fn new() -> Corpus {
        Corpus { source: 0, at: 0 }
    }

    pub(crate) fn take(&mut self, len: usize) -> String {
        let mut out = String::with_capacity(len + 4);
        while out.len() < len {
            let text = CORPUS[self.source];
            let mut end = (self.at + len - out.len()).min(text.len());
            while !text.is_char_boundary(end) {
                end += 1;
            }
            out.push_str(&text[self.at..end]);
            self.at = end;
            if self.at == text.len() {
                self.source = (self.source + 1) % CORPUS.len();
                self.at = 0;
            }
        }
        out
    }
}

fn block_id(n: usize) -> String {
    format!("{n:08x}-7d2a-4000-8000-{n:012x}")
}

pub(crate) fn transcript(blocks: usize, bytes: usize) -> Vec<Block> {
    let unit = bytes / (blocks.div_ceil(6) * 38);
    let mut corpus = Corpus::new();
    (0..blocks)
        .map(|n| {
            let id = block_id(n);
            let turn = n / 6;
            match n % 6 {
                0 => Block::User(UserBlock {
                    id,
                    text: corpus.take(unit),
                    started_at: Some(1_000 + turn as i64),
                    turn: Some(LatestTurn {
                        run_id: format!("run-{turn}"),
                        state: TurnState::Settled,
                        error: None,
                        dispatched_at: Some(1_000 + turn as i64),
                        accepted_at: Some(1_001 + turn as i64),
                        ..LatestTurn::default()
                    }),
                    ..UserBlock::default()
                }),
                1 => Block::Reasoning(ReasoningBlock {
                    id,
                    text: corpus.take(4 * unit),
                    streaming: false,
                }),
                5 => Block::Assistant(AssistantBlock {
                    id,
                    text: corpus.take(6 * unit),
                    streaming: false,
                }),
                _ => Block::Tool(ToolBlock {
                    id,
                    call_id: Some(format!("call-{n}")),
                    title: "Run cargo test".to_owned(),
                    kind: Some("execute".to_owned()),
                    status: Some("completed".to_owned()),
                    detail: Some(corpus.take(3 * unit)),
                    preview: Some(ToolPreview {
                        lines: Some(
                            corpus
                                .take(3 * unit)
                                .split('\n')
                                .map(|line| PreviewLine {
                                    number: None,
                                    kind: PreviewLineKind::Context,
                                    text: line.to_owned(),
                                })
                                .collect(),
                        ),
                        output: Some(corpus.take(3 * unit)),
                        ..ToolPreview::new(PreviewKind::Shell)
                    }),
                    background: false,
                    streaming: false,
                    approval: None,
                    agent_run: None,
                }),
            }
        })
        .collect()
}

async fn store(dir: &tempfile::TempDir) -> Store {
    let store = Store::open(
        &dir.path().join("host.db"),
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
    .unwrap();
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO projects (id, cwd, name) VALUES (?1, '/repo', 'repo')",
                [PROJECT],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    store
}

async fn save_new(store: &Store, value: &HostSession) {
    let value = value.clone();
    SessionStore::write(store, move |tx| {
        SessionStore::save(
            tx,
            &value,
            None,
            &ChangedBlocks::default(),
            &SaveEvent::Changed,
            None,
        )
    })
    .await
    .unwrap();
}

fn running(id: &str, blocks: usize, bytes: usize) -> HostSession {
    let mut session = value(id, transcript(blocks, bytes));
    session.status = SessionStatus::Running;
    session.run_id = Some("run-live".to_owned());
    session.session.title = "Fix the flaky sync test".to_owned();
    session.session.blocks.push(Arc::new(Block::User(UserBlock {
        id: block_id(blocks),
        text: "Run the tests and fix what fails".to_owned(),
        started_at: Some(9_000),
        turn: Some(LatestTurn {
            run_id: "run-live".to_owned(),
            state: TurnState::Running,
            error: None,
            dispatched_at: Some(9_000),
            accepted_at: Some(9_001),
            ..LatestTurn::default()
        }),
        ..UserBlock::default()
    })));
    session
}

fn context(features: &[&str]) -> CallContext {
    let mut client = client("bench");
    client.features = features
        .iter()
        .map(|feature| (*feature).to_owned())
        .collect();
    CallContext {
        client,
        connection: 1,
        env: None,
        grant: None,
        command_id: None,
        cancel: CancellationToken::new(),
    }
}

struct Subscriber {
    id: u64,
    stream: Box<dyn TopicStream>,
    bytes: usize,
    last: String,
}

impl Subscriber {
    async fn pull(&mut self) {
        match self.stream.next().await {
            Some(TopicStep::Event(item)) => {
                self.last = frame(self.id, false, &item);
                self.bytes += self.last.len();
            }
            other => panic!("subscription {} stopped: {other:?}", self.id),
        }
    }
}

fn frame(id: u64, snapshot: bool, item: &TopicItem) -> String {
    item.frame_text(id, snapshot, &item.cursor, None)
}

async fn open(
    handler: &dyn TopicHandler,
    id: u64,
    features: &[&str],
    params: serde_json::Value,
) -> (Subscriber, String) {
    let (first, stream) = handler.open(context(features), params, None).await.unwrap();
    let text = frame(id, true, &first);
    (
        Subscriber {
            id,
            stream,
            bytes: 0,
            last: String::new(),
        },
        text,
    )
}

#[derive(Default)]
struct Flushes {
    write: Vec<f64>,
    sessions: Vec<f64>,
    lists: Vec<f64>,
    reads: u64,
    writes: u64,
    session_bytes: Vec<usize>,
    list_bytes: Vec<usize>,
    last_delta: String,
}

#[allow(
    clippy::too_many_arguments,
    reason = "a benchmark's knobs, named at each call"
)]
async fn stream(
    blocks: usize,
    bytes: usize,
    others: usize,
    chat: usize,
    full: usize,
    lists: usize,
    flushes: usize,
    deltas: usize,
) -> Flushes {
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir).await;
    for n in 0..others {
        let mut other = value(&format!("other-{n:04}"), transcript(6, 6_000));
        other.session.title = format!("Session {n}");
        other.updated_at = 100 + n as i64;
        save_new(&store, &other).await;
    }
    let live = running("live", blocks, bytes);
    save_new(&store, &live).await;
    let events = SessionEvents::new();
    let session_handler = SessionHandler {
        store: store.clone(),
        events: events.clone(),
    };
    let list_handler = SessionsListHandler {
        store: store.clone(),
        events: events.clone(),
        agents: None,
    };
    let mut sessions = Vec::new();
    for n in 0..chat + full {
        let view = if n < chat { "chat" } else { "full" };
        let params = json!({"sessionId": "live", "view": view});
        sessions.push(
            open(&session_handler, n as u64, &[SESSION_APPEND], params)
                .await
                .0,
        );
    }
    let mut list_subscribers = Vec::new();
    for n in 0..lists {
        let params = json!({"projectId": PROJECT, "acceptUnchanged": true});
        list_subscribers.push(
            open(&list_handler, 100 + n as u64, &[SESSION_APPEND], params)
                .await
                .0,
        );
    }

    let mut state = SessionState::saved(live);
    let mut corpus = Corpus::new();
    let mut out = Flushes::default();
    let before = store.stats();
    for flush in 0..flushes {
        for _ in 0..deltas {
            let delta = HarnessEvent::MessageDelta {
                text: corpus.take(40),
            };
            let changed = apply_harness_event(&mut state.value.session, &delta);
            state.pending.merge(changed);
        }
        let changed = state.pending.clone();
        let started = Instant::now();
        effects::persist(
            &store,
            &mut state,
            &changed,
            &SaveEvent::Changed,
            10_000 + flush as i64,
            &None,
        )
        .await
        .unwrap();
        let written = Instant::now();
        effects::publish(&events, &state);
        for subscriber in &mut sessions {
            subscriber.pull().await;
        }
        let served = Instant::now();
        for subscriber in &mut list_subscribers {
            subscriber.pull().await;
        }
        let listed = Instant::now();
        out.write.push(micros(written - started));
        out.sessions.push(micros(served - written));
        out.lists.push(micros(listed - served));
    }
    let after = store.stats();
    out.reads = after.reads - before.reads;
    out.writes = after.writes - before.writes;
    out.session_bytes = sessions.iter().map(|s| s.bytes).collect();
    out.list_bytes = list_subscribers.iter().map(|s| s.bytes).collect();
    if let Some(first) = sessions.first_mut() {
        out.last_delta = std::mem::take(&mut first.last);
    }
    out
}

fn keep(name: &str, text: &str) {
    if let Some(dir) = std::env::var_os("MINICODE_PERF_FRAMES") {
        std::fs::write(std::path::Path::new(&dir).join(name), text).unwrap();
    }
}

fn micros(duration: std::time::Duration) -> f64 {
    duration.as_secs_f64() * 1e6
}

fn median(samples: &[f64]) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[sorted.len() / 2]
}

fn percentile(samples: &[f64], p: f64) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

fn report(name: &str, unit: &str, runs: &[Vec<f64>]) {
    let medians: Vec<f64> = runs.iter().map(|run| median(run)).collect();
    let all: Vec<f64> = runs.iter().flatten().copied().collect();
    let low = medians.iter().copied().fold(f64::INFINITY, f64::min);
    let high = medians.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    println!(
        "{name}: median {:.1} {unit} (runs {}, run medians {:.1}..{:.1}, p95 {:.1})",
        median(&medians),
        runs.len(),
        low,
        high,
        percentile(&all, 0.95),
    );
}

const WARMUP: usize = 2;
const RUNS: usize = 10;

#[cfg(test)]
mod tests {
    use super::*;

    const HISTORIES: [usize; 4] = [10, 100, 1_000, 5_000];
    const TURN_BYTES: usize = 15_000;

    fn history(turns: usize) -> HostSession {
        value(
            &format!("history-{turns}"),
            transcript(turns * 6, turns * TURN_BYTES),
        )
    }

    fn snapshot_bytes(value: &HostSession, view: SessionView) -> (usize, usize) {
        let mut shown = value.clone();
        shown.session.blocks = crate::sync::in_view(view, value.session.blocks.clone());
        let mut body = value.clone();
        body.session.blocks = Vec::new();
        let len = |value: HostSession| {
            crate::sync::json_len(&minicode_protocol::sessions::SessionSync::Snapshot {
                value,
                window: None,
            })
            .unwrap()
        };
        (len(shown), len(body))
    }

    #[test]
    fn history_sizes() {
        let mut rows = Vec::new();
        for turns in HISTORIES {
            let session = history(turns);
            for view in [SessionView::Full, SessionView::Chat] {
                let (frame, body) = snapshot_bytes(&session, view);
                println!(
                    "{turns} turns {view:?}: {} blocks, frame {frame} bytes, session body {body}, blocks {}",
                    session.session.blocks.len(),
                    frame - body
                );
                rows.push((turns, view, session.session.blocks.len(), frame, body));
            }
        }
        use SessionView::{Chat, Full};
        assert_eq!(
            rows,
            [
                (10, Full, 60, 179_276, 276),
                (10, Chat, 60, 56_596, 276),
                (100, Full, 600, 1_796_152, 277),
                (100, Chat, 600, 566_946, 277),
                (1_000, Full, 6_000, 17_966_469, 278),
                (1_000, Chat, 6_000, 5_669_218, 278),
                (5_000, Full, 30_000, 89_847_941, 278),
                (5_000, Chat, 30_000, 28_363_155, 278),
            ]
        );
    }

    #[tokio::test]
    #[ignore = "a benchmark: run it in the release profile (see the module docs)"]
    async fn j6_history_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir).await;
        for turns in HISTORIES {
            let session = history(turns);
            save_new(&store, &session).await;
            let id = session.session.id.clone();
            for view in [SessionView::Full, SessionView::Chat] {
                let mut times = Vec::new();
                let mut bytes = 0;
                for run in 0..WARMUP + RUNS {
                    let id = id.clone();
                    let started = Instant::now();
                    let frame =
                        SessionStore::read(&store, move |conn| {
                            match SessionStore::outgoing(conn, &id, None, view, None)? {
                                crate::sync::Outgoing::Stored(stored) => stored.to_json(),
                                other => panic!("expected a stored snapshot, got {other:?}"),
                            }
                        })
                        .await
                        .unwrap();
                    let elapsed = micros(started.elapsed());
                    if run >= WARMUP {
                        times.push(vec![elapsed / 1_000.0]);
                    }
                    bytes = frame.len();
                }
                report(
                    &format!("J6 snapshot of {turns} turns, {view:?}, {bytes} bytes"),
                    "ms",
                    &times,
                );
            }
            let mut times = Vec::new();
            for run in 0..WARMUP + RUNS {
                let id = id.clone();
                let started = Instant::now();
                let found = SessionStore::read(&store, move |conn| SessionStore::find(conn, &id))
                    .await
                    .unwrap();
                let elapsed = micros(started.elapsed());
                assert!(found.is_some());
                if run >= WARMUP {
                    times.push(vec![elapsed / 1_000.0]);
                }
            }
            report(&format!("J6 core load of {turns} turns"), "ms", &times);
        }
    }

    #[tokio::test]
    #[ignore = "a benchmark: run it in the release profile (see the module docs)"]
    async fn j1_streaming_fan_out() {
        let (flushes, deltas) = (100, 5);
        let mut runs: Vec<Flushes> = Vec::new();
        for run in 0..WARMUP + RUNS {
            let measured = stream(300, 1_000_000, 0, 3, 1, 0, flushes, deltas).await;
            if run >= WARMUP {
                runs.push(measured);
            }
        }
        println!(
            "J1: {flushes} flushes of {deltas} deltas, 3 chat + 1 full append subscribers, 301 blocks"
        );
        let total: Vec<Vec<f64>> = runs
            .iter()
            .map(|run| {
                (0..flushes)
                    .map(|n| run.write[n] + run.sessions[n])
                    .collect()
            })
            .collect();
        report("J1 serving per flush (write + subscribers)", "us", &total);
        let sessions: Vec<Vec<f64>> = runs.iter().map(|run| run.sessions.clone()).collect();
        report("J1 subscribers per flush", "us", &sessions);
        let write: Vec<Vec<f64>> = runs.iter().map(|run| run.write.clone()).collect();
        report("J4 store write per flush", "us", &write);
        let run = &runs[0];
        println!(
            "J1 store reads per flush {:.2}, write transactions per flush {:.2}",
            run.reads as f64 / flushes as f64,
            run.writes as f64 / flushes as f64
        );
        for (n, bytes) in run.session_bytes.iter().enumerate() {
            println!(
                "J1 subscriber {n} ({}): {bytes} bytes, {:.0} per flush",
                if n < 3 { "chat" } else { "full" },
                *bytes as f64 / flushes as f64
            );
        }
        keep("j1-delta.json", &run.last_delta);
    }

    #[tokio::test]
    #[ignore = "a benchmark: run it in the release profile (see the module docs)"]
    async fn j2_open_session() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir).await;
        let mut session = value("large", transcript(2_000, 5_000_000));
        session.session.title = "A long session".to_owned();
        save_new(&store, &session).await;
        let handler = SessionHandler {
            store: store.clone(),
            events: SessionEvents::new(),
        };
        for view in [SessionView::Chat, SessionView::Full] {
            let params = json!({"sessionId": "large", "view": view});
            let mut times = Vec::new();
            let mut first = String::new();
            for run in 0..WARMUP + RUNS {
                let started = Instant::now();
                let (_, text) = open(&handler, 1, &[SESSION_APPEND], params.clone()).await;
                let elapsed = micros(started.elapsed());
                if run >= WARMUP {
                    times.push(vec![elapsed / 1_000.0]);
                }
                first = text;
            }
            report(
                &format!("J2 open {view:?} to encoded first frame"),
                "ms",
                &times,
            );
            println!("J2 {view:?} first frame: {} bytes", first.len());
            let name = match view {
                SessionView::Chat => "j2-chat.json",
                _ => "j2-full.json",
            };
            keep(name, &first);
        }
    }

    #[tokio::test]
    #[ignore = "a benchmark: run it in the release profile (see the module docs)"]
    async fn j5_core_load() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir).await;
        save_new(&store, &value("large", transcript(2_000, 5_000_000))).await;
        let mut times = Vec::new();
        for run in 0..WARMUP + RUNS {
            let started = Instant::now();
            let loaded = SessionStore::read(&store, |conn| {
                Ok((
                    SessionStore::find(conn, "large")?,
                    SessionStore::objectives_delivered(conn, "large")?,
                    crate::core::rotation::read_continuation(conn, "large")?,
                ))
            })
            .await
            .unwrap();
            let elapsed = micros(started.elapsed());
            assert!(loaded.0.is_some());
            if run >= WARMUP {
                times.push(vec![elapsed / 1_000.0]);
            }
        }
        report("J5 core load of a 2,000-block session", "ms", &times);
    }

    #[tokio::test]
    #[ignore = "a benchmark: run it in the release profile (see the module docs)"]
    async fn j7_idle_recheck() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir).await;
        let ids: Vec<String> = (0..1_000).map(|n| format!("idle-{n}")).collect();
        for id in &ids {
            save_new(&store, &value(id, transcript(100, 50_000))).await;
        }
        let (mut whole, mut rows) = (Vec::new(), Vec::new());
        for run in 0..WARMUP + RUNS {
            let started = Instant::now();
            for id in &ids {
                let key = id.clone();
                let loaded = SessionStore::read(&store, move |conn| {
                    Ok((
                        SessionStore::find(conn, &key)?,
                        SessionStore::objectives_delivered(conn, &key)?,
                        crate::core::rotation::read_continuation(conn, &key)?,
                    ))
                })
                .await
                .unwrap();
                assert!(loaded.0.is_some());
            }
            let loads = micros(started.elapsed()) / 1_000.0;
            let started = Instant::now();
            for id in &ids {
                let key = id.clone();
                let row = SessionStore::read(&store, move |conn| {
                    crate::core::idle_compaction::idle_row_of(conn, &key)
                })
                .await
                .unwrap();
                assert!(row.is_some());
            }
            let read = micros(started.elapsed()) / 1_000.0;
            if run >= WARMUP {
                whole.push(vec![loads]);
                rows.push(vec![read]);
            }
        }
        report("J7 whole reads of 1,000 idle sessions", "ms", &whole);
        report("J7 row reads of 1,000 idle sessions", "ms", &rows);
    }

    #[tokio::test]
    #[ignore = "a benchmark: run it in the release profile (see the module docs)"]
    async fn j3_session_list() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir).await;
        for n in 0..500 {
            let mut other = value(&format!("other-{n:04}"), transcript(6, 6_000));
            other.session.title = format!("Session {n}");
            other.updated_at = 100 + n as i64;
            save_new(&store, &other).await;
        }
        let handler = SessionsListHandler {
            store: store.clone(),
            events: SessionEvents::new(),
            agents: None,
        };
        let params = json!({"projectId": PROJECT, "acceptUnchanged": true});
        let mut times = Vec::new();
        let mut bytes = 0;
        for run in 0..WARMUP + RUNS {
            let started = Instant::now();
            let (_, text) = open(&handler, 1, &[SESSION_APPEND], params.clone()).await;
            let elapsed = micros(started.elapsed());
            if run >= WARMUP {
                times.push(vec![elapsed / 1_000.0]);
            }
            bytes = text.len();
        }
        report(
            "J3 open sessions.list of 500 to encoded first frame",
            "ms",
            &times,
        );
        println!("J3 first frame: {bytes} bytes");

        let (flushes, deltas) = (100, 5);
        let mut runs: Vec<Flushes> = Vec::new();
        for run in 0..WARMUP + RUNS {
            let measured = stream(300, 1_000_000, 500, 0, 0, 2, flushes, deltas).await;
            if run >= WARMUP {
                runs.push(measured);
            }
        }
        let lists: Vec<Vec<f64>> = runs.iter().map(|run| run.lists.clone()).collect();
        report(
            "J3 two list subscribers per flush, 501 sessions",
            "us",
            &lists,
        );
        let run = &runs[0];
        println!(
            "J3 store reads per flush {:.2}; list bytes {:?}",
            run.reads as f64 / flushes as f64,
            run.list_bytes
        );
    }
}

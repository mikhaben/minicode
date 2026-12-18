use std::io::Write;

use minicode_protocol::sessions::HostSessionSummary;
use minicode_runtime::TopicHandler;

use super::super::memory_audit::{self, Snapshot};
use super::*;
use crate::core::fixtures::client;
use crate::topics::SessionsListHandler;

const HISTORY: [(usize, usize); 3] = [
    (5_000_000, 2_087),
    (14_000_000, 5_844),
    (38_000_000, 12_205),
];

fn take_tool_receipt(label: &str, tool: &str, args: &[&str]) {
    let output = std::process::Command::new(format!("/usr/bin/{tool}"))
        .args(args)
        .arg(std::process::id().to_string())
        .output()
        .unwrap();
    let dir = std::env::var_os("MINICODE_AUDIT_OUTPUT").expect("set MINICODE_AUDIT_OUTPUT");
    let path = PathBuf::from(dir).join(format!("{tool}-{label}.txt"));
    let mut file = std::fs::File::create(path).unwrap();
    writeln!(file, "status {}", output.status).unwrap();
    file.write_all(&output.stdout).unwrap();
    file.write_all(&output.stderr).unwrap();
}

async fn inspect(rig: &HarnessRig, park: Vec<String>, parked_label: Option<String>) -> Snapshot {
    rig.inspect(move |core| {
        for id in park {
            core.park(&id);
        }
        let snapshot = memory_audit::snapshot(core);
        if let Some(label) = parked_label {
            take_tool_receipt(&label, "heap", &["-showSizes", "-noContent"]);
        }
        snapshot
    })
    .await
}

async fn barrier(rig: &HarnessRig, label: &str) -> Snapshot {
    let snapshot = inspect(rig, Vec::new(), None).await;
    snapshot.print(label);
    if matches!(label, "c1-warm" | "c2-warm" | "c2-released") {
        take_tool_receipt(label, "vmmap", &["--summary"]);
        take_tool_receipt(label, "footprint", &[]);
    }
    take_tool_receipt(label, "heap", &["-showSizes", "-noContent"]);
    snapshot
}

async fn cache(rig: &HarnessRig, label: &str) {
    let (reader, reader_bytes, page_size) = rig
        .store
        .read(|conn| Ok(memory_audit::sqlite_cache(conn)))
        .await
        .unwrap();
    let (writer, writer_bytes, _) = rig
        .store
        .write(|tx| Ok(memory_audit::sqlite_cache(tx)))
        .await
        .unwrap();
    println!(
        "{label} sqlite_witnessed_handles=2 reader={reader:#x} reader_cache_bytes={reader_bytes} writer={writer:#x} writer_cache_bytes={writer_bytes} page_size={page_size}"
    );
}

fn history(session: &mut HostSession, target: usize, count: usize) {
    let id = String::from("00000000-0000-0000-0000-000000000000");
    let empty = Block::Assistant(AssistantBlock {
        id,
        text: String::new(),
        streaming: false,
    });
    let overhead = serde_json::to_vec(&empty).unwrap().len();
    let max = if target > 1_000_000 {
        208_000
    } else {
        target / count
    };
    let remaining = target - overhead * count - max;
    session.session.blocks = (0..count)
        .map(|index| {
            let bytes = if index == 0 {
                max
            } else {
                remaining / (count - 1) + usize::from(index <= remaining % (count - 1))
            };
            Arc::new(Block::Assistant(AssistantBlock {
                id: format!("00000000-0000-0000-0000-{index:012}"),
                text: "x".repeat(bytes),
                streaming: false,
            }))
        })
        .collect();
}

async fn send(rig: &HarnessRig, id: &str, command: String) {
    rig.core
        .command(
            SessionsSend::NAME,
            serde_json::to_value(SessionSendParams {
                session_id: id.to_owned(),
                text: "synthetic prompt".to_owned(),
                ..SessionSendParams::default()
            })
            .unwrap(),
            CommandContext::system(CommandId(command), AppId::MINICODE),
        )
        .await
        .unwrap();
    rig.wait_idle(id).await;
}

#[tokio::test]
#[ignore = "isolated macOS memory measurement"]
async fn audit_loaded_history_owners() {
    memory_audit::enable();
    memory_audit::type_sizes();
    let clock = ManualClock::new(10_000);
    let harness = ScriptedHarness::new(
        (0..9)
            .flat_map(|_| {
                completed_turn("synthetic response")
                    .into_iter()
                    .filter(|step| !matches!(step, ScriptStep::Emit(HarnessSignal::Bound { .. })))
            })
            .collect(),
    );
    let harness_id = harness.descriptor().id;
    let model = harness.descriptor().models.default_id.to_owned();
    let rig = HarnessRig::start(Arc::new(harness.clone()), clock.clock()).await;
    rig.settings
        .set(SettingChange::SessionsIdleCompaction(false))
        .await
        .unwrap();
    let cwd = rig.cwd.to_string_lossy();
    barrier(&rig, "initial").await;
    let mut warm = Vec::new();
    for index in 0..300 {
        let id = format!("audit-{index:03}");
        let mut session = heavy_session(&id, &cwd, harness_id, &model, 0);
        let (bytes, blocks) = if index < 12 {
            warm.push(id);
            HISTORY[index % HISTORY.len()]
        } else {
            (266 * 2400, 266)
        };
        history(&mut session, bytes, blocks);
        rig.seed_session(session).await;
    }
    let stored: (i64, i64, i64) = rig.store.read(|conn| {
        Ok(conn.query_row(
            "SELECT count(*), sum(length(CAST(body AS BLOB))), sum(length(CAST(search_text AS BLOB))) FROM session_blocks",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?)
    }).await.unwrap();
    println!(
        "seed sessions=300 warm_sessions=12 blocks={} body_bytes={} search_bytes={}",
        stored.0, stored.1, stored.2
    );
    assert_eq!(barrier(&rig, "saved").await.sessions, 0);
    cache(&rig, "saved").await;

    for cycle in 1..=3 {
        for id in &warm {
            send(&rig, id, format!("warm-{id}-{cycle}")).await;
        }
        let loaded = barrier(&rig, &format!("c{cycle}-warm")).await;
        assert_eq!((loaded.sessions, loaded.openings), (12, 0));
        let watchers = warm
            .iter()
            .map(|id| rig.core.events.recent.watch(id))
            .collect::<Vec<_>>();
        for id in &warm {
            send(&rig, id, format!("watched-{id}-{cycle}")).await;
        }
        barrier(&rig, &format!("c{cycle}-watched")).await;
        drop(watchers);
        barrier(&rig, &format!("c{cycle}-unwatched")).await;
        let quiet_label = format!("c{cycle}-quiet");
        let retained = until_histories_dropped(&rig).await;
        println!("{quiet_label} {retained:?}");
        assert_eq!(retained.session_block_bytes, 0);
        assert_eq!((retained.sessions, retained.runtime_processes), (12, 12));
        barrier(&rig, &quiet_label).await;
        cache(&rig, &quiet_label).await;
        for id in &warm {
            let key = id.clone();
            let started = std::time::Instant::now();
            let blocks = rig
                .store
                .read(move |conn| Ok(SessionStore::blocks(conn, &key)))
                .await
                .unwrap()
                .unwrap();
            println!(
                "{quiet_label} reload session={id} blocks={} micros={}",
                blocks.len(),
                started.elapsed().as_micros()
            );
        }
        for id in &warm {
            send(&rig, id, format!("again-{id}-{cycle}")).await;
        }
        let opened = harness
            .calls()
            .iter()
            .filter(|call| matches!(call, minicode_testkit::Call::Open(_)))
            .count();
        assert_eq!(opened, 12 * cycle, "a quiet session keeps its process");
        let parked = format!("c{cycle}-park-requested");
        inspect(&rig, warm.clone(), Some(parked.clone()))
            .await
            .print(&parked);
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let snapshot = inspect(&rig, Vec::new(), None).await;
                if snapshot.sessions == 0 && snapshot.openings == 0 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("park completes and releases history");
        barrier(&rig, &format!("c{cycle}-released")).await;
        cache(&rig, &format!("c{cycle}-released")).await;
    }
    rig.core.shutdown().await;
}

#[tokio::test]
#[ignore = "isolated macOS session list measurement"]
async fn audit_session_list_subscribers() {
    memory_audit::type_sizes();
    let clock = ManualClock::new(10_000);
    let harness = Arc::new(ScriptedHarness::new(Vec::new()));
    let harness_id = harness.descriptor().id;
    let model = harness.descriptor().models.default_id.to_owned();
    let rig = HarnessRig::start(harness, clock.clock()).await;
    for index in 0..1_589 {
        let mut session = heavy_session(
            &format!("list-{index:04}"),
            &rig.cwd.to_string_lossy(),
            harness_id,
            &model,
            2_400,
        );
        session.archived = index < 913;
        session.archived_at = session.archived.then_some(3_000);
        rig.seed_session(session).await;
    }
    let handler = SessionsListHandler {
        store: rig.store.clone(),
        events: rig.core.events.clone(),
        agents: None,
    };
    barrier(&rig, "list-zero").await;
    let mut streams = Vec::new();
    for subscriber in 1..=5 {
        let (first, stream) = handler
            .open(
                minicode_runtime::CallContext {
                    client: client("memory-audit"),
                    connection: subscriber,
                    env: None,
                    grant: None,
                    command_id: None,
                    cancel: CancellationToken::new(),
                },
                serde_json::json!({"projectId":"p1"}),
                None,
            )
            .await
            .unwrap();
        let data = first.data.to_value();
        let summaries: Vec<HostSessionSummary> = serde_json::from_value(data).unwrap();
        assert_eq!(summaries.len(), 1_589);
        assert_eq!(
            summaries.iter().filter(|summary| summary.archived).count(),
            913
        );
        drop((summaries, first));
        streams.push(stream);
        if matches!(subscriber, 1 | 5) {
            barrier(&rig, &format!("list-{subscriber}")).await;
        }
    }
    drop(streams);
    barrier(&rig, "list-released").await;
    cache(&rig, "list-released").await;
    rig.core.shutdown().await;
}

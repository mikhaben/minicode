#![allow(
    unsafe_code,
    reason = "timestamp boundaries share the macOS I/O probe clock"
)]

use super::super::memory_audit::disk_bytes_written;
use super::*;
use minicode_testkit::Gate;

unsafe extern "C" {
    fn clock_gettime_nsec_np(clock_id: i32) -> u64;
}

fn mark(label: &str, step: usize, detail: &str) {
    let now = unsafe { clock_gettime_nsec_np(4) };
    let disk_written = disk_bytes_written();
    println!(
        "boundary {now} {} {label} {step} {disk_written} {detail}",
        std::process::id()
    );
}

fn settled() -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::TurnSettled {
        outcome: TurnOutcome::Completed,
    })
}

async fn start(script: Vec<ScriptStep>) -> HarnessRig {
    let clock = ManualClock::new(10_000);
    let harness = Arc::new(ScriptedHarness::new(script));
    let harness_id = harness.descriptor().id;
    let model = harness.descriptor().models.default_id.to_owned();
    let rig = HarnessRig::start(harness, clock.clock()).await;
    rig.settings
        .set(SettingChange::SessionsIdleCompaction(false))
        .await
        .unwrap();
    let mut session = heavy_session("writes", &rig.cwd.to_string_lossy(), harness_id, &model, 0);
    session.session.blocks.clear();
    rig.seed_session(session).await;
    println!(
        "data_root {}",
        rig._root.path().canonicalize().unwrap().display()
    );
    rig
}

async fn launch(rig: &HarnessRig) {
    rig.core
        .command(
            SessionsSend::NAME,
            serde_json::to_value(SessionSendParams {
                session_id: "writes".to_owned(),
                text: "synthetic input".to_owned(),
                ..SessionSendParams::default()
            })
            .unwrap(),
            CommandContext::system(CommandId("audit-write-turn".to_owned()), AppId::MINICODE),
        )
        .await
        .unwrap();
}

async fn wait_accepted(
    rig: &HarnessRig,
    events: &mut tokio::sync::broadcast::Receiver<crate::api::SessionEvent>,
) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let accepted = rig
                .store
                .read(|conn| {
                    Ok(conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM session_blocks WHERE session_id='writes'
                     AND json_extract(body, '$.role')='user'
                     AND json_extract(body, '$.turn.acceptedAt') IS NOT NULL)",
                        [],
                        |row| row.get::<_, bool>(0),
                    )?)
                })
                .await
                .unwrap();
            if accepted {
                return;
            }
            events.recv().await.unwrap();
        }
    })
    .await
    .expect("turn accepted before the streaming interval");
}

struct SavedRow {
    revision: i64,
    body: i64,
    search: i64,
    session: i64,
    reply: i64,
}

async fn saved_row(rig: &HarnessRig) -> Option<SavedRow> {
    rig.store.read(|conn| {
        use rusqlite::OptionalExtension;
        Ok(conn.query_row(
            "SELECT s.revision, length(CAST(b.body AS BLOB)), length(CAST(b.search_text AS BLOB)),
             length(CAST(s.body AS BLOB)), length(CAST(json_extract(b.body, '$.text') AS BLOB))
             FROM sessions s JOIN session_blocks b ON b.session_id=s.id
             WHERE s.id='writes' AND json_extract(b.body, '$.role')='assistant'",
            [],
            |row| Ok(SavedRow { revision: row.get(0)?, body: row.get(1)?, search: row.get(2)?, session: row.get(3)?, reply: row.get(4)? }),
        ).optional()?)
    }).await.unwrap()
}

async fn wait_reply(
    rig: &HarnessRig,
    events: &mut tokio::sync::broadcast::Receiver<crate::api::SessionEvent>,
    expected: usize,
) -> SavedRow {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(row) = saved_row(rig).await
                && row.reply >= expected as i64
            {
                assert_eq!(row.reply, expected as i64);
                return row;
            }
            events.recv().await.unwrap();
        }
    })
    .await
    .expect("record reaches target before the next synthetic delta")
}

#[tokio::test]
#[ignore = "isolated macOS streaming I/O measurement"]
async fn audit_streaming_writes() {
    const INCREMENT: usize = 2_000;
    println!(
        "increment={INCREMENT} product_flush_ms={}",
        crate::decide::FLUSH_MS
    );
    for total in [20_000, 200_000, 1_000_000] {
        let gates: Vec<_> = (0..=total / INCREMENT).map(|_| Gate::default()).collect();
        let mut script = vec![ScriptStep::Submit(Admission::Accepted)];
        for gate in &gates[..gates.len() - 1] {
            script.push(ScriptStep::Wait(gate.clone()));
            script.push(ScriptStep::Emit(HarnessSignal::Event(
                HarnessEvent::MessageDelta {
                    text: "x".repeat(INCREMENT),
                },
            )));
        }
        script.push(ScriptStep::Wait(gates.last().unwrap().clone()));
        script.push(settled());
        let rig = start(script).await;
        let mut events = rig.core.events.subscribe();
        mark("start", total, "");
        launch(&rig).await;
        wait_accepted(&rig, &mut events).await;
        let labels = format!("reply-{total}");
        mark(&labels, 0, "");
        for (index, gate) in gates[..gates.len() - 1].iter().enumerate() {
            gate.release();
            let step = index + 1;
            let row = wait_reply(&rig, &mut events, step * INCREMENT).await;
            mark(
                &labels,
                step,
                &format!(
                    "rev={} body={} search={} session={} reply={}",
                    row.revision, row.body, row.search, row.session, row.reply
                ),
            );
        }
        gates.last().unwrap().release();
        rig.wait_idle("writes").await;
        mark("settled", total, "");
        rig.core.shutdown().await;
    }
}

#[tokio::test]
#[ignore = "isolated macOS ordinary turn I/O measurement"]
async fn audit_ordinary_turn_writes() {
    let mut script = vec![ScriptStep::Submit(Admission::Accepted)];
    for index in 0..3 {
        script.push(ScriptStep::Emit(HarnessSignal::Event(
            HarnessEvent::ToolStarted {
                call_id: format!("synthetic-tool-{index}"),
                title: "Synthetic command".to_owned(),
                kind: Some("execute".to_owned()),
                status: Some("completed".to_owned()),
                background: false,
                preview: None,
                paths: Vec::new(),
                agent_model: None,
            },
        )));
    }
    script.push(ScriptStep::Emit(HarnessSignal::Event(
        HarnessEvent::MessageDelta {
            text: "x".repeat(2_400),
        },
    )));
    script.push(settled());
    let rig = start(script).await;
    mark("ordinary", 0, "");
    launch(&rig).await;
    rig.wait_idle("writes").await;
    let row = saved_row(&rig).await.expect("saved assistant block");
    assert_eq!(row.reply, 2_400);
    mark(
        "ordinary",
        1,
        &format!(
            "body={} search={} session={}",
            row.body, row.search, row.session
        ),
    );
    rig.core.shutdown().await;
}

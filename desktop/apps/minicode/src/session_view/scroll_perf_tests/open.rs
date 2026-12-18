use std::time::{Duration, Instant};

use minicode_connection::minicode_protocol::history::SessionsHistoryResult;
use minicode_connection::minicode_protocol::sessions::{
    Block, HostSession, SessionSync, SessionWindow, SnapshotWindow,
};
use serde_json::json;

use super::*;

const OPEN_ROUNDS: usize = 5;
const OPEN_FRAME: Duration = Duration::from_nanos(16_666_667);

fn dense_session(turns: usize) -> HostSession {
    let mut blocks = Vec::with_capacity(turns * 6);
    for i in 0..turns {
        blocks.push(json!({
            "role": "user",
            "id": format!("u{i}"),
            "text": format!("Inspect synthetic module {i}, check all call sites and verify the behavior."),
            "turn": { "runId": format!("r{i}"), "state": "settled" }
        }));
        for step in 0..4 {
            blocks.push(json!({
                "role": "tool",
                "id": format!("t{i}_{step}"),
                "title": format!("Read src/module_{i}_{step}.rs"),
                "kind": "read",
                "status": "completed",
                "preview": { "kind": "read", "path": format!("/synthetic/open/src/module_{i}_{step}.rs") }
            }));
        }
        let code = (0..36)
            .map(|line| format!("let step_{line} = compute_value(input, {i}, {line});\n"))
            .collect::<String>();
        let items = (0..10)
            .map(|item| {
                format!(
                    "- Verified `desktop/apps/minicode/src/module_{i}_{item}.rs:42` against [spec {item}](https://example.invalid/spec/{i}/{item})\n"
                )
            })
            .collect::<String>();
        let text = format!(
            "## Module {i} analysis\n\nUpdated **handler {i}** with `sync_window_{i}`, `hydrate_page_{i}`, and `preserve_scroll_{i}`.\n\n{items}\n```rust\nfn module_{i}(input: usize) -> usize {{\n{code}    input\n}}\n```\n\n| Check | Status | Notes |\n|---|---|---|\n| Window slice {i} | Passed | Keeps latest visible turns |\n| History page {i} | Passed | Restores older blocks cleanly |\n"
        );
        blocks.push(json!({
            "role": "assistant",
            "id": format!("a{i}"),
            "text": text
        }));
    }
    serde_json::from_value(json!({
        "projectId": "p",
        "app": "minicode",
        "revision": 1,
        "status": "idle",
        "createdAt": 1,
        "updatedAt": 2,
        "session": {
            "id": "open-bench",
            "harness": "claude",
            "model": "claude:opus",
            "modelSettings": {},
            "runtimeMode": "supervised",
            "title": "Open benchmark",
            "cwd": "/synthetic/open",
            "blocks": blocks
        }
    }))
    .expect("synthetic dense session")
}

fn slice_for_window(full: &HostSession, window: Option<SessionWindow>) -> SessionSync {
    let Some(SessionWindow { turns }) = window else {
        return SessionSync::Snapshot {
            value: full.clone(),
            window: None,
        };
    };
    let mut seen = 0u32;
    let mut from = 0usize;
    for (index, block) in full.session.blocks.iter().enumerate().rev() {
        if let Block::User(user) = block.as_ref()
            && !user.draft
            && user.turn.is_some()
        {
            seen += 1;
            if seen == turns {
                from = index;
                break;
            }
        }
    }
    let blocks = full.session.blocks[from..].to_vec();
    let first_block_id = blocks.first().map(|block| block.id().to_owned());
    let mut value = full.clone();
    value.session.blocks = blocks;
    SessionSync::Snapshot {
        value,
        window: Some(SnapshotWindow {
            first_block_id,
            has_older: from > 0,
        }),
    }
}

fn counted(stats: &gpui::frame_stats::FrameStats, name: &str) -> u32 {
    stats
        .counters
        .iter()
        .find(|(counter, _)| *counter == name)
        .map_or(0, |(_, count)| *count)
}

fn median(samples: &[f64]) -> (f64, f64, f64) {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    (
        sorted[sorted.len() / 2],
        sorted[0],
        sorted[sorted.len() - 1],
    )
}

struct OpenSample {
    wire_bytes: usize,
    encode_ms: f64,
    decode_ms: f64,
    step_ms: f64,
    first_draw_ms: f64,
    input_blocks: u32,
    turns_visited: u32,
    docs_parsed: u32,
    parse_bytes: u32,
    prompt_queries: u32,
    feed_rows: usize,
    step_counters: Vec<(String, u32)>,
    draw_counters: Vec<(String, u32)>,
}

fn measure_once(full: &HostSession) -> OpenSample {
    let window_param = SessionView::initial_window();
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    let data = tempfile::tempdir().expect("isolated preferences");
    capture
        .app()
        .update(|cx| crate::settings::runtime::init(data.path(), cx));
    let machines = capture.app().new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let window = capture
        .app()
        .open_window(bench::VIEWPORT, |_, cx| {
            let machine = Machine {
                machines,
                id: minicode_connection::machines::MachineId("synthetic".into()),
            };
            let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
            cx.new(|cx| {
                SessionView::new(
                    DraftKey {
                        environment_id: "synthetic".into(),
                        session_id: full.session.id.clone(),
                    },
                    full.session.id.clone(),
                    composer,
                    machine,
                    Rc::new(Clock::system()),
                    cx,
                )
            })
        })
        .expect("off-screen SessionView");
    for _ in 0..3 {
        capture
            .app()
            .update_window(window.into(), |_, window, cx| {
                window.simulate_next_frame(cx);
            })
            .expect("headless window");
        capture.app().advance_clock(OPEN_FRAME);
        capture.app().run_until_parked();
    }

    let _ = window.update(capture.app(), |view, _, cx| {
        view.transcript
            .set_image("scroll-image".into(), bench::image(cx));
    });

    let encode_start = Instant::now();
    let outgoing = slice_for_window(full, window_param);
    let wire = serde_json::to_vec(&outgoing).expect("encode session snapshot");
    let encode_ms = encode_start.elapsed().as_secs_f64() * 1000.;

    let decode_start = Instant::now();
    let decoded: SessionSync = serde_json::from_slice(&wire).expect("decode session snapshot");
    let decode_ms = decode_start.elapsed().as_secs_f64() * 1000.;

    gpui::frame_stats::enable();
    gpui::frame_stats::take();

    let step_start = Instant::now();
    let feed_rows = window
        .update(capture.app(), |view, _, cx| {
            view.step(
                Ok(Step::<SessionTopic>::Snapshot {
                    data: decoded,
                    cursor: "open-bench-c1".into(),
                }),
                cx,
            );
            view.error = None;
            assert!(matches!(view.reading, Reading::Loaded));
            view.transcript.feed().rows().len()
        })
        .expect("apply initial snapshot");
    let step_ms = step_start.elapsed().as_secs_f64() * 1000.;
    let stats = gpui::frame_stats::take();

    let draw_start = Instant::now();
    capture
        .app()
        .update_window(window.into(), |_, window, cx| {
            window.simulate_next_frame(cx);
        })
        .expect("first visible frame");
    capture.app().run_until_parked();
    let first_draw_ms = draw_start.elapsed().as_secs_f64() * 1000.;
    let draw_stats = gpui::frame_stats::take();

    let last_block_id = full
        .session
        .blocks
        .last()
        .expect("non-empty fixture")
        .id()
        .to_owned();
    let tail_ready = window
        .read_with(capture.app(), |view, _| {
            view.transcript.row_of_block(&last_block_id).is_some()
                && view.transcript.feed().is_following()
        })
        .expect("verify tail rendered");
    assert!(tail_ready, "latest message is present and followed at tail");

    OpenSample {
        wire_bytes: wire.len(),
        encode_ms,
        decode_ms,
        step_ms,
        first_draw_ms,
        input_blocks: counted(&stats, "transcript input blocks"),
        turns_visited: counted(&stats, "document turns visited"),
        docs_parsed: counted(&stats, "documents parsed"),
        parse_bytes: counted(&stats, "markdown parse bytes"),
        prompt_queries: counted(&stats, "prompt row queries"),
        feed_rows,
        step_counters: stats
            .counters
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
        draw_counters: draw_stats
            .counters
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
    }
}

#[test]
#[ignore = "optimized click-to-first-frame session open benchmark; run with --release --ignored --nocapture"]
#[expect(
    clippy::assertions_on_constants,
    reason = "asserts the build profile, which cfg! makes a constant"
)]
fn measure_session_open() {
    assert!(
        !cfg!(debug_assertions),
        "session open measurements require --release"
    );
    let workloads: [(&str, usize, HostSession); 6] = [
        ("small-8", 8, bench::session(8, "minicode")),
        ("standard-250", 250, bench::session(250, "minicode")),
        ("standard-500", 500, bench::session(500, "minicode")),
        ("standard-1000", 1000, bench::session(1000, "minicode")),
        ("dense-500", 500, dense_session(500)),
        ("dense-1000", 1000, dense_session(1000)),
    ];
    for (name, turns, full) in workloads {
        let _warmup = measure_once(&full);
        let mut samples = Vec::with_capacity(OPEN_ROUNDS);
        for _ in 0..OPEN_ROUNDS {
            samples.push(measure_once(&full));
        }
        let client: Vec<f64> = samples
            .iter()
            .map(|s| s.decode_ms + s.step_ms + s.first_draw_ms)
            .collect();
        let e2e: Vec<f64> = samples
            .iter()
            .map(|s| s.encode_ms + s.decode_ms + s.step_ms + s.first_draw_ms)
            .collect();
        let encode: Vec<f64> = samples.iter().map(|s| s.encode_ms).collect();
        let decode: Vec<f64> = samples.iter().map(|s| s.decode_ms).collect();
        let step: Vec<f64> = samples.iter().map(|s| s.step_ms).collect();
        let draw: Vec<f64> = samples.iter().map(|s| s.first_draw_ms).collect();
        let first = &samples[0];
        let (client_med, client_min, client_max) = median(&client);
        let (e2e_med, e2e_min, e2e_max) = median(&e2e);
        eprintln!(
            "{}",
            json!({
                "probe": "session-open",
                "case": name,
                "turns": turns,
                "window": SessionView::initial_window().map(|w| w.turns),
                "rounds": OPEN_ROUNDS,
                "wire_bytes": first.wire_bytes,
                "encode_med_ms": median(&encode).0,
                "decode_med_ms": median(&decode).0,
                "step_med_ms": median(&step).0,
                "first_draw_med_ms": median(&draw).0,
                "client_first_frame_ms": { "median": client_med, "min": client_min, "max": client_max },
                "e2e_first_frame_ms": { "median": e2e_med, "min": e2e_min, "max": e2e_max },
                "counters": {
                    "input_blocks": first.input_blocks,
                    "turns_visited": first.turns_visited,
                    "docs_parsed": first.docs_parsed,
                    "parse_bytes": first.parse_bytes,
                    "prompt_queries": first.prompt_queries,
                    "feed_rows": first.feed_rows,
                },
                "step_counters": first.step_counters,
                "draw_counters": first.draw_counters,
            })
        );
    }
}

#[test]
#[ignore = "optimized progressive history hydration benchmark; run with --release --ignored --nocapture"]
#[expect(
    clippy::assertions_on_constants,
    reason = "asserts the build profile, which cfg! makes a constant"
)]
fn measure_history_hydration() {
    assert!(
        !cfg!(debug_assertions),
        "history hydration measurements require --release"
    );
    let page_size = 250usize;
    for (name, turns, full) in [
        ("standard-1000", 1000usize, bench::session(1000, "minicode")),
        ("dense-500", 500usize, dense_session(500)),
        ("dense-1000", 1000usize, dense_session(1000)),
    ] {
        let runtime = minicode_connection::runtime().expect("isolated runtime");
        let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
        let data = tempfile::tempdir().expect("isolated preferences");
        capture
            .app()
            .update(|cx| crate::settings::runtime::init(data.path(), cx));
        let machines = capture.app().new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        let window = capture
            .app()
            .open_window(bench::VIEWPORT, |_, cx| {
                let machine = Machine {
                    machines,
                    id: minicode_connection::machines::MachineId("synthetic".into()),
                };
                let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
                cx.new(|cx| {
                    SessionView::new(
                        DraftKey {
                            environment_id: "synthetic".into(),
                            session_id: full.session.id.clone(),
                        },
                        full.session.id.clone(),
                        composer,
                        machine,
                        Rc::new(Clock::system()),
                        cx,
                    )
                })
            })
            .expect("off-screen SessionView");
        let _ = window.update(capture.app(), |view, _, cx| {
            view.transcript
                .set_image("scroll-image".into(), bench::image(cx));
        });

        let initial = slice_for_window(&full, SessionView::initial_window());
        let initial_len = match &initial {
            SessionSync::Snapshot { value, .. } => value.session.blocks.len(),
            _ => unreachable!(),
        };
        let older_total = full.session.blocks.len() - initial_len;
        let _ = window.update(capture.app(), |view, _, cx| {
            view.step(
                Ok(Step::<SessionTopic>::Snapshot {
                    data: initial,
                    cursor: "hydrate-c1".into(),
                }),
                cx,
            );
        });
        capture
            .app()
            .update_window(window.into(), |_, window, cx| {
                window.simulate_next_frame(cx);
            })
            .expect("first frame");

        let mut cursor = older_total;
        let mut page_ms = Vec::new();
        let mut total_docs_parsed = 0u32;
        gpui::frame_stats::enable();
        while cursor > 0 {
            let start = cursor.saturating_sub(page_size);
            let page_blocks = full.session.blocks[start..cursor].to_vec();
            let before = (start > 0).then(|| page_blocks[0].id().to_owned());
            cursor = start;
            gpui::frame_stats::take();
            let t0 = Instant::now();
            let _ = window.update(capture.app(), |view, _, cx| {
                view.apply_history_page(
                    SessionsHistoryResult {
                        blocks: page_blocks,
                        before,
                    },
                    cx,
                );
            });
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.;
            let stats = gpui::frame_stats::take();
            total_docs_parsed += counted(&stats, "documents parsed");
            page_ms.push(elapsed_ms);
        }

        let (final_blocks, final_prompts) = window
            .read_with(capture.app(), |view, _| {
                (
                    view.live
                        .value()
                        .expect("hydrated session")
                        .session
                        .blocks
                        .len(),
                    view.prompts.len(),
                )
            })
            .expect("verify hydrated session");
        assert_eq!(final_blocks, full.session.blocks.len());
        assert_eq!(final_prompts, turns);

        let (med, min, max) = median(&page_ms);
        let total_ms: f64 = page_ms.iter().sum();
        eprintln!(
            "{}",
            json!({
                "probe": "history-hydration",
                "case": name,
                "turns": turns,
                "page_blocks": page_size,
                "pages": page_ms.len(),
                "page_apply_ms": { "median": med, "min": min, "max": max, "total": total_ms },
                "main_thread_docs_parsed": total_docs_parsed,
                "final_blocks": final_blocks,
                "final_prompts": final_prompts
            })
        );
    }
}

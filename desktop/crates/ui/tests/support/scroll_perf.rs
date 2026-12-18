use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, ListOffset, ListState, ScrollDelta, ScrollWheelEvent, TouchPhase, point, px,
};
use minicode_connection::minicode_protocol::sessions::HostSession;
use minicode_launch::headless::Capture;
use serde_json::json;

pub const VIEWPORT: gpui::Size<gpui::Pixels> = gpui::size(px(1280.), px(800.));
const FRAME: Duration = Duration::from_nanos(16_666_667);
const STEPS: usize = 360;
const IMAGE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="160"><path d="M0 160L80 40L160 100L240 20L320 160Z"/></svg>"#;

#[expect(
    clippy::assertions_on_constants,
    reason = "asserts the build profile, which cfg! makes a constant"
)]
pub fn counts() -> Vec<usize> {
    assert!(
        !cfg!(debug_assertions),
        "scroll baselines require --release"
    );
    let counts = match std::env::var("SCROLL_PERF_ITEMS") {
        Ok(value) => vec![value.parse().expect("SCROLL_PERF_ITEMS is an item count")],
        Err(_) => vec![1000, 10000],
    };
    if first_only() {
        counts.repeat(cycles())
    } else {
        counts
    }
}

fn first_only() -> bool {
    std::env::var("SCROLL_PERF_FIRST_ONLY").is_ok_and(|value| value == "1")
}

fn cycles() -> usize {
    std::env::var("SCROLL_PERF_CYCLES")
        .map(|value| value.parse().expect("cycle count"))
        .unwrap_or(1)
}

pub fn session(count: usize, app: &str) -> HostSession {
    let mut blocks = Vec::new();
    let long_code = long_code();
    for i in 0..count {
        blocks.push(json!({"role":"user", "id":format!("u{i}"),
            "text":format!("Inspect synthetic module {i} and explain the change."),
            "turn":{"runId":format!("r{i}"),"state":"settled"}}));
        blocks.push(json!({"role":"tool", "id":format!("t{i}"), "title":"Read",
            "kind":"read", "detail":format!("src/module_{i}.rs"), "status":"completed"}));
        let lines = if long_code && i % 100 == 0 { 2048 } else { 24 };
        let code = (0..lines)
            .map(|line| format!("let value_{line} = input + {line};\n"))
            .collect::<String>();
        let text = format!(
            "## Module {i}\n\nA **synthetic** response with `inline code`, [a link](https://example.invalid/module/{i}) and wrapped prose.\n\n- Check the input\n- Preserve the result\n\n```rust\nfn module_{i}(input: usize) {{\n{code}}}\n```\n\n```diff\n-old_value\n+new_value\n```\n\n| Check | Result |\n|---|---|\n| Module {i} | Passed |\n"
        );
        blocks.push(json!({"role":"assistant", "id":format!("a{i}"), "text":text}));
        if i % 5 == 0 {
            blocks.push(json!({"role":"image", "id":format!("i{i}"),
                "image":{"blobId":"scroll-image", "name":"chart.svg", "mimeType":"image/svg+xml", "size":IMAGE.len()}}));
        }
    }
    serde_json::from_value(json!({"projectId":"p", "app":app, "revision":1,
        "status":"idle", "createdAt":1, "updatedAt":2,
        "session":{"id":"scroll", "harness":"claude", "model":"claude:opus", "modelSettings":{},
            "runtimeMode":"supervised", "title":"Scroll fixture", "cwd":"/synthetic/scroll", "blocks":blocks}}))
        .expect("synthetic scroll session")
}

pub fn image(cx: &gpui::App) -> minicode_ui::photos::ImageLoad {
    minicode_ui::photos::ImageLoad::Ready(
        minicode_ui::photos::decoded_image(
            minicode_app_client::rules::blobs::Blob {
                name: "chart.svg".into(),
                mime_type: "image/svg+xml".into(),
                size: IMAGE.len() as u64,
                bytes: IMAGE.as_bytes().to_vec(),
            },
            cx.svg_renderer(),
        )
        .expect("synthetic SVG decodes"),
    )
}

fn long_code() -> bool {
    match std::env::var("SCROLL_PERF_LONG_CODE") {
        Ok(value) if value == "1" => true,
        Ok(value) => panic!("SCROLL_PERF_LONG_CODE must be 1 or unset, got {value}"),
        Err(_) => false,
    }
}

pub fn settle(capture: &mut Capture, window: AnyWindowHandle) {
    for _ in 0..12 {
        capture
            .app()
            .update_window(window, |_, window, cx| {
                window.simulate_next_frame(cx);
            })
            .expect("headless window");
        capture.app().advance_clock(FRAME);
        capture.app().run_until_parked();
    }
}

pub fn measure(
    capture: &mut Capture,
    window: AnyWindowHandle,
    list: &ListState,
    surface: &str,
    count: usize,
) {
    gpui::frame_stats::enable();
    let seed_stats = gpui::frame_stats::take();
    if surface == "minicode-rail" {
        let rendered = seed_stats
            .counters
            .iter()
            .find(|(name, _)| *name == "rail rows rendered")
            .map_or(0, |(_, count)| *count);
        assert!(
            rendered > 0 && (rendered as usize) < list.item_count(),
            "seeding rail rendered {rendered} of {} rows",
            list.item_count()
        );
    }
    if first_only() {
        eprintln!("scroll-perf first-ready pid={}", std::process::id());
    }
    let first_scroll = first_scroll(capture, window, list, surface);
    if first_only() {
        eprintln!("scroll-first-only {surface} {first_scroll}");
        return;
    }
    let initial = Instant::now();
    capture
        .app()
        .update_window(window, |_, window, _| window.refresh())
        .expect("initial frame");
    settle(capture, window);
    let initial_ms = initial.elapsed().as_secs_f64() * 1000.;
    let initial_stats = gpui::frame_stats::take();
    let rows = list.item_count();
    assert!(
        rows >= count,
        "{surface}: {rows} list rows for {count} input items"
    );
    list.scroll_to(ListOffset {
        item_ix: rows / 2,
        offset_in_item: px(0.),
    });
    capture
        .app()
        .update_window(window, |_, window, _| window.refresh())
        .expect("middle frame");
    settle(capture, window);
    let bounds = list.viewport_bounds();
    assert!(
        bounds.size.height > px(200.),
        "{surface}: list has no usable viewport: {bounds:?}"
    );
    capture
        .app()
        .update_window(window, |_, window, cx| {
            window.simulate_mouse_move(bounds.center(), cx);
        })
        .expect("position pointer over scroll viewport");
    settle(capture, window);
    if let Ok(dir) = std::env::var("SCROLL_PERF_OUT") {
        std::fs::create_dir_all(&dir).expect("artifact directory");
        capture
            .app()
            .capture_screenshot(window)
            .expect("off-screen image")
            .save(format!("{dir}/{surface}-{count}.png"))
            .expect("capture proof");
    }
    gpui::frame_stats::take();
    eprintln!(
        "scroll-perf ready pid={} surface={surface} input_items={count} list_rows={rows}",
        std::process::id()
    );
    let cycles: usize =
        std::env::var("SCROLL_PERF_CYCLES").map_or(1, |v| v.parse().expect("positive cycle count"));
    assert!(cycles > 0);
    let mut samples = Vec::new();
    let mut draws = Vec::new();
    let mut origins = BTreeMap::<String, u32>::new();
    let mut rendered = 0;
    let mut reused = 0;
    let mut frame_count = 0;
    let mut moved = 0;
    let mut layout_frames = 0;
    let mut paint_frames = 0;
    let mut refresh_frames = 0;
    for step in 0..STEPS * cycles {
        let before = list.logical_scroll_top();
        let dy = if step % 120 < 60 { -120. } else { 120. };
        let started = Instant::now();
        capture
            .app()
            .update_window(window, |_, window, cx| {
                window.simulate_next_frame(cx);
                window.dispatch_event(
                    gpui::PlatformInput::ScrollWheel(ScrollWheelEvent {
                        position: bounds.center(),
                        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                        touch_phase: TouchPhase::Moved,
                        ..Default::default()
                    }),
                    cx,
                );
            })
            .expect("dispatch scroll event");
        capture.app().run_until_parked();
        let elapsed = started.elapsed().as_secs_f64() * 1000.;
        let stats = gpui::frame_stats::take();
        assert!(
            stats.frames > 0,
            "{surface} scroll step {step} drew no frame"
        );
        frame_count += stats.frames;
        rendered += stats.views_rendered;
        reused += stats.views_reused;
        layout_frames += stats.layout_frames;
        paint_frames += stats.paint_frames;
        refresh_frames += stats.refresh_frames;
        for (name, times) in stats.origins {
            *origins.entry(name.to_owned()).or_default() += times;
        }
        samples.push(elapsed);
        draws.push(stats.draw_time.as_secs_f64() * 1000.);
        let after = list.logical_scroll_top();
        moved += usize::from(
            before.item_ix != after.item_ix || before.offset_in_item != after.offset_in_item,
        );
        capture.app().advance_clock(FRAME);
    }
    assert_eq!(
        moved,
        STEPS * cycles,
        "{surface}: each scroll must move content"
    );
    let mut result = json!({"surface":surface, "input_items":count, "list_rows":rows,
        "seed_counters":seed_stats.counters,
        "first_scroll":first_scroll,
        "metric":"headless CPU event-and-draw; not presentation latency", "optimized":true,
        "viewport":[1280,800], "scroll_px_per_step":120, "reverse_every_steps":60, "steps":samples.len(),
        "long_code_every_100_rounds":long_code(), "code_lines":24, "long_code_lines":2048,
        "settle_ms":initial_ms, "settle_draw_ms":initial_stats.draw_time.as_secs_f64()*1000.,
        "event_and_draw":summary(&samples), "draw":summary(&draws),
        "frames":frame_count, "layout_frames":layout_frames, "paint_frames":paint_frames,
        "refresh_frames":refresh_frames, "views_rendered":rendered,"views_reused":reused,"origins":origins,
        "event_and_draw_ms":samples,"draw_ms":draws});
    if let Ok(dir) = std::env::var("SCROLL_PERF_OUT") {
        std::fs::write(
            format!("{dir}/{surface}-{count}.json"),
            serde_json::to_vec_pretty(&result).expect("JSON"),
        )
        .expect("timing receipt");
    }
    result
        .as_object_mut()
        .expect("receipt object")
        .remove("event_and_draw_ms");
    result
        .as_object_mut()
        .expect("receipt object")
        .remove("draw_ms");
    eprintln!("scroll-perf {}", result);
}

fn first_scroll(
    capture: &mut Capture,
    window: AnyWindowHandle,
    list: &ListState,
    surface: &str,
) -> serde_json::Value {
    capture
        .app()
        .update_window(window, |_, window, cx| window.simulate_next_frame(cx))
        .expect("first ready frame");
    capture.app().run_until_parked();
    let opening_stats = gpui::frame_stats::take();
    let bounds = list.viewport_bounds();
    assert!(bounds.size.height > px(200.), "{surface}: {bounds:?}");
    let rail = surface == "minicode-rail";
    let line_wheel = std::env::var("SCROLL_PERF_LINE_WHEEL").is_ok_and(|value| value == "1");
    let observer_disabled = match std::env::var("SCROLL_PERF_DISABLE_SCROLL_OBSERVER") {
        Ok(value) if value == "1" => true,
        Ok(value) => panic!("SCROLL_PERF_DISABLE_SCROLL_OBSERVER must be 1 or unset, got {value}"),
        Err(_) => false,
    };
    if observer_disabled {
        minicode_ui::list::after_scroll(list, |_| {});
    }
    let opening = list.logical_scroll_top();
    let opening_end_gap =
        -list.scroll_px_offset_for_scrollbar().y - list.max_offset_for_scrollbar().y;
    if rail {
        assert_eq!(opening.item_ix, 0, "rail opens at its top");
    } else {
        assert!(list.is_following_tail(), "{surface}: opens following tail");
        assert!(opening.item_ix > list.item_count() / 2);
    }
    capture
        .app()
        .update_window(window, |_, window, cx| {
            window.simulate_mouse_move(bounds.center(), cx);
        })
        .expect("hover newly opened list");
    capture.app().run_until_parked();
    gpui::frame_stats::take();
    let distances = [1., 1., 1., 2., 4., 8., 16., 32., 64., 120., 120., 120.];
    let mut samples = Vec::new();
    let mut first_latency = None;
    let mut first_moved_event = None;
    let gesture_started = Instant::now();
    for (step, distance) in distances
        .into_iter()
        .take(if first_only() { 1 } else { distances.len() })
        .enumerate()
    {
        let before = list.logical_scroll_top();
        let anchor = list
            .bounds_for_item(before.item_ix)
            .expect("opening viewport has a measured anchor row");
        let mut following_after_dispatch = false;
        let mut offset_after_dispatch = before;
        let mut end_gap_after_dispatch = px(0.);
        let started = Instant::now();
        capture
            .app()
            .update_window(window, |_, window, cx| {
                window.simulate_next_frame(cx);
                window.dispatch_event(
                    gpui::PlatformInput::ScrollWheel(ScrollWheelEvent {
                        position: bounds.center(),
                        delta: if line_wheel {
                            ScrollDelta::Lines(point(0., if rail { -distance } else { distance }))
                        } else {
                            ScrollDelta::Pixels(point(
                                px(0.),
                                px(if rail { -distance } else { distance }),
                            ))
                        },
                        touch_phase: if step == 0 {
                            TouchPhase::Started
                        } else {
                            TouchPhase::Moved
                        },
                        ..Default::default()
                    }),
                    cx,
                );
                following_after_dispatch = list.is_following_tail();
                offset_after_dispatch = list.logical_scroll_top();
                end_gap_after_dispatch =
                    -list.scroll_px_offset_for_scrollbar().y - list.max_offset_for_scrollbar().y;
            })
            .expect("first-scroll frame");
        capture.app().run_until_parked();
        if line_wheel {
            capture.app().advance_clock(FRAME);
            capture
                .app()
                .update_window(window, |_, window, cx| window.simulate_next_frame(cx))
                .expect("line-wheel glide frame");
            capture.app().run_until_parked();
        }
        let elapsed = started.elapsed().as_secs_f64() * 1000.;
        let stats = gpui::frame_stats::take();
        let after = list.logical_scroll_top();
        let moved =
            before.item_ix != after.item_ix || before.offset_in_item != after.offset_in_item;
        let displacement = list
            .bounds_for_item(before.item_ix)
            .map(|after| f32::from(after.top() - anchor.top()));
        let drawn_movement =
            moved && stats.frames > 0 && (rail || displacement.is_some_and(|dy| dy != 0.));
        if first_latency.is_none() && drawn_movement {
            first_latency = Some(gesture_started.elapsed().as_secs_f64() * 1000.);
            first_moved_event = Some(step);
        }
        let sample = json!({"step":step, "event_and_draw_ms":elapsed,
            "counters":stats.counters,
            "draw_ms":stats.draw_time.as_secs_f64()*1000., "frames":stats.frames,
            "moved":drawn_movement,"scroll_px":(!line_wheel).then_some(distance),
            "scroll_lines":line_wheel.then_some(distance), "anchor_displacement_px":displacement,
            "before_row":before.item_ix,"after_row":after.item_ix,
            "before_offset_px":f32::from(before.offset_in_item),
            "dispatch_offset_px":f32::from(offset_after_dispatch.offset_in_item),
            "after_offset_px":f32::from(after.offset_in_item),
            "scrollbar_end_gap_after_dispatch_px":f32::from(end_gap_after_dispatch),
            "following_after_dispatch":following_after_dispatch,
            "following_after_frame":list.is_following_tail()});
        eprintln!("scroll-first surface={surface} {sample}");
        samples.push(sample);
        if !line_wheel {
            capture.app().advance_clock(FRAME);
        }
    }
    assert!(
        first_latency.is_some(),
        "{surface}: gesture never moved content: {samples:?}"
    );
    json!({"start":if rail {"opening top"} else {"opening tail"},
        "opening_counters":opening_stats.counters,
        "scroll_observer_disabled_diagnostic_control":observer_disabled,
        "opening_scrollbar_end_gap_px":f32::from(opening_end_gap),
        "opening_row":opening.item_ix,"input":if line_wheel {"line wheel"} else {"pixel wheel; Started then Moved"},
        "event_to_first_observed_moved_frame_cpu_ms":first_latency,
        "first_moved_event_zero_based":first_moved_event,
        "simulated_input_wait_ms":first_moved_event.map(|step| FRAME.as_secs_f64()*1000.*step as f64),
        "presentation_latency_measured":false,"first_12_events":samples})
}

fn summary(samples: &[f64]) -> serde_json::Value {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let percentile = |p: f64| sorted[((sorted.len() as f64 * p).ceil() as usize).saturating_sub(1)];
    json!({"p50_ms":percentile(0.5), "p95_ms":percentile(0.95), "p99_ms":percentile(0.99),
        "max_ms":sorted.last(), "over_60hz":samples.iter().filter(|t| **t > 1000./60.).count(),
        "over_120hz":samples.iter().filter(|t| **t > 1000./120.).count(),
        "max_excess_60hz_ms":(percentile(1.)-1000./60.).max(0.)})
}

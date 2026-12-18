use super::*;
use gpui::{FollowMode, ListOffset, ScrollDelta, ScrollWheelEvent, TouchPhase, point, px, size};
use minicode_connection::minicode_protocol::sessions::HostSession;
use serde_json::{Value, json};

const DENSE_VIEWPORT: gpui::Size<gpui::Pixels> = size(px(856.), px(480.));
const SWIPE_FRAMES: u32 = 180;
const SWIPE_START_PX: f32 = 60.;
const SWIPE_DECAY_S: f32 = 0.35;
const SCRUB_STEPS: usize = 120;

#[derive(Clone, Copy)]
struct ReplySpec {
    chars: usize,
    lines: usize,
    inline_code: usize,
    bold: usize,
    list_items: usize,
    headings: usize,
    links: usize,
    table_rows: usize,
    max_line: usize,
}

const REPLIES: [ReplySpec; 5] = [
    ReplySpec {
        chars: 13_609,
        lines: 69,
        inline_code: 262,
        bold: 26,
        list_items: 13,
        headings: 5,
        links: 6,
        table_rows: 8,
        max_line: 872,
    },
    ReplySpec {
        chars: 9_818,
        lines: 55,
        inline_code: 176,
        bold: 25,
        list_items: 15,
        headings: 3,
        links: 15,
        table_rows: 0,
        max_line: 866,
    },
    ReplySpec {
        chars: 14_335,
        lines: 63,
        inline_code: 210,
        bold: 25,
        list_items: 7,
        headings: 7,
        links: 15,
        table_rows: 7,
        max_line: 1_052,
    },
    ReplySpec {
        chars: 10_604,
        lines: 40,
        inline_code: 115,
        bold: 34,
        list_items: 13,
        headings: 3,
        links: 14,
        table_rows: 0,
        max_line: 966,
    },
    ReplySpec {
        chars: 4_921,
        lines: 30,
        inline_code: 63,
        bold: 7,
        list_items: 6,
        headings: 3,
        links: 7,
        table_rows: 0,
        max_line: 597,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Variant {
    Baseline,
    Paths65,
    NoFileLinks,
    NoTable,
    NoInlineCode,
    ShortUser,
    ExpandedUser,
    NoTools,
}

impl Variant {
    fn name(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::Paths65 => "paths-65",
            Self::NoFileLinks => "no-file-links",
            Self::NoTable => "no-table",
            Self::NoInlineCode => "no-inline-code",
            Self::ShortUser => "short-user",
            Self::ExpandedUser => "expanded-user",
            Self::NoTools => "no-tools",
        }
    }

    fn selected() -> Vec<Self> {
        let all = [
            Self::Baseline,
            Self::Paths65,
            Self::NoFileLinks,
            Self::NoTable,
            Self::NoInlineCode,
            Self::ShortUser,
            Self::ExpandedUser,
            Self::NoTools,
        ];
        match std::env::var("DENSE_VARIANT") {
            Ok(name) => vec![
                all.into_iter()
                    .find(|variant| variant.name() == name)
                    .unwrap_or_else(|| panic!("unknown DENSE_VARIANT {name}")),
            ],
            Err(_) => all.to_vec(),
        }
    }
}

fn code_chip(reply_ix: usize, chip_ix: usize, variant: Variant) -> String {
    let file_like = match variant {
        Variant::Baseline
        | Variant::NoTable
        | Variant::ShortUser
        | Variant::ExpandedUser
        | Variant::NoTools => chip_ix.is_multiple_of(3),
        Variant::Paths65 => !chip_ix.is_multiple_of(3),
        Variant::NoFileLinks | Variant::NoInlineCode => false,
    };
    let inner = if file_like {
        format!(
            "desktop/crates/ui/src/markdown/part_{reply_ix}_{chip_ix}.rs:{}",
            20 + chip_ix
        )
    } else {
        format!("symbol_token_{reply_ix}_{chip_ix}")
    };
    if variant == Variant::NoInlineCode {
        inner
    } else {
        format!("`{inner}`")
    }
}

fn link_token(reply_ix: usize, link_ix: usize, variant: Variant) -> String {
    if matches!(variant, Variant::NoFileLinks | Variant::NoInlineCode) {
        return format!("reference-item-{reply_ix}-{link_ix}");
    }
    if link_ix.is_multiple_of(2) {
        format!(
            "[module_{reply_ix}_{link_ix}.rs](file:///synthetic/dense/src/module_{reply_ix}_{link_ix}.rs#L{})",
            10 + link_ix * 5
        )
    } else {
        format!(
            "[spec note {link_ix}](https://example.invalid/docs/reply-{reply_ix}/item-{link_ix})"
        )
    }
}

fn build_dense_line(
    prefix: &str,
    target_len: usize,
    [chips, bolds, links]: [usize; 3],
    reply_ix: usize,
    [chip_cursor, bold_cursor, link_cursor]: [&mut usize; 3],
    variant: Variant,
) -> String {
    let mut line = String::from(prefix);
    let mut c = 0;
    let mut b = 0;
    let mut l = 0;
    while c < chips || b < bolds || l < links || line.len() < target_len {
        if b < bolds {
            *bold_cursor += 1;
            line.push_str(&format!("**check {}** verifies ", *bold_cursor));
            b += 1;
        }
        if c < chips {
            *chip_cursor += 1;
            line.push_str(&code_chip(reply_ix, *chip_cursor, variant));
            line.push_str(" against ");
            c += 1;
        }
        if l < links {
            *link_cursor += 1;
            line.push_str(&link_token(reply_ix, *link_cursor, variant));
            line.push_str(" in ");
            l += 1;
        }
        if c >= chips && b >= bolds && l >= links {
            if line.len() >= target_len {
                break;
            }
            line.push_str(
                "the measured transcript layout path while keeping scroll behavior stable, ",
            );
        }
    }
    if line.len() > target_len + 40 && c >= chips && b >= bolds && l >= links {
        line.push('.');
    }
    line
}

fn build_reply(reply_ix: usize, spec: ReplySpec, variant: Variant) -> String {
    let mut lines: Vec<String> = Vec::with_capacity(spec.lines);
    let mut chip_cursor = 0usize;
    let mut bold_cursor = 0usize;
    let mut link_cursor = 0usize;

    let table_rows = if variant == Variant::NoTable {
        0
    } else {
        spec.table_rows
    };
    let table_lines = if table_rows > 0 { table_rows + 2 } else { 0 };
    let reserved = spec.headings + spec.list_items + table_lines;
    let remaining_lines = spec.lines.saturating_sub(reserved);
    let paragraph_count = (remaining_lines / 2).max(4);

    let total_body_blocks = spec.list_items + paragraph_count + table_rows;
    let chips_per_unit = spec.inline_code / total_body_blocks.max(1);
    let mut chips_left = spec.inline_code;
    let mut bolds_left = spec.bold;
    let mut links_left = spec.links;

    let take = |left: &mut usize, share: usize| -> usize {
        let n = share.min(*left);
        *left -= n;
        n
    };

    let mut headings_emitted = 0usize;
    let push_heading = |lines: &mut Vec<String>, headings_emitted: &mut usize| {
        if *headings_emitted < spec.headings {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            *headings_emitted += 1;
            let level = if *headings_emitted == 1 { "##" } else { "###" };
            lines.push(format!(
                "{level} Section {reply_ix}.{} — Dense transcript analysis",
                *headings_emitted
            ));
            lines.push(String::new());
        }
    };

    push_heading(&mut lines, &mut headings_emitted);

    if reply_ix == 3 {
        for item in 0..spec.list_items {
            let c = take(&mut chips_left, chips_per_unit.max(3));
            let b = take(&mut bolds_left, 2);
            let l = take(&mut links_left, usize::from(item < spec.links));
            let target = if item == 0 {
                spec.max_line
            } else {
                (spec.chars / total_body_blocks.max(1)).clamp(220, spec.max_line)
            };
            lines.push(build_dense_line(
                "- ",
                target,
                [c, b, l],
                reply_ix,
                [&mut chip_cursor, &mut bold_cursor, &mut link_cursor],
                variant,
            ));
        }
        lines.push(String::new());
    }

    if table_rows > 0 {
        push_heading(&mut lines, &mut headings_emitted);
        lines.push("| Surface | Key Path | Finding | Impact |".to_owned());
        lines.push("| --- | --- | --- | --- |".to_owned());
        for row in 0..table_rows {
            let c1 = code_chip(reply_ix, chip_cursor + 1, variant);
            chip_cursor += 1;
            chips_left = chips_left.saturating_sub(1);
            let c2 = code_chip(reply_ix, chip_cursor + 1, variant);
            chip_cursor += 1;
            chips_left = chips_left.saturating_sub(1);
            let lk = if links_left > 0 {
                links_left -= 1;
                link_cursor += 1;
                link_token(reply_ix, link_cursor, variant)
            } else {
                format!("row-{row}")
            };
            let b = if bolds_left > 0 {
                bolds_left -= 1;
                bold_cursor += 1;
                format!("**metric {row}**")
            } else {
                format!("metric {row}")
            };
            lines.push(format!(
                "| {b} | {c1} | compares {c2} with {lk} across viewport transitions | measured row {row} |"
            ));
        }
        lines.push(String::new());
    }

    let middle_paragraphs = paragraph_count.saturating_sub(1);
    for p in 0..middle_paragraphs {
        if p > 0 && p % 3 == 0 {
            push_heading(&mut lines, &mut headings_emitted);
        }
        let c = take(&mut chips_left, chips_per_unit.max(4));
        let b = take(&mut bolds_left, 1);
        let l = take(&mut links_left, 1);
        let target = if p == 0 {
            spec.max_line
        } else {
            (spec.chars / total_body_blocks.max(1)).clamp(260, spec.max_line)
        };
        lines.push(build_dense_line(
            "",
            target,
            [c, b, l],
            reply_ix,
            [&mut chip_cursor, &mut bold_cursor, &mut link_cursor],
            variant,
        ));
        lines.push(String::new());
    }

    while headings_emitted < spec.headings {
        push_heading(&mut lines, &mut headings_emitted);
    }

    if reply_ix != 3 {
        for _item in 0..spec.list_items {
            let c = take(&mut chips_left, chips_per_unit.max(3));
            let b = take(&mut bolds_left, 1);
            let l = take(&mut links_left, 1);
            let target = (spec.chars / total_body_blocks.max(1)).clamp(240, spec.max_line);
            lines.push(build_dense_line(
                "- ",
                target,
                [c, b, l],
                reply_ix,
                [&mut chip_cursor, &mut bold_cursor, &mut link_cursor],
                variant,
            ));
        }
        lines.push(String::new());
    }

    let tail_target = spec.max_line.min(
        spec.chars
            .saturating_sub(lines.iter().map(|l| l.len() + 1).sum::<usize>())
            .max(360),
    );
    lines.push(build_dense_line(
        "",
        tail_target,
        [chips_left, bolds_left, links_left],
        reply_ix,
        [&mut chip_cursor, &mut bold_cursor, &mut link_cursor],
        variant,
    ));

    lines.join("\n")
}

fn folded_user_prompt(short: bool) -> String {
    if short {
        return "Check the dense markdown scroll performance here.".to_owned();
    }
    (0..17)
        .map(|line| {
            format!(
                "Line {:02}: Review the observed slowdown between dense replies and verify layout, wrapping, links, and tables.",
                line + 1
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn dense_session(variant: Variant) -> HostSession {
    let mut blocks: Vec<Value> = Vec::with_capacity(340);
    let total_tools = if variant == Variant::NoTools { 0 } else { 221 };
    let mut tool_id = 0usize;
    let kinds = ["read", "search", "edit", "run"];

    for turn in 0..8usize {
        let user_text = if turn == 3 {
            folded_user_prompt(variant == Variant::ShortUser)
        } else {
            format!("Synthetic user prompt {turn}: investigate dense transcript scrolling.")
        };
        blocks.push(json!({
            "role": "user",
            "id": format!("u{turn}"),
            "text": user_text,
            "startedAt": 1_793_955_600_000_i64 + (turn as i64) * 120_000,
            "durationMs": 60_000_u64,
            "turn": {
                "runId": format!("r{turn}"),
                "state": "settled",
                "dispatchedAt": 1_793_955_600_000_i64 + (turn as i64) * 120_000
            }
        }));

        let tools_in_turn = if total_tools == 0 {
            0
        } else if turn < 7 {
            28
        } else {
            total_tools - 28 * 7
        };
        for _ in 0..tools_in_turn {
            let kind = kinds[tool_id % kinds.len()];
            blocks.push(json!({
                "role": "tool",
                "id": format!("t{tool_id}"),
                "title": "Inspect",
                "kind": kind,
                "detail": format!("desktop/crates/ui/src/markdown/file_{tool_id}.rs"),
                "status": "completed"
            }));
            tool_id += 1;
        }

        let reply_text = if let Some(&spec) = REPLIES.get(turn) {
            build_reply(turn, spec, variant)
        } else {
            format!("Follow-up summary for turn {turn} confirming the synthetic session tail.")
        };
        blocks.push(json!({
            "role": "assistant",
            "id": format!("a{turn}"),
            "text": reply_text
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
            "id": "dense-scroll",
            "harness": "antigravity",
            "model": "antigravity:synthetic",
            "modelSettings": {},
            "runtimeMode": "supervised",
            "title": "Dense markdown scroll fixture",
            "cwd": "/synthetic/dense",
            "blocks": blocks
        }
    }))
    .expect("synthetic dense session")
}

fn open_dense_world(variant: Variant) -> World {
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
        .open_window(DENSE_VIEWPORT, |_, cx| {
            let machine = Machine {
                machines,
                id: minicode_connection::machines::MachineId("synthetic".into()),
            };
            let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
            cx.new(|cx| {
                SessionView::new(
                    DraftKey {
                        environment_id: "synthetic".into(),
                        session_id: "dense-scroll".into(),
                    },
                    "dense-scroll".into(),
                    composer,
                    machine,
                    Rc::new(Clock::system()),
                    cx,
                )
            })
        })
        .expect("off-screen dense SessionView");
    bench::settle(&mut capture, window.into());
    let session = dense_session(variant);
    let list = window
        .update(capture.app(), |view, _, cx| {
            view.chat.layout = TranscriptLayout::Chat;
            view.seed(session, cx);
            if variant == Variant::ExpandedUser {
                view.transcript.toggle_row("user:u3", true);
            }
            view.error = None;
            assert!(matches!(view.reading, Reading::Loaded));
            cx.notify();
            view.transcript.feed().state().clone()
        })
        .expect("seed dense SessionView");
    bench::settle(&mut capture, window.into());
    World {
        capture,
        window,
        list,
        _runtime: runtime,
        _data: data,
    }
}

fn counter(stats: &gpui::frame_stats::FrameStats, name: &str) -> u32 {
    stats
        .counters
        .iter()
        .find(|(key, _)| *key == name)
        .map_or(0, |(_, count)| *count)
}

fn percentiles(samples: &[f64]) -> Value {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let at = |q: f64| sorted[((sorted.len() as f64 * q).ceil() as usize).saturating_sub(1)];
    json!({
        "p50_ms": at(0.5),
        "p95_ms": at(0.95),
        "p99_ms": at(0.99),
        "max_ms": sorted.last(),
        "over_120hz": samples.iter().filter(|ms| **ms > 1000. / 120.).count(),
        "over_60hz": samples.iter().filter(|ms| **ms > 1000. / 60.).count(),
    })
}

fn position_at_boundary(world: &mut World) -> (usize, usize, usize, usize) {
    let (row_a2, row_tail2, row_u3, row_a3) = world
        .window
        .read_with(world.capture.app(), |view, _| {
            let a2 = view.transcript.row_of_block("a2").expect("reply 3 row");
            let u3 = view.transcript.row_of_block("u3").expect("user 4 row");
            let a3 = view.transcript.row_of_block("a3").expect("reply 4 row");
            (a2, u3 - 1, u3, a3)
        })
        .expect("boundary rows");
    world.list.set_follow_mode(FollowMode::Normal);
    world.list.scroll_to(ListOffset {
        item_ix: row_a2,
        offset_in_item: px(0.),
    });
    bench::settle(&mut world.capture, world.window.into());
    let a2_height = world
        .list
        .bounds_for_item(row_a2)
        .expect("reply 3 measured")
        .size
        .height;
    let offset = (a2_height - px(90.)).max(px(0.));
    world.list.scroll_to(ListOffset {
        item_ix: row_a2,
        offset_in_item: offset,
    });
    world
        .window
        .update(world.capture.app(), |_, _, cx| cx.notify())
        .expect("redraw dense session at boundary");
    bench::settle(&mut world.capture, world.window.into());
    (row_a2, row_tail2, row_u3, row_a3)
}

fn run_variant(variant: Variant) {
    let mut world = open_dense_world(variant);
    let (row_a2, row_tail2, row_u3, row_a3) = position_at_boundary(&mut world);
    let viewport = world.list.viewport_bounds();
    let pointer = viewport.center();

    let visible_boundary = [row_a2, row_tail2, row_u3, row_a3].map(|ix| {
        world.list.bounds_for_item(ix).map(|b| {
            (
                f32::from(b.top()),
                f32::from(b.bottom()),
                f32::from(b.size.height),
            )
        })
    });

    if let Ok(dir) = std::env::var("SCROLL_DENSE_OUT") {
        std::fs::create_dir_all(&dir).expect("dense out dir");
        world
            .capture
            .app()
            .capture_screenshot(world.window.into())
            .expect("boundary capture")
            .save(format!("{dir}/dense-{}.png", variant.name()))
            .expect("save boundary capture");
    }

    world
        .capture
        .app()
        .update_window(world.window.into(), |_, window, cx| {
            window.simulate_mouse_move(pointer, cx);
        })
        .expect("pointer over boundary");
    bench::settle(&mut world.capture, world.window.into());

    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    take_rendered_rows();

    let tall_rows = world
        .window
        .read_with(world.capture.app(), |view, _| {
            view.transcript.feed().record_tall_rows()
        })
        .expect("tall rows");
    gpui::frame_stats::take();

    let mut scrub_total = Vec::with_capacity(SCRUB_STEPS);
    let mut scrub_draw = Vec::with_capacity(SCRUB_STEPS);
    let mut scrub_shape_lines = 0u64;
    let mut scrub_spaced = 0u64;
    let mut scrub_md_blocks = 0u64;
    let mut scrub_table_fits = 0u64;
    let mut scrub_link_overlays = 0u64;
    let mut scrub_rows_max = 0usize;

    for step in 0..SCRUB_STEPS {
        let dy = if step % 8 < 4 { -12. } else { 12. };
        let started = Instant::now();
        world.capture.app().advance_clock(GLIDE_FRAME);
        world
            .capture
            .app()
            .update_window(world.window.into(), |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::ScrollWheel(ScrollWheelEvent {
                        position: pointer,
                        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                        touch_phase: TouchPhase::Moved,
                        ..Default::default()
                    }),
                    cx,
                );
                window.simulate_next_frame(cx);
            })
            .expect("scrub step");
        world.capture.app().run_until_parked();
        let ms = started.elapsed().as_secs_f64() * 1000.;
        let stats = gpui::frame_stats::take();
        let rendered = take_rendered_rows();
        scrub_rows_max = scrub_rows_max.max(rendered.len());
        scrub_shape_lines += u64::from(counter(&stats, "shape:lines"));
        scrub_spaced += u64::from(counter(&stats, "spaced line layouts"));
        scrub_md_blocks += u64::from(counter(&stats, "markdown blocks built"));
        scrub_table_fits += u64::from(counter(&stats, "markdown table fits computed"));
        scrub_link_overlays += u64::from(counter(&stats, "markdown link overlays built"));
        scrub_total.push(ms);
        scrub_draw.push(stats.draw_time.as_secs_f64() * 1000.);
    }

    position_at_boundary(&mut world);
    gpui::frame_stats::take();
    take_rendered_rows();

    let mut swipe_total = Vec::with_capacity(SWIPE_FRAMES as usize * 2);
    let mut swipe_draw = Vec::with_capacity(SWIPE_FRAMES as usize * 2);
    let mut swipe_shape_lines = 0u64;
    let mut swipe_spaced = 0u64;
    let mut swipe_md_blocks = 0u64;
    let mut slow_frames = Vec::new();

    for (leg, direction) in [("down", -1.0_f32), ("up", 1.0_f32)] {
        for step in 0..SWIPE_FRAMES {
            let elapsed = step as f32 * GLIDE_FRAME.as_secs_f32();
            let dy = direction * SWIPE_START_PX * (-elapsed / SWIPE_DECAY_S).exp();
            let started = Instant::now();
            world.capture.app().advance_clock(GLIDE_FRAME);
            world
                .capture
                .app()
                .update_window(world.window.into(), |_, window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::ScrollWheel(ScrollWheelEvent {
                            position: pointer,
                            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                            touch_phase: TouchPhase::Moved,
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.simulate_next_frame(cx);
                })
                .expect("swipe step");
            world.capture.app().run_until_parked();
            let ms = started.elapsed().as_secs_f64() * 1000.;
            let stats = gpui::frame_stats::take();
            let rendered = take_rendered_rows();
            let shape_lines = counter(&stats, "shape:lines");
            let spaced = counter(&stats, "spaced line layouts");
            let md_blocks = counter(&stats, "markdown blocks built");
            swipe_shape_lines += u64::from(shape_lines);
            swipe_spaced += u64::from(spaced);
            swipe_md_blocks += u64::from(md_blocks);
            if ms > 8.333 {
                slow_frames.push(json!({
                    "leg": leg,
                    "step": step,
                    "ms": ms,
                    "draw_ms": stats.draw_time.as_secs_f64() * 1000.,
                    "shape_lines": shape_lines,
                    "spaced": spaced,
                    "md_blocks": md_blocks,
                    "rows": rendered,
                }));
            }
            swipe_total.push(ms);
            swipe_draw.push(stats.draw_time.as_secs_f64() * 1000.);
        }
    }
    slow_frames.sort_by(|a, b| {
        b["ms"]
            .as_f64()
            .unwrap_or(0.)
            .total_cmp(&a["ms"].as_f64().unwrap_or(0.))
    });
    slow_frames.truncate(6);

    let report = json!({
        "probe": "dense-markdown-boundary",
        "variant": variant.name(),
        "viewport": [f32::from(viewport.size.width), f32::from(viewport.size.height)],
        "tall_rows": tall_rows,
        "boundary_rows": visible_boundary,
        "scrub": {
            "steps": SCRUB_STEPS,
            "total": percentiles(&scrub_total),
            "draw": percentiles(&scrub_draw),
            "shape_lines": scrub_shape_lines,
            "spaced_line_layouts": scrub_spaced,
            "markdown_blocks_built": scrub_md_blocks,
            "table_fits_computed": scrub_table_fits,
            "link_overlays_built": scrub_link_overlays,
            "rows_rendered_max": scrub_rows_max,
        },
        "swipe": {
            "steps": swipe_total.len(),
            "total": percentiles(&swipe_total),
            "draw": percentiles(&swipe_draw),
            "shape_lines": swipe_shape_lines,
            "spaced_line_layouts": swipe_spaced,
            "markdown_blocks_built": swipe_md_blocks,
            "top_slow": slow_frames,
        },
    });
    eprintln!("dense-scroll-perf {report}");
}

#[test]
#[ignore = "optimized off-screen dense markdown boundary scroll probe; run with --release --ignored --nocapture --test-threads=1"]
#[expect(
    clippy::assertions_on_constants,
    reason = "asserts the build profile, which cfg! makes a constant"
)]
fn scroll_dense_markdown_boundary() {
    assert!(
        !cfg!(debug_assertions),
        "dense scroll baselines require --release"
    );
    for variant in Variant::selected() {
        run_variant(variant);
    }
}

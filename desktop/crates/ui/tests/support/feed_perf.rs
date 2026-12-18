use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, FollowMode, ListOffset, ListState, ScrollDelta, ScrollWheelEvent, TouchPhase,
    point, px,
};
use minicode_connection::minicode_protocol::sessions::{
    Block, HostSession, SessionAppend, SessionSync,
};
use minicode_launch::headless::Capture;
use serde_json::{Value, json};

const FRAME: Duration = Duration::from_nanos(16_666_667);
const STEPS: usize = 60;
const PIECES: usize = 1024;

#[path = "frame_audit.rs"]
mod frame_audit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Tail,
    Middle,
    Burst,
    Giant,
    Split,
    Paragraph,
    Table,
    Fence,
    Oversized,
    Interleaved,
    ImagesTail,
    ImagesMiddle,
    Resize,
    Gestures,
    Chrome,
    BurstTail,
    FenceTail,
    FenceMiddle,
    FenceBurstTail,
    FenceBurstMiddle,
    StreamImagesTail,
    StreamImagesMiddle,
}

impl Case {
    pub fn name(self) -> &'static str {
        match self {
            Self::Tail => "stream-tail",
            Self::Middle => "stream-middle",
            Self::Burst => "stream-burst",
            Self::Giant => "giant-turn",
            Self::Split => "split-turns",
            Self::Paragraph => "dense-paragraph",
            Self::Table => "large-table",
            Self::Fence => "fence-2048",
            Self::Oversized => "fence-oversized",
            Self::Interleaved => "interleaved-fences",
            Self::ImagesTail => "images-tail",
            Self::ImagesMiddle => "images-middle",
            Self::Resize => "resize-stream",
            Self::Gestures => "fling-reverse",
            Self::Chrome => "stationary-chrome",
            Self::BurstTail => "stream-burst-tail",
            Self::FenceTail => "fence-lifecycle-tail",
            Self::FenceMiddle => "fence-lifecycle-middle",
            Self::FenceBurstTail => "fence-lifecycle-burst-tail",
            Self::FenceBurstMiddle => "fence-lifecycle-burst-middle",
            Self::StreamImagesTail => "stream-images-tail",
            Self::StreamImagesMiddle => "stream-images-middle",
        }
    }

    pub fn selected() -> Vec<Self> {
        let all = [
            Self::Tail,
            Self::Middle,
            Self::Burst,
            Self::Giant,
            Self::Split,
            Self::Paragraph,
            Self::Table,
            Self::Fence,
            Self::Oversized,
            Self::Interleaved,
            Self::ImagesTail,
            Self::ImagesMiddle,
            Self::Resize,
            Self::Gestures,
            Self::BurstTail,
            Self::FenceTail,
            Self::FenceMiddle,
            Self::FenceBurstTail,
            Self::FenceBurstMiddle,
            Self::StreamImagesTail,
            Self::StreamImagesMiddle,
        ];
        match std::env::var("FEED_PERF_CASE") {
            Ok(name) if name == Self::Chrome.name() => vec![Self::Chrome],
            Ok(name) => vec![
                all.into_iter()
                    .find(|case| case.name() == name)
                    .unwrap_or_else(|| panic!("unknown FEED_PERF_CASE {name}")),
            ],
            Err(_) => all.to_vec(),
        }
    }

    pub fn middle(self) -> bool {
        matches!(
            self,
            Self::Middle
                | Self::Burst
                | Self::ImagesMiddle
                | Self::Resize
                | Self::Gestures
                | Self::FenceMiddle
                | Self::FenceBurstMiddle
                | Self::StreamImagesMiddle
        )
    }

    pub fn streaming(self) -> bool {
        matches!(
            self,
            Self::Tail
                | Self::Middle
                | Self::Burst
                | Self::Interleaved
                | Self::Resize
                | Self::Chrome
                | Self::BurstTail
                | Self::FenceTail
                | Self::FenceMiddle
                | Self::FenceBurstTail
                | Self::FenceBurstMiddle
                | Self::StreamImagesTail
                | Self::StreamImagesMiddle
        )
    }

    pub fn images(self) -> bool {
        matches!(
            self,
            Self::ImagesTail
                | Self::ImagesMiddle
                | Self::StreamImagesTail
                | Self::StreamImagesMiddle
        )
    }

    pub fn fence_lifecycle(self) -> bool {
        matches!(
            self,
            Self::FenceTail | Self::FenceMiddle | Self::FenceBurstTail | Self::FenceBurstMiddle
        )
    }

    fn audited(self) -> bool {
        matches!(
            self,
            Self::BurstTail
                | Self::FenceTail
                | Self::FenceMiddle
                | Self::FenceBurstTail
                | Self::FenceBurstMiddle
                | Self::StreamImagesTail
                | Self::StreamImagesMiddle
        ) || std::env::var("FEED_PERF_AUDIT").is_ok_and(|value| value == "1")
    }

    pub fn giant(self) -> bool {
        matches!(
            self,
            Self::Giant
                | Self::Paragraph
                | Self::Table
                | Self::Fence
                | Self::Oversized
                | Self::Interleaved
        )
    }
}

pub struct Fixture {
    pub host: HostSession,
    pub expected: BTreeMap<String, String>,
    pub focus: String,
    pub image_ids: Vec<String>,
}

pub fn fixture(count: usize, app: &str, case: Case) -> Fixture {
    let mut blocks = Vec::new();
    let mut image_ids = Vec::new();
    let raster_bytes = include_str!("feed-raster.hex").trim().len() / 2;
    for index in 0..count {
        blocks.push(json!({"role":"user","id":format!("u{index}"),"text":format!("Inspect module {index}."),"turn":{"runId":format!("r{index}"),"state":"settled"}}));
        blocks.push(json!({"role":"tool","id":format!("t{index}"),"kind":"read","title":"Read","status":"completed","detail":"A short synthetic tool result."}));
        blocks.push(json!({"role":"assistant","id":format!("a{index}"),"text":format!("Module {index} is ready. **Preserve** its behavior and `source`.")}));
        if case.images() {
            let blob = format!("raster-{index}");
            image_ids.push(blob.clone());
            blocks.push(json!({"role":"image","id":format!("image-{index}"),"image":{"blobId":blob,"name":"raster.png","mimeType":"image/png","size":raster_bytes}}));
        }
    }
    let piece = |index| {
        format!(
            "Paragraph {index}: **stable** source with `inline code` and a [reference][ref].\n\n"
        )
    };
    let paragraphs = (0..PIECES).map(piece).collect::<String>();
    let code = |lines: usize, language: &str, closed: bool| {
        let body = (0..lines)
            .map(|index| format!("let value_{index} = input + {index};\n"))
            .collect::<String>();
        format!("```{language}\n{body}{}", if closed { "```\n" } else { "" })
    };
    let text = match case {
        Case::Giant => paragraphs,
        Case::Paragraph => (0..8192)
            .map(|index| format!("**word{index}** and `inline` "))
            .collect(),
        Case::Table => format!(
            "| Name | Value |\n|---|---|\n{}",
            (0..2048)
                .map(|index| format!("| Row {index} | **value** `{index}` |\n"))
                .collect::<String>()
        ),
        Case::Fence => code(2048, "rust", true),
        Case::Oversized => code(24_000, "rust", true),
        Case::Interleaved => code(10_000, "rust", false),
        _ => "A streaming response with café and 🦀.\n\n".into(),
    };
    if case == Case::Split {
        for index in 0..PIECES {
            blocks.push(json!({"role":"user","id":format!("piece-u{index}"),"text":"Continue.","turn":{"runId":format!("piece-r{index}"),"state":"settled"}}));
            blocks.push(
                json!({"role":"assistant","id":format!("piece-{index}"),"text":piece(index)}),
            );
        }
    }
    blocks.push(json!({"role":"user","id":"live-u","text":"Continue the response.","startedAt":3,"turn":{"runId":"live-r","state":if case.streaming() {"running"} else {"settled"}}}));
    blocks.push(json!({"role":"tool","id":"live-request","kind":"read","title":"Read","status":"completed","detail":"Ready."}));
    if case != Case::Split {
        blocks.push(json!({"role":"assistant","id":"live-a","text":text}));
    }
    if case == Case::Interleaved {
        blocks.push(json!({"role":"tasks","id":"fence-divider","text":"Check both code sources","items":[{"text":"Check each language","status":"pending"}]}));
        blocks
            .push(json!({"role":"assistant","id":"live-b","text":code(10_000,"typescript",false)}));
    }
    let host: HostSession = serde_json::from_value(json!({"projectId":"p","app":app,"revision":1,
        "status":if case.streaming(){"running"}else{"idle"},"runId":"live-r","createdAt":1,"updatedAt":3,
        "session":{"id":"stress","harness":"claude","model":"claude:opus","modelSettings":{},"runtimeMode":"supervised",
            "title":"Feed stress","cwd":"/synthetic/stress","busy":case.streaming(),"blocks":blocks}})).expect("synthetic feed workload");
    let expected = host
        .session
        .blocks
        .iter()
        .filter_map(|block| match block.as_ref() {
            Block::Assistant(reply) => Some((reply.id.clone(), reply.text.clone())),
            _ => None,
        })
        .collect();
    Fixture {
        host,
        expected,
        focus: if case == Case::Split {
            format!("piece-{}", PIECES / 2)
        } else {
            "live-a".into()
        },
        image_ids,
    }
}

pub enum Mutation {
    Sync(Box<SessionSync>),
    Image(String, minicode_ui::photos::Decoded),
    Appearance { light: bool, scale: f32 },
}

pub struct Facts {
    pub model: BTreeMap<String, String>,
    pub prepared: BTreeMap<String, String>,
    pub pending_requests: usize,
}

pub struct PreparationTimings(Instant);

impl Default for PreparationTimings {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl PreparationTimings {
    pub fn record(&mut self, name: &'static str) {
        let now = Instant::now();
        gpui::frame_stats::add(name, now.duration_since(self.0).as_micros() as u32);
        self.0 = now;
    }
}

pub struct Run<'a> {
    pub surface: &'a str,
    pub case: Case,
    pub fixture: Fixture,
    pub focus_row: usize,
    pub image_rows: BTreeMap<String, usize>,
    pub seed_and_draw_ms: f64,
}

pub fn model_texts(host: &HostSession) -> BTreeMap<String, String> {
    host.session
        .blocks
        .iter()
        .filter_map(|block| match block.as_ref() {
            Block::Assistant(reply) => Some((reply.id.clone(), reply.text.clone())),
            _ => None,
        })
        .collect()
}

pub fn delta(
    header: &mut HostSession,
    expected: &mut BTreeMap<String, String>,
    id: &str,
    append: &str,
) -> SessionSync {
    let source = expected.get_mut(id).expect("streamed block");
    let from = source.encode_utf16().count() as u64;
    source.push_str(append);
    let base = header.revision;
    header.revision += 1;
    SessionSync::Delta {
        base,
        value: header.clone(),
        block_ids: None,
        blocks: Vec::new(),
        appends: vec![SessionAppend {
            block_id: id.into(),
            from,
            append: append.into(),
        }],
    }
}

pub fn measure(
    capture: &mut Capture,
    window: AnyWindowHandle,
    state: &ListState,
    run: Run<'_>,
    mut mutate: impl FnMut(Vec<Mutation>, &mut Capture),
    inspect: impl FnOnce(&mut Capture) -> Facts,
) {
    let Run {
        surface,
        case,
        mut fixture,
        focus_row,
        image_rows,
        seed_and_draw_ms,
    } = run;
    let count = fixture
        .host
        .session
        .blocks
        .iter()
        .filter(|block| matches!(block.as_ref(),Block::User(user) if user.id.starts_with('u')))
        .count();
    eprintln!(
        "feed-perf ready pid={} surface={surface} case={} history={count}",
        std::process::id(),
        case.name()
    );
    let mut header = fixture.host.clone();
    header.session.blocks.clear();
    let cold = gpui::frame_stats::take();
    for _ in 0..3 {
        frame(capture, window);
    }
    if case.middle() {
        state.set_follow_mode(FollowMode::Normal);
        state.scroll_to(ListOffset {
            item_ix: state.item_count() / 2,
            offset_in_item: px(0.),
        });
    } else if case.giant() || case == Case::Split {
        let height = state
            .bounds_for_item(focus_row)
            .map_or(px(0.), |bounds| bounds.size.height);
        state.set_follow_mode(FollowMode::Normal);
        state.scroll_to(ListOffset {
            item_ix: focus_row,
            offset_in_item: height / 2.,
        });
    }
    redraw(capture, window);
    for _ in 0..3 {
        frame(capture, window);
    }
    let bounds = state.viewport_bounds();
    assert!(
        bounds.size.height > px(200.),
        "{surface}: empty stress viewport"
    );
    capture
        .app()
        .update_window(window, |_, window, cx| {
            window.simulate_mouse_move(bounds.center(), cx)
        })
        .expect("stress pointer");
    let before = state.logical_scroll_top();
    let anchor = state
        .bounds_for_item(before.item_ix)
        .expect("stress anchor");
    gpui::frame_stats::take();
    let started = Instant::now();
    wheel(capture, window, state, 1., false, TouchPhase::Started);
    let first = state.logical_scroll_top();
    let first_moved = (first.item_ix != before.item_ix
        || first.offset_in_item != before.offset_in_item)
        && state
            .bounds_for_item(before.item_ix)
            .is_some_and(|after| after.top() != anchor.top());
    let first_ms = started.elapsed().as_secs_f64() * 1000.;
    let first_stats = gpui::frame_stats::take();
    if case.streaming() && !case.middle() {
        state.set_follow_mode(FollowMode::Tail);
        redraw(capture, window);
    }
    let fixed = state.logical_scroll_top();
    let fixed_y = state
        .bounds_for_item(fixed.item_ix)
        .map(|bounds| f32::from(bounds.top()));
    let mut samples = Vec::new();
    let mut counters = BTreeMap::<String, u64>::new();
    let mut invariant_failures = Vec::new();
    let mut approval_seen = false;
    let audit = (case.audited() && (case.streaming() || case.images())).then(|| {
        frame_audit::Audit::start(
            state,
            focus_row,
            case.middle() && case != Case::Resize,
            case.fence_lifecycle(),
        )
    });
    let mut idle_samples = Vec::new();
    for step in 0..STEPS {
        let mut updates = Vec::new();
        if case.streaming() {
            let burst = if matches!(
                case,
                Case::Burst | Case::BurstTail | Case::FenceBurstTail | Case::FenceBurstMiddle
            ) && step % 6 == 0
            {
                8
            } else {
                1
            };
            for part in 0..burst {
                let id = if case == Case::Interleaved && (step + part) % 2 == 1 {
                    "live-b"
                } else {
                    "live-a"
                };
                let text = if case.fence_lifecycle() {
                    match (step % 20, part) {
                        (0, 0) => "```rust\n".into(),
                        (9, 0) => "```\n\nA stable paragraph after the fence.\n\n".into(),
                        (0..=8, _) => format!("let streamed_{step}_{part}: &str = \"café 🦀\";\n"),
                        _ => format!("Prose {step}.{part}.\n\n"),
                    }
                } else if case == Case::Interleaved {
                    format!("let streamed_{step}_{part} = input;\n")
                } else if step == STEPS - 2 {
                    "\n\n[ref]: https://example.invalid/ref\n\n[^late]: A late footnote.\n".into()
                } else {
                    format!("Delta {step}.{part}: café 🦀 [reference][ref] [^late].\n\n")
                };
                updates.push(Mutation::Sync(Box::new(delta(
                    &mut header,
                    &mut fixture.expected,
                    id,
                    &text,
                ))));
            }
            if step == STEPS / 2 {
                let base = header.revision;
                header.revision += 1;
                let changed: Arc<Block> = serde_json::from_value(json!({"role":"approval","id":"live-request","text":"Permit the synthetic operation?","requestId":"stress-approval"})).expect("approval update");
                updates.push(Mutation::Sync(Box::new(SessionSync::Delta {
                    base,
                    value: header.clone(),
                    block_ids: None,
                    blocks: vec![changed],
                    appends: Vec::new(),
                })));
                approval_seen = true;
            }
        }
        if case == Case::Resize && step % 10 == 0 {
            updates.push(Mutation::Appearance {
                light: step % 20 == 0,
                scale: if step % 20 == 0 { 1.125 } else { 1. },
            });
        }
        if case.images() && step < fixture.image_ids.len().min(30) {
            let image = raster(capture);
            let index = match step % 3 {
                0 => step,
                1 => fixture.image_ids.len() / 2 + step / 3,
                _ => fixture.image_ids.len() - 1 - step / 3,
            };
            updates.push(Mutation::Image(fixture.image_ids[index].clone(), image));
        }
        let image_row = updates.iter().find_map(|update| match update {
            Mutation::Image(id, _) => Some(
                *image_rows
                    .get(id)
                    .expect("image completion has an owning row"),
            ),
            _ => None,
        });
        if let Some(audit) = &audit {
            audit.begin_step(
                step,
                image_row,
                updates
                    .iter()
                    .any(|update| matches!(update, Mutation::Appearance { .. })),
            );
        }
        gpui::frame_stats::take();
        let inspection_before = audit
            .as_ref()
            .map_or(Duration::ZERO, frame_audit::Audit::inspection_time);
        let started = Instant::now();
        if case == Case::Resize && step % 10 == 0 {
            capture
                .app()
                .update_window(window, |_, window, _| {
                    window.resize(gpui::size(
                        px(if step % 20 == 0 { 960. } else { 1280. }),
                        px(800.),
                    ))
                })
                .expect("stress resize");
        }
        mutate(updates, capture);
        frame(capture, window);
        let inspection_after = audit
            .as_ref()
            .map_or(Duration::ZERO, frame_audit::Audit::inspection_time);
        let update_ms = started
            .elapsed()
            .saturating_sub(inspection_after - inspection_before)
            .as_secs_f64()
            * 1000.;
        let prepared = gpui::frame_stats::take();
        let old = state.logical_scroll_top();
        let mut direction = 0.;
        let started = Instant::now();
        if !case.streaming() && !case.images() {
            direction = gesture(step, case);
            wheel(
                capture,
                window,
                state,
                direction,
                case == Case::Gestures && step % 9 == 0,
                if step % 18 == 0 {
                    TouchPhase::Started
                } else if step % 18 >= 12 {
                    TouchPhase::Ended
                } else {
                    TouchPhase::Moved
                },
            );
        }
        let input_ms = started.elapsed().as_secs_f64() * 1000.;
        let drawn = gpui::frame_stats::take();
        let image_invalidated_owners: BTreeSet<_> = prepared
            .list_invalidations
            .iter()
            .chain(&drawn.list_invalidations)
            .filter(|(list, _)| *list == state.diagnostic_id())
            .flat_map(|(_, range)| range.clone())
            .filter(|row| *row < focus_row.saturating_sub(1))
            .collect();
        if let Some(owner) = image_row
            && image_invalidated_owners.iter().any(|row| *row != owner)
        {
            invariant_failures.push(format!("image completion at {step} invalidated unrelated owners: {image_invalidated_owners:?}; image owner {owner}"));
        }
        let at = state.logical_scroll_top();
        let drift = state
            .bounds_for_item(fixed.item_ix)
            .and_then(|bounds| fixed_y.map(|y| f32::from(bounds.top()) - y));
        if (case == Case::Middle || case == Case::Burst || case == Case::ImagesMiddle)
            && drift.is_some_and(|drift| drift.abs() > 0.01)
        {
            invariant_failures.push(format!("anchor drift at {step}: {drift:?}"));
        }
        for (name, count) in prepared.counters.iter().chain(&drawn.counters) {
            *counters.entry((*name).into()).or_default() += u64::from(*count);
        }
        samples.push(json!({"step":step,"update_and_draw_ms":update_ms,"update_excluding_draw_ms":(update_ms-prepared.draw_time.as_secs_f64()*1000.).max(0.),
            "input_and_draw_ms":input_ms,"draw_ms":(prepared.draw_time+drawn.draw_time).as_secs_f64()*1000.,"frames":prepared.frames+drawn.frames,
            "update_counters":prepared.counters,"draw_counters":drawn.counters,"direction":direction,"before_row":old.item_ix,"after_row":at.item_ix,
            "offset":f32::from(at.offset_in_item),"anchor_drift_px":drift,"following":state.is_following_tail(),
            "image_owner":image_row,"image_invalidated_owners":image_row.map(|_|image_invalidated_owners)}));
        if let Some(audit) = &audit {
            audit.idle();
            let inspection_before = audit.inspection_time();
            let started = Instant::now();
            redraw(capture, window);
            idle_samples.push(
                started
                    .elapsed()
                    .saturating_sub(audit.inspection_time() - inspection_before)
                    .as_secs_f64()
                    * 1000.,
            );
            gpui::frame_stats::take();
        }
    }
    let facts = inspect(capture);
    if facts.model != fixture.expected {
        invariant_failures.push("final protocol text mismatch".into());
    }
    if facts.prepared != fixture.expected {
        invariant_failures.push("final prepared document text mismatch".into());
    }
    if approval_seen && facts.pending_requests == 0 {
        invariant_failures.push("approval did not reach the view".into());
    }
    if !first_moved {
        invariant_failures.push("first upward input did not move".into());
    }
    let updates: Vec<_> = samples
        .iter()
        .map(|sample| {
            sample["update_and_draw_ms"]
                .as_f64()
                .expect("update metric")
        })
        .collect();
    let inputs: Vec<_> = samples
        .iter()
        .map(|sample| sample["input_and_draw_ms"].as_f64().expect("input metric"))
        .collect();
    let frame_audit = audit.as_ref().map(frame_audit::Audit::receipt);
    if let Some(audit) = &frame_audit
        && audit["passed"] != true
    {
        invariant_failures.push("intermediate draw audit failed; see frame_audit.failures".into());
    }
    let result = json!({"surface":surface,"case":case.name(),"history_rounds":count,"source_bytes":fixture.expected.values().map(String::len).sum::<usize>(),
        "steps":STEPS,"first_moved_event_zero_based":first_moved.then_some(0),"first_event_ms":first_ms,"first_event_draw_ms":first_stats.draw_time.as_secs_f64()*1000.,
        "cold_counters":cold.counters,"cold_seed_and_draw_ms":seed_and_draw_ms,"cold_draw_ms":cold.draw_time.as_secs_f64()*1000.,"update_and_draw":summary(&updates),"input_and_draw":summary(&inputs),
        "operation_counts":counters,"behavior_passed":invariant_failures.is_empty(),"behavior_failures":invariant_failures,"samples":samples,
        "frame_audit":frame_audit,"idle_refresh_and_draw":(!idle_samples.is_empty()).then(||summary(&idle_samples)),
        "draw_audit_enabled":audit.is_some(),
        "metric":"off-screen CPU/update-and-draw wall time; not presentation latency","os_momentum_metadata_available":false});
    if let Ok(out) = std::env::var("FEED_PERF_OUT") {
        std::fs::create_dir_all(&out).expect("feed stress artifact directory");
        let stem = format!("{surface}-{}-{count}", case.name());
        std::fs::write(
            format!("{out}/{stem}.json"),
            serde_json::to_vec_pretty(&result).expect("stress JSON"),
        )
        .expect("stress receipt");
        capture
            .app()
            .capture_screenshot(window)
            .expect("stress frame")
            .save(format!("{out}/{stem}.png"))
            .expect("stress capture");
    }
    eprintln!(
        "feed-perf {}",
        json!({"surface":surface,"case":case.name(),"history_rounds":count,"first_moved":first_moved,
        "update":result["update_and_draw"],"input":result["input_and_draw"],"counts":result["operation_counts"],"failures":result["behavior_failures"]})
    );
}

fn gesture(step: usize, case: Case) -> f32 {
    if case != Case::Gestures {
        return if step % 20 < 10 { 120. } else { -120. };
    }
    let ramp = [
        1., 1., 1., 16., 64., 256., 512., 1024., 768., 384., 192., 96., 48., 24., 12., 6., 3., 1.,
    ];
    ramp[step % ramp.len()]
        * if (step / ramp.len()).is_multiple_of(2) {
            1.
        } else {
            -1.
        }
}

pub fn frame(capture: &mut Capture, window: AnyWindowHandle) {
    capture.app().advance_clock(FRAME);
    capture
        .app()
        .update_window(window, |_, window, cx| window.simulate_next_frame(cx))
        .expect("stress animation frame");
    capture.app().run_until_parked();
}

fn redraw(capture: &mut Capture, window: AnyWindowHandle) {
    capture
        .app()
        .update_window(window, |_, window, _| window.refresh())
        .expect("stress redraw");
    frame(capture, window);
}

fn wheel(
    capture: &mut Capture,
    window: AnyWindowHandle,
    state: &ListState,
    distance: f32,
    lines: bool,
    phase: TouchPhase,
) {
    capture
        .app()
        .update_window(window, |_, window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::ScrollWheel(ScrollWheelEvent {
                    position: state.viewport_bounds().center(),
                    delta: if lines {
                        ScrollDelta::Lines(point(0., distance))
                    } else {
                        ScrollDelta::Pixels(point(px(0.), px(distance)))
                    },
                    touch_phase: phase,
                    ..Default::default()
                }),
                cx,
            )
        })
        .expect("stress wheel input");
    frame(capture, window);
}

pub fn summary(values: &[f64]) -> Value {
    let mut values = values.to_vec();
    values.sort_by(f64::total_cmp);
    let at = |fraction: f64| {
        values[((values.len() as f64 * fraction).ceil() as usize).saturating_sub(1)]
    };
    json!({"p50_ms":at(0.5),"p95_ms":at(0.95),"p99_ms":at(0.99),"max_ms":at(1.),"over_120hz":values.iter().filter(|value|**value>1000./120.).count()})
}

pub fn raster(capture: &mut Capture) -> minicode_ui::photos::Decoded {
    let hex = include_str!("feed-raster.hex").trim();
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("PNG fixture byte"))
        .collect::<Vec<_>>();
    capture.app().update(|cx| {
        minicode_ui::photos::decoded_image(
            minicode_app_client::rules::blobs::Blob {
                name: "raster.png".into(),
                mime_type: "image/png".into(),
                size: bytes.len() as u64,
                bytes,
            },
            cx.svg_renderer(),
        )
        .expect("synthetic raster decodes")
    })
}

#[test]
fn giant_and_split_workloads_keep_identical_assistant_source_bytes() {
    let giant = fixture(2, "minicode", Case::Giant);
    let split = fixture(2, "minicode", Case::Split);
    assert_eq!(
        giant.expected.values().map(String::len).sum::<usize>(),
        split.expected.values().map(String::len).sum::<usize>()
    );
    let split_source = (0..PIECES)
        .map(|index| split.expected[&format!("piece-{index}")].as_str())
        .collect::<String>();
    assert_eq!(giant.expected["live-a"], split_source);
}

#[test]
fn interleaved_fences_keep_distinct_prepared_reply_sources() {
    use minicode_app_client::rules::session_turns::{ReplyPart, Turn, group_turns};
    let fixture = fixture(1, "minibot", Case::Interleaved);
    let turns = group_turns(&fixture.host.session.blocks, &fixture.host.session, None);
    let replies: Vec<_> = turns
        .list()
        .iter()
        .filter_map(|turn| match turn {
            Turn::Agent(agent) => Some(agent),
            _ => None,
        })
        .flat_map(|agent| &agent.parts)
        .filter_map(|part| match part {
            ReplyPart::Markdown { id, text, .. } => Some((id.as_str(), text.as_str())),
            _ => None,
        })
        .collect();
    for id in ["live-a", "live-b"] {
        assert!(
            replies.contains(&(id, fixture.expected[id].as_str())),
            "{id}"
        );
    }
}

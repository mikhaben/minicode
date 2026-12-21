use super::animation_perf_tests::{
    OpenSession, WORKING_SESSIONS, measure_ticks, working_workspace, workspace_with,
};
use gpui::AnyWindowHandle;
use minicode_app_client::rules::blobs::Blob;
use minicode_connection::minicode_protocol::sessions::HostSession;
use minicode_ui::photos::{Decoded, ImageLoad};
use serde_json::json;
use std::rc::Rc;
use std::sync::Arc;

const TURNS: usize = 15;
const STEPS_PER_TURN: usize = 45;
const SHOT: (u32, u32) = (3248, 1968);
const FRAME: std::time::Duration = std::time::Duration::from_micros(8_333);
const FLINGS: [(f32, u32); 6] = [
    (-260., 70),
    (-320., 70),
    (300., 70),
    (-220., 70),
    (340., 70),
    (-300., 70),
];
const DECAY_S: f32 = 0.18;
const STREAM_EVERY: usize = 4;

fn shots(turn: usize) -> usize {
    [1, 2, 3, 1, 0][turn % 5]
}

fn agent_work_session() -> HostSession {
    let mut blocks = Vec::new();
    for turn in 0..TURNS {
        let attachments: Vec<_> = (0..shots(turn))
            .map(|shot| json!({"blobId":format!("shot-{turn}-{shot}"),"name":"image.png","mimeType":"image/png","kind":"image","size":930_000}))
            .chain((turn % 4 == 0).then(|| json!({"path":format!("/synthetic/recording-{turn}.mov"),"name":"Screen Recording.mov","mimeType":"video/quicktime","kind":"file","size":4_900_000})))
            .collect();
        blocks.push(json!({"role":"user","id":format!("u{turn}"),
            "text":format!("Problems on this page {turn} that should be fixed:\n1 - when I load this page it starts glitching before it becomes stable\n2 - if I reload it signs me out, find and fix\n3 - the button is ugly, make it the same size as the primary one\n\"Download for platform\" - first row"),
            "attachments":attachments,
            "turn":{"runId":format!("r{turn}"),"state":"settled"}}));
        for step in 0..STEPS_PER_TURN {
            blocks.push(json!({"role":"reasoning","id":format!("think-{turn}-{step}"),
                "text":"**Checking the layout** I am comparing the page against the reference before changing it."}));
            blocks.push(json!({"role":"tool","id":format!("t{turn}-{step}"),"kind":"execute","status":"completed",
                "title":format!("rg -n \"layout_{step}\" src/pages/area_{turn}"),
                "detail":"src/pages/area.tsx:12:  const layout = useLayout();\n".repeat(30)}));
            if step % 12 == 11 {
                blocks.push(json!({"role":"assistant","id":format!("c{turn}-{step}"),
                    "text":"I reproduced the jump on the page in WebKit. On reload, the heading moved up 71 px when the `placeholder` was replaced by the buttons."}));
            }
        }
        blocks.push(json!({"role":"assistant","id":format!("a{turn}"),
            "text":format!("I made the mock too broad in step {turn}. I'll use the existing `AtlasCard` and limit the choices to the centered loading animation and the signed-in account chip. The comparison will open directly on those two states.")}));
    }
    let last = blocks
        .iter_mut()
        .rev()
        .find(|block| block["role"] == "user")
        .expect("a synthetic prompt");
    last["turn"]["state"] = json!("running");
    serde_json::from_value(json!({"projectId":"p","app":"minicode","revision":1,"status":"running","createdAt":1,"updatedAt":2,
        "session":{"id":"scroll","harness":"codex","model":"codex:gpt","modelSettings":{},"runtimeMode":"supervised",
            "title":"Agent work","cwd":"/synthetic/scroll","busy":true,"blocks":blocks}}))
    .expect("synthetic agent work session")
}

fn screenshot(seed: usize) -> Decoded {
    let (width, height) = match std::env::var("FLING_SHOT") {
        Ok(size) => {
            let (width, height) = size.split_once('x').expect("FLING_SHOT is WIDTHxHEIGHT");
            (
                width.parse().expect("a width"),
                height.parse().expect("a height"),
            )
        }
        Err(_) => SHOT,
    };
    let pixels = image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([
            (x % 251) as u8,
            (y % 241) as u8,
            ((x ^ y) as usize + seed) as u8,
            255,
        ])
    });
    Decoded::with_thumbnail(
        Arc::new(gpui::RenderImage::new([image::Frame::new(pixels)])),
        width as f32,
        height as f32,
    )
}

fn fling(
    app: &mut gpui::HeadlessAppContext,
    window: AnyWindowHandle,
    pointer: gpui::Point<gpui::Pixels>,
    mut stream: impl FnMut(usize, &mut gpui::HeadlessAppContext),
) -> serde_json::Value {
    app.update_window(window, |_, window, cx| {
        window.simulate_mouse_move(pointer, cx)
    })
    .expect("headless window");
    app.run_until_parked();
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    let mut frames = Vec::new();
    let mut slow = Vec::new();
    let mut rendered = std::collections::BTreeMap::<&'static str, u32>::new();
    for (start, steps) in FLINGS {
        for step in 0..steps {
            let elapsed = step as f32 * FRAME.as_secs_f32();
            let dy = start * (-elapsed / DECAY_S).exp();
            let started = std::time::Instant::now();
            stream(frames.len(), app);
            app.advance_clock(FRAME);
            app.update_window(window, |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                        position: pointer,
                        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(dy))),
                        touch_phase: gpui::TouchPhase::Moved,
                        ..Default::default()
                    }),
                    cx,
                );
                window.simulate_next_frame(cx);
            })
            .expect("headless window");
            app.run_until_parked();
            let ms = started.elapsed().as_secs_f64() * 1000.;
            let stats = gpui::frame_stats::take();
            for (name, count) in &stats.rendered {
                *rendered.entry(name).or_default() += count;
            }
            if ms > FRAME.as_secs_f64() * 1000. {
                slow.push(json!({"frame": frames.len(), "dy": dy, "ms": ms,
                    "draw_ms": stats.draw_time.as_secs_f64() * 1000., "frames": stats.frames,
                    "counters": stats.counters.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>()}));
            }
            frames.push(ms);
        }
    }
    let mut sorted = frames.clone();
    sorted.sort_by(f64::total_cmp);
    let at = |q: f64| sorted[((sorted.len() - 1) as f64 * q) as usize];
    json!({
        "frames": frames.len(),
        "p50_ms": at(0.5),
        "p95_ms": at(0.95),
        "p99_ms": at(0.99),
        "max_ms": sorted[sorted.len() - 1],
        "over_120hz": slow.len(),
        "rendered": rendered,
        "slow": slow.into_iter().take(12).collect::<Vec<_>>(),
    })
}

#[test]
#[ignore = "optimized off-screen flings through an agent's working session; run explicitly with --release --ignored --nocapture"]
fn fling_through_an_agent_work_session() {
    let host = agent_work_session();
    let opened = std::rc::Rc::new(std::cell::RefCell::new(None));
    let keep = opened.clone();
    let mut world = workspace_with(host.clone(), WORKING_SESSIONS, move |view, cx| {
        *keep.borrow_mut() = Some(cx.entity());
        for turn in 0..TURNS {
            for index in 0..shots(turn) {
                crate::session_view::feed_perf_tests::set_image(
                    view,
                    format!("shot-{turn}-{index}"),
                    ImageLoad::Ready(screenshot(turn * 3 + index)),
                );
            }
        }
    });
    let pointer = gpui::point(gpui::px(800.), gpui::px(360.));
    for pass in ["cold", "warm"] {
        let line = fling(world.capture.app(), world.window, pointer, |_, _| {});
        let atlas = gpui_apple::metal_renderer::gpu_memory().atlas;
        eprintln!(
            "{}",
            json!({"surface":"minicode-agent-work-fling","pass":pass,"result":line,
                "atlas_image_bytes":atlas.image_tiles,"atlas_polychrome_bytes":atlas.polychrome})
        );
    }
    let view = opened.borrow().clone().expect("the open session view");
    let mut header = host.clone();
    header.session.blocks.clear();
    let mut expected = crate::session_view::feed_perf_tests::stress::model_texts(&host);
    let tail = format!("a{}", TURNS - 1);
    let line = fling(world.capture.app(), world.window, pointer, |frame, app| {
        if frame % STREAM_EVERY != 0 {
            return;
        }
        let sync = crate::session_view::feed_perf_tests::stress::delta(
            &mut header,
            &mut expected,
            &tail,
            " The agent keeps writing while the feed scrolls.",
        );
        app.update(|cx| {
            view.update(cx, |view, cx| {
                crate::session_view::feed_perf_tests::apply(
                    view,
                    vec![
                        crate::session_view::feed_perf_tests::stress::Mutation::Sync(Box::new(
                            sync,
                        )),
                    ],
                    cx,
                )
            })
        });
    });
    eprintln!(
        "{}",
        json!({"surface":"minicode-agent-work-fling","pass":"streaming","result":line})
    );
}

const LISTED_SESSIONS: usize = 1000;

fn long_session_list(world: &mut super::animation_perf_tests::World) {
    let rows: Vec<_> = (0..WORKING_SESSIONS)
        .map(|index| json!({"id":format!("w{index}"),"projectId":"p","revision":1,"status":"running","createdAt":1,"updatedAt":2,
            "title":format!("Working {index}"),"harness":"claude","cwd":"/synthetic/working","model":"claude:opus","runtimeMode":"supervised"}))
        .chain(std::iter::once(json!({"id":"scroll","projectId":"p","revision":1,"status":"running","createdAt":1,"updatedAt":3,
            "title":"Open working session","harness":"claude","cwd":"/synthetic/working","model":"claude:opus","runtimeMode":"supervised"})))
        .chain((0..LISTED_SESSIONS).map(|index| {
            let mut row = json!({"id":format!("listed{index}"),"projectId":"p","revision":1,"status":"idle","createdAt":10 + index,"updatedAt":11 + index,
                "title":format!("Listed session {index}"),"harness":"codex","cwd":"/synthetic/working","model":"codex:gpt","runtimeMode":"supervised"});
            if index % 3 != 0 {
                row["parentSessionId"] = json!(format!("listed{}", index - index % 3));
            }
            row
        }))
        .collect();
    let window = world
        .window
        .downcast::<super::Workspace>()
        .expect("a Workspace window");
    window
        .update(world.capture.app(), |workspace, _, cx| {
            workspace
                .sessions
                .apply_snapshot(
                    "p",
                    serde_json::from_value(json!(rows)).expect("listed rows"),
                )
                .expect("listed project");
            workspace.refresh_rail(cx);
            cx.notify();
        })
        .expect("list the synthetic sessions");
    crate::session_view::scroll_perf_tests::bench::settle(&mut world.capture, world.window);
}

#[test]
fn spinner_ticks_over_a_long_session_list_reuse_the_agent_statuses() {
    let mut world = working_workspace(40, OpenSession::Idle, WORKING_SESSIONS);
    long_session_list(&mut world);
    let cost = measure_ticks(&mut world.capture, world.window);
    assert!(
        cost.rendered
            .iter()
            .any(|(view, count)| *view == "workspace::Workspace" && *count > 0),
        "the rail's spinners no longer render the Workspace, so this guard measures nothing: {:?}",
        cost.rendered
    );
    let rebuilds = cost
        .counters
        .iter()
        .find(|(name, _)| *name == "agent memo rebuilds")
        .map_or(0, |(_, count)| *count);
    assert_eq!(
        rebuilds, 0,
        "{rebuilds} agent status rebuilds over {} ticks with unchanged sessions",
        cost.frames
    );
}

#[test]
#[ignore = "optimized off-screen spinner ticks over a long session list; run explicitly with --release --ignored --nocapture"]
fn spinner_ticks_over_a_long_session_list() {
    let mut world = working_workspace(40, OpenSession::Idle, WORKING_SESSIONS);
    long_session_list(&mut world);
    let cost = measure_ticks(&mut world.capture, world.window);
    eprintln!(
        "{}",
        json!({
            "surface": "minicode-long-list-ticks",
            "sessions": LISTED_SESSIONS + WORKING_SESSIONS + 1,
            "frames": cost.frames,
            "draw_ms_per_frame": cost.draw.as_secs_f64() * 1000. / cost.frames.max(1) as f64,
            "max_draw_ms": cost.max_draw.as_secs_f64() * 1000.,
            "rendered": cost.rendered.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>(),
            "counters": cost.counters.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>(),
        })
    );
}

#[test]
fn sent_screenshots_upload_thumbnails_rather_than_full_pixels() {
    let host: HostSession = serde_json::from_value(json!({"projectId":"p","app":"minicode","revision":1,"status":"idle","createdAt":1,"updatedAt":2,
        "session":{"id":"scroll","harness":"codex","model":"codex:gpt","modelSettings":{},"runtimeMode":"supervised",
            "title":"Screenshots","cwd":"/synthetic/scroll","busy":false,"blocks":[
                {"role":"user","id":"u0","text":"Fix these two pages.","turn":{"runId":"r0","state":"settled"},
                 "attachments":[
                    {"blobId":"shot-a","name":"a.png","mimeType":"image/png","kind":"image","size":930_000},
                    {"blobId":"shot-b","name":"b.png","mimeType":"image/png","kind":"image","size":930_000}]},
                {"role":"assistant","id":"a0","text":"Both pages are fixed."}]}}))
    .expect("a synthetic session with screenshots");
    let mut world = workspace_with(host, 0, |view, _| {
        for (index, key) in ["shot-a", "shot-b"].into_iter().enumerate() {
            crate::session_view::feed_perf_tests::set_image(
                view,
                key.into(),
                ImageLoad::Ready(screenshot(index)),
            );
        }
    });
    drop(world.capture.app().capture_screenshot(world.window));
    let uploaded = gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles;
    let full_bytes = (SHOT.0 * SHOT.1 * 4) as u64;
    assert!(uploaded > 0, "the screenshot cards drew no image");
    assert!(
        uploaded < full_bytes,
        "the two sent screenshots uploaded {uploaded} bytes, at least one full {}x{} screenshot ({full_bytes} bytes)",
        SHOT.0,
        SHOT.1
    );
}

const GENERATED_TURNS: usize = 200;
const GENERATED_EVERY: usize = 5;
const GENERATED_SIZES: [(u32, u32); 3] = [(1536, 1024), (1024, 1024), (1024, 1536)];

fn generated_group(turn: usize) -> usize {
    match turn % GENERATED_EVERY {
        2 => [2, 3, 4, 1][(turn / GENERATED_EVERY) % 4],
        _ => 0,
    }
}

fn generated_png(seed: usize) -> Vec<u8> {
    let (width, height) = GENERATED_SIZES[seed];
    let pixels = image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([
            (x % 251) as u8,
            (y % 241) as u8,
            ((x ^ y) as usize + seed) as u8,
            255,
        ])
    });
    let mut bytes = Vec::new();
    pixels
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("encode a synthetic generated image");
    bytes
}

fn generated_image_session(turns: usize, images: bool, encoded: &[Vec<u8>]) -> HostSession {
    let mut blocks = Vec::new();
    for turn in 0..turns {
        blocks.push(json!({"role":"user","id":format!("u{turn}"),
            "text":format!("Draw variant {turn} of the onboarding illustration in the brand colours."),
            "turn":{"runId":format!("r{turn}"),"state":"settled"}}));
        for step in 0..3 {
            blocks.push(json!({"role":"tool","id":format!("t{turn}-{step}"),"kind":"other","status":"completed",
                "title":"Generate image"}));
        }
        for shot in (0..generated_group(turn)).filter(|_| images) {
            let seed = (turn + shot) % GENERATED_SIZES.len();
            blocks.push(json!({"role":"image","id":format!("i{turn}-{shot}"),
                "image":{"blobId":format!("gen-{seed}-{turn}-{shot}"),"name":"image.png","mimeType":"image/png",
                    "size":encoded[seed].len()}}));
        }
        blocks.push(json!({"role":"assistant","id":format!("a{turn}"),
            "text":format!("Variant {turn} keeps the soft gradient and moves the character to the left third so the headline has room.")}));
    }
    let last = blocks
        .iter_mut()
        .rev()
        .find(|block| block["role"] == "user")
        .expect("a synthetic prompt");
    last["turn"]["state"] = json!("running");
    serde_json::from_value(json!({"projectId":"p","app":"minicode","revision":1,"status":"running","createdAt":1,"updatedAt":2,
        "session":{"id":"scroll","harness":"codex","model":"codex:gpt","modelSettings":{},"runtimeMode":"supervised",
            "title":"Generated images","cwd":"/synthetic/scroll","busy":true,"blocks":blocks}}))
    .expect("synthetic generated image session")
}

fn open_generated(
    host: HostSession,
    encoded: &[Vec<u8>],
) -> (
    super::animation_perf_tests::World,
    gpui::Entity<crate::session_view::SessionView>,
) {
    let opened = Rc::new(std::cell::RefCell::new(None));
    let keep = opened.clone();
    let mut world = workspace_with(host, 0, move |_, cx| {
        *keep.borrow_mut() = Some(cx.entity());
    });
    let view = opened.borrow().clone().expect("the open session view");
    world.capture.app().update(|cx| {
        let svg = cx.svg_renderer();
        view.update(cx, |view, cx| {
            crate::session_view::feed_perf_tests::load_requested_images(
                view,
                |id| {
                    let seed: usize = id
                        .split('-')
                        .nth(1)
                        .and_then(|seed| seed.parse().ok())
                        .expect("a synthetic blob id");
                    Blob {
                        name: "image.png".into(),
                        mime_type: "image/png".into(),
                        size: encoded[seed].len() as u64,
                        bytes: encoded[seed].clone(),
                    }
                },
                svg,
            );
            cx.notify();
        })
    });
    crate::session_view::scroll_perf_tests::bench::settle(&mut world.capture, world.window);
    (world, view)
}

#[test]
#[ignore = "optimized off-screen flings through grouped generated image previews; run explicitly with --release --ignored --nocapture"]
fn fling_through_generated_image_previews() {
    let encoded: Vec<Vec<u8>> = (0..GENERATED_SIZES.len()).map(generated_png).collect();
    let feeds = match std::env::var("FLING_GENERATED").as_deref() {
        Ok("plain") => vec![false],
        Ok("images") => vec![true],
        _ => vec![false, true],
    };
    for images in feeds {
        let host = generated_image_session(GENERATED_TURNS, images, &encoded);
        let (mut world, view) = open_generated(host.clone(), &encoded);
        let feed = if images { "images" } else { "plain" };
        let decoded_bytes = world
            .capture
            .app()
            .update(|cx| crate::session_view::feed_perf_tests::image_bytes(view.read(cx)));
        let pointer = gpui::point(gpui::px(800.), gpui::px(360.));
        for pass in ["cold", "warm"] {
            let line = fling(world.capture.app(), world.window, pointer, |_, _| {});
            let atlas = gpui_apple::metal_renderer::gpu_memory().atlas;
            eprintln!(
                "{}",
                json!({"surface":"minicode-generated-images-fling","feed":feed,"pass":pass,"result":line,
                    "decoded_image_bytes":decoded_bytes,"atlas_image_bytes":atlas.image_tiles})
            );
        }
        let mut header = host.clone();
        header.session.blocks.clear();
        let mut expected = crate::session_view::feed_perf_tests::stress::model_texts(&host);
        let tail = format!("a{}", GENERATED_TURNS - 1);
        let line = fling(world.capture.app(), world.window, pointer, |frame, app| {
            if frame % STREAM_EVERY != 0 {
                return;
            }
            let sync = crate::session_view::feed_perf_tests::stress::delta(
                &mut header,
                &mut expected,
                &tail,
                " The agent keeps writing while the feed scrolls.",
            );
            app.update(|cx| {
                view.update(cx, |view, cx| {
                    crate::session_view::feed_perf_tests::apply(
                        view,
                        vec![
                            crate::session_view::feed_perf_tests::stress::Mutation::Sync(Box::new(
                                sync,
                            )),
                        ],
                        cx,
                    )
                })
            });
        });
        eprintln!(
            "{}",
            json!({"surface":"minicode-generated-images-fling","feed":feed,"pass":"streaming","result":line})
        );
    }
}

#[test]
fn generated_image_previews_hold_and_upload_preview_pixels_rather_than_full_pixels() {
    let encoded: Vec<Vec<u8>> = (0..GENERATED_SIZES.len()).map(generated_png).collect();
    let (mut world, view) = open_generated(generated_image_session(3, true, &encoded), &encoded);
    drop(world.capture.app().capture_screenshot(world.window));
    let uploaded = gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles;
    let held = world
        .capture
        .app()
        .update(|cx| crate::session_view::feed_perf_tests::image_bytes(view.read(cx)));
    let (width, height) = GENERATED_SIZES[0];
    let full_bytes = (width * height * 4) as u64;
    assert!(uploaded > 0, "the generated image previews drew no image");
    assert!(
        uploaded < full_bytes,
        "two generated image previews uploaded {uploaded} bytes, at least one full {width}x{height} image ({full_bytes} bytes)"
    );
    assert!(
        (held as u64) < full_bytes,
        "two generated image previews hold {held} decoded bytes, at least one full {width}x{height} image ({full_bytes} bytes)"
    );
}

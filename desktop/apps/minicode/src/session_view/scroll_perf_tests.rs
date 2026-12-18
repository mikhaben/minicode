use super::*;
use std::cell::RefCell;
use std::time::{Duration, Instant};

mod dense;
mod open;

#[path = "../../../../crates/ui/tests/support/scroll_perf.rs"]
pub(crate) mod bench;

const GLIDE_FRAME: Duration = Duration::from_micros(8_333);

thread_local! {
    static RENDERED_ROWS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn note_rendered_row(index: usize) {
    RENDERED_ROWS.with_borrow_mut(|rows| rows.push(index));
}

fn take_rendered_rows() -> Vec<usize> {
    RENDERED_ROWS.with_borrow_mut(std::mem::take)
}

#[test]
#[ignore = "optimized off-screen scroll measurement; run explicitly with --release --ignored --nocapture"]
fn scroll_session_feed() {
    measure_session(TranscriptLayout::Chat, "minicode-feed");
}

#[test]
#[ignore = "optimized off-screen scroll measurement; run explicitly with --release --ignored --nocapture"]
fn scroll_full_transcript() {
    measure_session(TranscriptLayout::Full, "minicode-transcript");
}

fn measure_session(layout: TranscriptLayout, surface: &str) {
    for count in bench::counts() {
        let mut world = open_world(layout, count);
        bench::measure(
            &mut world.capture,
            world.window.into(),
            &world.list,
            surface,
            count,
        );
    }
}

struct World {
    capture: minicode_launch::headless::Capture,
    window: gpui::WindowHandle<SessionView>,
    list: gpui::ListState,
    _runtime: tokio::runtime::Runtime,
    _data: tempfile::TempDir,
}

fn open_world(layout: TranscriptLayout, count: usize) -> World {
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
                        session_id: "scroll".into(),
                    },
                    "scroll".into(),
                    composer,
                    machine,
                    Rc::new(Clock::system()),
                    cx,
                )
            })
        })
        .expect("off-screen SessionView");
    bench::settle(&mut capture, window.into());
    let session = bench::session(count, "minicode");
    let list = window
        .update(capture.app(), |view, _, cx| {
            view.chat.layout = layout;
            view.transcript
                .set_image("scroll-image".into(), bench::image(cx));
            view.seed(session, cx);
            view.error = None;
            assert!(matches!(view.reading, Reading::Loaded));
            cx.notify();
            view.transcript.feed().state().clone()
        })
        .expect("seed actual SessionView");
    World {
        capture,
        window,
        list,
        _runtime: runtime,
        _data: data,
    }
}

#[derive(Clone, Copy, Debug)]
enum Glide {
    PreviousPrompt,
    FarPrompt,
    Latest,
}

#[test]
#[ignore = "optimized off-screen prompt glide measurement; run explicitly with --release --ignored --nocapture"]
fn glide_over_the_feed() {
    for count in bench::counts() {
        let mut world = open_world(TranscriptLayout::Chat, count);
        bench::settle(&mut world.capture, world.window.into());
        for glide in [
            Glide::PreviousPrompt,
            Glide::PreviousPrompt,
            Glide::FarPrompt,
            Glide::PreviousPrompt,
            Glide::Latest,
        ] {
            measure_glide(&mut world, glide, count);
        }
    }
}

fn measure_glide(world: &mut World, glide: Glide, count: usize) {
    let window = world.window;
    window
        .update(world.capture.app(), |view, window, cx| match glide {
            Glide::PreviousPrompt => {
                let at = view.position.0;
                let id = view.prompts[at.saturating_sub(1)].id.clone();
                view.jump_to_prompt(&id, window, cx);
            }
            Glide::FarPrompt => {
                let id = view.prompts[view.prompts.len() / 2].id.clone();
                view.jump_to_prompt(&id, window, cx);
            }
            Glide::Latest => view.jump_to_latest(window, cx),
        })
        .expect("headless window");
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    take_rendered_rows();
    let mut frames = Vec::new();
    let mut repeated = 0;
    let mut rows = Vec::new();
    loop {
        let started = Instant::now();
        world.capture.app().advance_clock(GLIDE_FRAME);
        world
            .capture
            .app()
            .update_window(window.into(), |_, window, cx| {
                window.simulate_next_frame(cx);
            })
            .expect("headless window");
        world.capture.app().run_until_parked();
        frames.push(started.elapsed().as_secs_f64() * 1000.);
        let mut rendered = take_rendered_rows();
        rows.push(rendered.len());
        rendered.sort_unstable();
        let total = rendered.len();
        rendered.dedup();
        repeated += total - rendered.len();
        let running = window
            .read_with(world.capture.app(), |view, _| {
                view.transcript.feed().glide().is_running()
            })
            .expect("headless window");
        if !running {
            break;
        }
        assert!(frames.len() < 200, "{glide:?} never landed");
    }
    let mut sorted = frames.clone();
    sorted.sort_by(f64::total_cmp);
    let at = |q: f64| sorted[((sorted.len() - 1) as f64 * q) as usize];
    let budget = GLIDE_FRAME.as_secs_f64() * 1000.;
    eprintln!(
        "{}",
        serde_json::json!({
            "surface": "minicode-feed-glide",
            "items": count,
            "glide": format!("{glide:?}"),
            "frames": frames.len(),
            "p50_ms": at(0.5), "p95_ms": at(0.95), "p99_ms": at(0.99), "max_ms": sorted[sorted.len() - 1],
            "over_120hz": frames.iter().filter(|ms| **ms > budget).count(),
            "rows_rendered_max": rows.iter().max(),
            "rows_rendered_twice_in_a_frame": repeated,
        })
    );
}

#[test]
#[ignore = "optimized cold startup main-thread timings; run explicitly with --release --ignored --nocapture"]
#[expect(
    clippy::assertions_on_constants,
    reason = "asserts the build profile, which cfg! makes a constant"
)]
fn measure_cold_startup_sync() {
    assert!(
        !cfg!(debug_assertions),
        "cold startup measurements require --release"
    );
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="80"><text x="10" y="40" font-size="18">Cold fontdb</text></svg>"#;
    let renderer = gpui::SvgRenderer::new(std::sync::Arc::new(minicode_ui::IconAssets));
    let cold_svg_start = Instant::now();
    let _ = minicode_ui::photos::decoded_image(
        minicode_app_client::rules::blobs::Blob {
            name: "text.svg".into(),
            mime_type: "image/svg+xml".into(),
            size: svg.len() as u64,
            bytes: svg.as_bytes().to_vec(),
        },
        renderer.clone(),
    )
    .expect("cold text SVG decodes");
    let cold_svg_ms = cold_svg_start.elapsed().as_secs_f64() * 1000.;
    let warm_svg_start = Instant::now();
    let _ = minicode_ui::photos::decoded_image(
        minicode_app_client::rules::blobs::Blob {
            name: "text.svg".into(),
            mime_type: "image/svg+xml".into(),
            size: svg.len() as u64,
            bytes: svg.as_bytes().to_vec(),
        },
        renderer,
    )
    .expect("warm text SVG decodes");
    let warm_svg_ms = warm_svg_start.elapsed().as_secs_f64() * 1000.;
    let prewarmed_renderer = gpui::SvgRenderer::new(std::sync::Arc::new(minicode_ui::IconAssets));
    let bg_warm = std::thread::spawn({
        let prewarmed_renderer = prewarmed_renderer.clone();
        move || {
            gpui::SvgRenderer::warm_system_fonts();
            prewarmed_renderer.warm_fonts();
        }
    });
    bg_warm.join().expect("background font warm");
    let prewarmed_svg_start = Instant::now();
    let _ = minicode_ui::photos::decoded_image(
        minicode_app_client::rules::blobs::Blob {
            name: "text-prewarmed.svg".into(),
            mime_type: "image/svg+xml".into(),
            size: svg.len() as u64,
            bytes: svg.as_bytes().to_vec(),
        },
        prewarmed_renderer,
    )
    .expect("prewarmed text SVG decodes");
    let prewarmed_svg_ms = prewarmed_svg_start.elapsed().as_secs_f64() * 1000.;
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let sync_http_start = Instant::now();
    let _ =
        minicode_platform::http::WebClient::new(runtime.handle().clone()).expect("sync web client");
    let sync_http_ms = sync_http_start.elapsed().as_secs_f64() * 1000.;
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    let async_http_start = Instant::now();
    capture.app().update(|cx| {
        minicode_platform::http::install_background(runtime.handle().clone(), cx, |_, _| {});
    });
    let async_http_ms = async_http_start.elapsed().as_secs_f64() * 1000.;
    eprintln!(
        "{}",
        serde_json::json!({
            "probe": "cold-startup-main-thread",
            "svg_text_cold_ms": cold_svg_ms,
            "svg_text_warm_ms": warm_svg_ms,
            "svg_text_prewarmed_first_ms": prewarmed_svg_ms,
            "http_client_sync_ms": sync_http_ms,
            "http_client_background_ms": async_http_ms,
        })
    );
    for count in [250usize, 500, 1000] {
        let session = bench::session(count, "minicode");
        gpui::frame_stats::enable();
        gpui::frame_stats::take();
        let mut transcript = Transcript::default();
        let started = Instant::now();
        transcript.sync(&session);
        let total_ms = started.elapsed().as_secs_f64() * 1000.;
        let stats = gpui::frame_stats::take();
        let counters: serde_json::Map<String, serde_json::Value> = stats
            .counters
            .into_iter()
            .map(|(name, value)| (name.to_owned(), serde_json::Value::from(value)))
            .collect();
        eprintln!(
            "{}",
            serde_json::json!({
                "probe": "transcript-sync",
                "turns": count,
                "total_ms": total_ms,
                "counters": counters,
            })
        );
    }
}

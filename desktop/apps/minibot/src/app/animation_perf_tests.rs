use super::*;
use crate::conversation::open_perf_tests::{HOME, home_profile, idle_home, phase, working_home};
use crate::platform::platform_state;
use gpui::AnyWindowHandle;
use minicode_connection::link::HeldRetries;
use minicode_connection::minicode_protocol::sessions::{Block, HostSession, HostSessionSummary};
use minicode_launch::MockEndpoint;
use minicode_launch::headless::Capture;
use minicode_ui::photos::ImageLoad;
use serde_json::json;

const UNREACHABLE: &str = "ws://127.0.0.1:9/ws";
const VIEWPORT: gpui::Size<gpui::Pixels> = gpui::size(px(1280.), px(800.));
const TICKS: u32 = 30;
const FRAME: std::time::Duration = std::time::Duration::from_nanos(16_666_667);

pub(crate) struct World {
    pub(crate) capture: Capture,
    pub(crate) window: AnyWindowHandle,
    pub(crate) app: Entity<MiniApp>,
    _data: tempfile::TempDir,
}

fn summary(id: &str, status: &str) -> serde_json::Value {
    json!({"id":id, "projectId":"p", "app":"minibot", "revision":1, "status":status,
        "createdAt":1, "updatedAt":2, "title":format!("Synthetic {id}"), "harness":"claude",
        "cwd":"/synthetic/scroll", "model":"claude:opus", "runtimeMode":"supervised"})
}

pub(crate) fn settle(capture: &mut Capture, window: AnyWindowHandle) {
    for _ in 0..12 {
        capture
            .app()
            .update_window(window, |_, window, cx| window.simulate_next_frame(cx))
            .expect("headless window");
        capture.app().advance_clock(FRAME);
        capture.app().run_until_parked();
    }
}

pub(crate) fn home_beside_a_working_side_chat(home: HostSession, home_status: &str) -> World {
    let data = tempfile::tempdir().expect("isolated MiniBot data");
    let runtime = minicode_connection::runtime().expect("connection runtime");
    let mut capture = Capture::new(crate::mascot::MiniAssets);
    capture.app().update(|cx| {
        register_fonts(cx).expect("bundled fonts");
        minicode_ui::field::bind_keys(cx);
    });
    let launch = Launch {
        data_root: data.path().to_owned(),
        mock: Some(MockEndpoint {
            url: UNREACHABLE.into(),
            ticket: "00".into(),
        }),
        platform_state: None,
        screenshot: None,
        drive: None,
        launch_probe: None,
    };
    let platform = platform_state(None).expect("default platform state");
    let window = capture
        .app()
        .open_window(VIEWPORT, move |window, cx| {
            cx.new(|cx| {
                MiniApp::new(
                    launch,
                    None,
                    ThemeMode::Dark,
                    platform,
                    runtime,
                    notify_host::Effects::silent(),
                    window,
                    cx,
                )
            })
        })
        .expect("off-screen MiniApp");
    let app = window
        .update(capture.app(), |_, _, cx| cx.entity())
        .expect("MiniApp entity");
    let live = capture.app().update(|cx| app.read(cx).live.clone());
    capture.app().update(|cx| {
        let (machines, id) = live.read(cx).machine().expect("a synthetic machine");
        machines.update(cx, |machines, cx| {
            machines.time_retries(std::sync::Arc::new(HeldRetries::default()));
            machines.connect_url(id, UNREACHABLE, "00", cx);
        });
    });
    let started = std::time::Instant::now();
    while !capture.app().update(|cx| {
        matches!(
            live.read(cx).status,
            Status::Reconnecting { .. } | Status::Failed { .. }
        )
    }) {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(15),
            "the unreachable synthetic link did not settle within 15 s"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        capture.app().run_until_parked();
    }
    let rows: Vec<HostSessionSummary> = serde_json::from_value(json!([
        summary(HOME, home_status),
        summary("side", "running")
    ]))
    .expect("synthetic rail rows");
    capture.app().update(|cx| {
        live.update(cx, |live, cx| {
            live.open_at("synthetic");
            live.seen_at = Some(i64::MAX);
            live.profile = Some(home_profile());
            live.home = Some(home);
            let ImageLoad::Ready(image) = crate::conversation::open_perf_tests::image(cx) else {
                panic!("synthetic image decodes")
            };
            live.images
                .insert("scroll-image".into(), ImageLoad::Ready(image));
            cx.notify();
        });
        let side_data = app.read(cx).side_data.clone();
        side_data.update(cx, |side_data, cx| {
            side_data.rows = rows;
            side_data.loaded = true;
            cx.notify();
        });
    });
    settle(&mut capture, window.into());
    World {
        capture,
        window: window.into(),
        app,
        _data: data,
    }
}

pub(crate) fn ticks(world: &mut World) -> gpui::frame_stats::FrameStats {
    assert!(
        world
            .capture
            .app()
            .update(|cx| minicode_ui::motion::running(cx)),
        "a working side chat keeps the animation clock running"
    );
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    for _ in 0..TICKS {
        world.capture.app().advance_clock(minicode_ui::motion::TICK);
        world.capture.app().run_until_parked();
        world
            .capture
            .app()
            .update_window(world.window, |_, window, cx| window.simulate_next_frame(cx))
            .expect("headless window");
    }
    gpui::frame_stats::take()
}

#[test]
#[ignore = "optimized off-screen MiniApp animation-tick measurement"]
#[allow(
    clippy::print_stdout,
    reason = "the measurement prints one line per phase for the report"
)]
fn animation_ticks_beside_a_long_home() {
    let count = std::env::var("SCROLL_PERF_ITEMS").map_or(1000, |value| {
        value.parse().expect("SCROLL_PERF_ITEMS is a count")
    });
    for (name, home, status) in [
        ("idle home, working side chat", idle_home(count), "idle"),
        (
            "working home, working side chat",
            working_home(count),
            "running",
        ),
    ] {
        let mut world = home_beside_a_working_side_chat(home, status);
        let stats = ticks(&mut world);
        println!("{}", phase(name, count, stats));
    }
}

fn renders(stats: &gpui::frame_stats::FrameStats, view: &str) -> u32 {
    stats
        .rendered
        .iter()
        .filter(|(name, _)| *name == view)
        .map(|(_, count)| *count)
        .sum()
}

#[test]
fn a_rail_tick_reuses_the_idle_home_conversation_and_a_home_change_redraws_it() {
    let mut world = home_beside_a_working_side_chat(idle_home(40), "idle");
    let stats = ticks(&mut world);
    assert!(stats.frames > 0, "the working side chat animates the rail");
    assert_eq!(
        renders(&stats, "conversation::Conversation"),
        0,
        "an animation outside the home conversation leaves it cached"
    );
    assert!(stats.views_reused >= stats.frames);
    let live = world
        .capture
        .app()
        .update(|cx| world.app.read(cx).live.clone());
    world.capture.app().update(|cx| {
        live.update(cx, |live, cx| {
            let host = live.home.as_mut().expect("the synthetic home");
            host.revision += 1;
            let Some(Block::Assistant(reply)) = host
                .session
                .blocks
                .iter_mut()
                .rev()
                .find(|block| matches!(block.as_ref(), Block::Assistant(_)))
                .map(std::sync::Arc::make_mut)
            else {
                panic!("a reply")
            };
            reply.text.push_str(" Fresh text.");
            cx.notify();
        })
    });
    world.capture.app().run_until_parked();
    world
        .capture
        .app()
        .update_window(world.window, |_, window, cx| window.simulate_next_frame(cx))
        .expect("headless window");
    let stats = gpui::frame_stats::take();
    assert_eq!(
        renders(&stats, "conversation::Conversation"),
        1,
        "a change to the home redraws its cached conversation"
    );
}

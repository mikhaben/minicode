use super::feed_perf_tests::stress;
use super::scroll_perf_tests::bench;
use super::*;
use gpui::AppContext;
use minicode_connection::minicode_protocol::minibot::MinibotProfile;
use minicode_connection::minicode_protocol::sessions::HostSession;
use serde_json::{Value, json};

pub(crate) const HOME: &str = "scroll";

pub(crate) fn idle_home(count: usize) -> HostSession {
    bench::session(count, "minibot")
}

pub(crate) fn working_home(count: usize) -> HostSession {
    let mut host = serde_json::to_value(idle_home(count)).expect("home json");
    host["status"] = json!("running");
    host["runId"] = json!(format!("r{}", count - 1));
    host["session"]["busy"] = json!(true);
    let blocks = host["session"]["blocks"]
        .as_array_mut()
        .expect("synthetic blocks");
    let last_user = blocks
        .iter_mut()
        .rev()
        .find(|block| block["role"] == "user")
        .expect("a synthetic prompt");
    last_user["turn"]["state"] = json!("running");
    serde_json::from_value(host).expect("synthetic working home")
}

pub(crate) fn home_profile() -> MinibotProfile {
    serde_json::from_value(json!({
        "name":"Mini", "shape":"squircle", "color":format!("#{:06X}", minicode_theme::FACE_COLORS[0]),
        "tone":"warm", "onboarded":true, "updatedAt":1,
        "home":{"sessionId":HOME, "projectId":"p", "cwd":"/synthetic/scroll"}
    }))
    .expect("synthetic home profile")
}

pub(crate) fn phase(name: &str, count: usize, stats: gpui::frame_stats::FrameStats) -> Value {
    let mut rendered = stats.rendered;
    rendered.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let mut origins = stats.origins;
    origins.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    json!({
        "phase": name,
        "turns": count,
        "frames": stats.frames,
        "views_rendered": stats.views_rendered,
        "views_reused": stats.views_reused,
        "draw_ms": stats.draw_time.as_secs_f64() * 1000.,
        "max_draw_ms": stats.max_draw.as_secs_f64() * 1000.,
        "origins": origins,
        "rendered": rendered,
        "counters": stats.counters,
    })
}

pub(crate) fn image(cx: &gpui::App) -> ImageLoad {
    bench::image(cx)
}

fn last_reply(home: &HostSession) -> String {
    home.session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match block.as_ref() {
            Block::Assistant(reply) => Some(reply.id.clone()),
            _ => None,
        })
        .expect("a streamed reply")
}

#[test]
#[ignore = "optimized off-screen home open, delta, profile, image and idle measurements"]
#[allow(
    clippy::print_stdout,
    reason = "the measurement prints one line per phase for the report"
)]
fn home_open_costs() {
    for count in bench::counts() {
        let mut capture = minicode_launch::headless::Capture::new(crate::mascot::MiniAssets);
        capture.app().update(|cx| {
            crate::app::register_fonts(cx).expect("bundled fonts");
            crate::app::apply_theme(minicode_theme::MiniMode::Night, cx);
        });
        let home = working_home(count);
        let streamed = last_reply(&home);
        let mut header = home.clone();
        header.session.blocks.clear();
        let mut expected = stress::model_texts(&home);
        let live = capture.app().new(|cx| {
            let mut live = Live::with_sink(
                Status::Open {
                    generation: 1,
                    environment: "synthetic".into(),
                },
                None,
                cx,
            );
            live.seen_at = Some(i64::MAX);
            live.profile = Some(home_profile());
            live.home = Some(home);
            live.images
                .insert("scroll-image".into(), ImageLoad::Loading);
            live
        });
        gpui::frame_stats::enable();
        gpui::frame_stats::take();
        let shown = live.clone();
        let window = capture
            .app()
            .open_window(bench::VIEWPORT, |_, cx| {
                cx.new(|cx| Conversation::new(shown, None, cx))
            })
            .expect("off-screen home Conversation");
        bench::settle(&mut capture, window.into());
        let mut phases = vec![phase("first open", count, gpui::frame_stats::take())];
        let mut step = |name: &str, change: &mut dyn FnMut(&mut Live, &mut Context<Live>)| {
            gpui::frame_stats::take();
            capture
                .app()
                .update(|cx| live.update(cx, |live, cx| change(live, cx)));
            capture.app().run_until_parked();
            capture
                .app()
                .update_window(window.into(), |_, window, cx| {
                    window.simulate_next_frame(cx)
                })
                .expect("headless window");
            phases.push(phase(name, count, gpui::frame_stats::take()));
        };
        step("streaming delta", &mut |live, cx| {
            let sync = stress::delta(
                &mut header,
                &mut expected,
                &streamed,
                " More streamed text.",
            );
            live.simulate_session(sync, cx);
        });
        step("profile arrival", &mut |live, cx| {
            live.simulate_profile(home_profile(), cx);
        });
        step("image arrival", &mut |live, cx| {
            let ImageLoad::Ready(image) = bench::image(cx) else {
                panic!("synthetic image decodes")
            };
            live.simulate_image("scroll-image".into(), image, cx);
        });
        gpui::frame_stats::take();
        for _ in 0..30 {
            capture.app().advance_clock(minicode_ui::motion::TICK);
            capture.app().run_until_parked();
            capture
                .app()
                .update_window(window.into(), |_, window, cx| {
                    window.simulate_next_frame(cx)
                })
                .expect("headless window");
        }
        phases.push(phase(
            "30 animation ticks",
            count,
            gpui::frame_stats::take(),
        ));
        window
            .update(capture.app(), |conversation, _, cx| {
                let home = conversation.live.read(cx).home.as_ref().expect("home");
                assert_eq!(
                    conversation.documents[&streamed].text(),
                    stress::model_texts(home)[&streamed],
                    "the streamed reply is prepared from the model"
                );
            })
            .expect("final facts");
        for phase in phases {
            println!("{phase}");
        }
    }
}

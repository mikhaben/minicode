use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    AppContext as _, ExternalPaths, FileDropEvent, PlatformInput, WindowAppearance, point, px,
};
use minicode_theme::MiniMode;

use super::animation_perf_tests::{World, home_beside_a_working_side_chat, settle};
use super::{ThemeMode, apply_theme};
use crate::conversation::open_perf_tests::{HOME, idle_home};
use crate::drafts::DraftKey;

fn dispatch(world: &mut World, file_drop: FileDropEvent) {
    world
        .capture
        .app()
        .update_window(world.window, |_, window, cx| {
            window.dispatch_event(PlatformInput::FileDrop(file_drop), cx);
            window.draw(cx).clear(cx);
        })
        .expect("dispatch file drag");
    world.capture.app().run_until_parked();
}

#[test]
#[ignore = "off-screen Edge Light frames; set DROP_LIGHT_CAPTURE_OUT"]
fn capture_minibot_drop_light_night_and_day() {
    let out = PathBuf::from(std::env::var_os("DROP_LIGHT_CAPTURE_OUT").expect("capture output"));
    std::fs::create_dir_all(&out).expect("capture folder");
    let mut home = serde_json::to_value(idle_home(1)).expect("synthetic home");
    home["session"]["blocks"] = serde_json::json!([
        { "role": "user", "id": "u1", "text": "Has the macOS build finished?",
            "turn": { "runId": "r1", "state": "settled" } },
        { "role": "assistant", "id": "a1",
            "text": "The build finished. The log shows a timeout at notarization. Send me the screenshot and the build log." }
    ]);
    let dir = tempfile::tempdir().expect("synthetic files");
    let log = dir.path().join("notary-log.txt");
    let notes = dir.path().join("build-notes.md");
    std::fs::write(&log, "synthetic log").expect("write fixture");
    std::fs::write(&notes, "synthetic notes").expect("write fixture");
    for (mode, theme, appearance, name) in [
        (
            MiniMode::Night,
            ThemeMode::Dark,
            WindowAppearance::Dark,
            "night",
        ),
        (
            MiniMode::Day,
            ThemeMode::Light,
            WindowAppearance::Light,
            "day",
        ),
    ] {
        let host = serde_json::from_value(home.clone()).expect("synthetic transcript");
        let mut world = home_beside_a_working_side_chat(host, "idle");
        let window = world.window;
        world
            .capture
            .app()
            .simulate_appearance_change(window, appearance)
            .expect("test window appearance");
        world.app.update(world.capture.app(), |app, cx| {
            app.theme = theme;
            apply_theme(mode, cx);
            app.preview = None;
            app.previews = None;
            app.live.update(cx, |live, cx| {
                live.ended = None;
                live.failure = None;
                cx.notify();
            });
            let live = app.live.clone();
            app.conversation = cx.new(|cx| crate::conversation::Conversation::new(live, None, cx));
            let key = DraftKey {
                environment: "synthetic".into(),
                session: HOME.into(),
            };
            app.drafts.update(cx, |drafts, cx| {
                drafts
                    .drafts
                    .set(&key, "Check the notarization log first.".into());
                cx.notify();
            });
            cx.notify();
        });
        settle(&mut world.capture, window);
        let frame = |world: &mut World, ms, state| {
            world.capture.app().advance_clock(Duration::from_millis(ms));
            world
                .capture
                .app()
                .update_window(window, |_, window, cx| {
                    window.simulate_next_frame(cx);
                    window.draw(cx).clear(cx);
                })
                .expect("next frame");
            let image = world
                .capture
                .app()
                .capture_screenshot(window)
                .expect("capture");
            image
                .save(out.join(format!("minibot-{name}-{state}.png")))
                .expect("save");
            image
        };
        let position = point(px(700.), px(225.));
        let entry = |paths: Vec<PathBuf>| FileDropEvent::Entered {
            position,
            paths: ExternalPaths(paths.into()),
        };
        let idle = frame(&mut world, 0, "idle");
        dispatch(&mut world, entry(vec![log.clone(), notes.clone()]));
        let entering = frame(&mut world, 55, "entry");
        let active = frame(&mut world, 405, "active");
        dispatch(&mut world, FileDropEvent::Exited);
        let leaving = frame(&mut world, 45, "exit");
        let cleared = frame(&mut world, 115, "cleared");
        assert_ne!(idle, entering);
        assert_ne!(entering, active);
        assert_ne!(active, leaving);
        assert_ne!(leaving, cleared);
        dispatch(&mut world, entry(vec![log.clone()]));
        frame(&mut world, 460, "single");
        dispatch(&mut world, FileDropEvent::Submit { position });
        frame(&mut world, 120, "landing");
        frame(&mut world, 220, "attached");
    }
}

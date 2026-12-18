use super::*;
use crate::session_view::scroll_perf_tests::bench;
use crate::settings::appearance::Preferences;
use crate::settings::runtime::SettingsRuntime;
use crate::settings::view::SettingsView;
use gpui::AnyWindowHandle;
use minicode_ui::locator::{self, Find, Target};
use serde_json::json;

fn press(capture: &mut minicode_launch::headless::Capture, window: AnyWindowHandle, id: &str) {
    capture
        .app()
        .update_window(window, |_, window, cx| {
            let frame = locator::fresh_frame(window, cx);
            let target = locator::find(&frame, &Find::Id(id.into()), Some(Target::Press))
                .unwrap_or_else(|| panic!("control {id} is drawn"))
                .clone();
            locator::press(&target, window, cx);
        })
        .expect("settings window");
    capture.app().run_until_parked();
}

#[test]
fn chat_settings_change_the_already_open_cached_feed_and_persist() {
    let mut world = super::animation_perf_tests::working_workspace(
        1,
        super::animation_perf_tests::OpenSession::Working,
        0,
    );
    world.capture.app().update(|cx| {
        cx.set_reduce_motion(true);
        minicode_ui::screenshot::enter_capture_mode(cx);
        locator::start_locating(cx);
    });
    let window = world
        .window
        .downcast::<Workspace>()
        .expect("workspace window");
    let view = window
        .update(world.capture.app(), |workspace, _, _| {
            workspace.open.clone().expect("open feed")
        })
        .expect("workspace");
    world.capture.app().update(|cx| view.update(cx, |view, cx| {
        crate::session_view::feed_perf_tests::seed(view, serde_json::from_value(json!({
            "projectId":"p", "app":"minicode", "revision":2, "status":"running", "createdAt":1, "updatedAt":2,
            "session":{"id":"scroll", "harness":"claude", "model":"claude:opus", "modelSettings":{},
                "runtimeMode":"supervised", "title":"Preference probe", "cwd":"/synthetic/working", "busy":true,
                "blocks":[{"role":"user","id":"old-user","text":"Earlier prompt","turn":{"runId":"old-run","state":"settled"}},
                    {"role":"assistant","id":"old-reply","text":"Earlier response with enough history to fill the viewport.\n\n".repeat(60)},
                    {"role":"user","id":"u","text":"Preference probe /operator https://localhost:4320 /correct","turn":{"runId":"r","state":"running"}},
                    {"role":"assistant","id":"a","text":"A short reply."}]}
        })).expect("short running fixture"), cx);
        cx.notify();
    }));
    bench::settle(&mut world.capture, world.window);
    world.capture.app().update(|cx| {
        let composer = view.read(cx).composer().clone();
        composer.update(cx, |composer, cx| {
            composer.set_vocabulary(
                std::collections::HashMap::from([
                    (
                        "operator".into(),
                        minicode_app_client::rules::skills::SlashKind::Command,
                    ),
                    (
                        "correct".into(),
                        minicode_app_client::rules::skills::SlashKind::Skill,
                    ),
                ]),
                std::collections::HashSet::new(),
                cx,
            )
        });
    });
    let runtime = world
        .capture
        .app()
        .update(|cx| cx.global::<SettingsRuntime>().clone());
    let settings = world
        .capture
        .app()
        .open_window(bench::VIEWPORT, |window, cx| {
            window.activate_window();
            cx.new(|cx| {
                let mut view = SettingsView::new(
                    Vec::new(),
                    runtime.store.clone(),
                    runtime.shortcuts.clone(),
                    cx,
                );
                view.select("chat".into(), cx);
                view
            })
        })
        .expect("settings window");
    bench::settle(&mut world.capture, settings.into());
    let capture = |name: &str, world: &mut super::animation_perf_tests::World| {
        bench::settle(&mut world.capture, world.window);
        let image = world
            .capture
            .app()
            .capture_screenshot(world.window)
            .expect("feed pixels");
        if let Ok(out) = std::env::var("CHAT_PREFS_CAPTURE_OUT") {
            std::fs::create_dir_all(&out).expect("capture directory");
            image
                .save(std::path::Path::new(&out).join(format!("{name}.png")))
                .expect("save feed");
        }
        image
    };
    let chat = capture("chat-anchored", &mut world);
    press(
        &mut world.capture,
        settings.into(),
        "transcript-layout-option-0",
    );
    let full = capture("full-anchored", &mut world);
    assert!(chat != full, "Full width did not change the open feed");
    press(
        &mut world.capture,
        settings.into(),
        "transcript-layout-option-1",
    );
    let restored = capture("chat-restored", &mut world);
    assert!(full != restored, "Chat did not restore the bubble layout");
    press(&mut world.capture, settings.into(), "anchor-prompts");
    let unanchored = capture("chat-unanchored", &mut world);
    assert!(
        restored != unanchored,
        "turning anchoring off left the prompt at the top"
    );
    let (top, height) = view.read_with(world.capture.app(), |view, _| {
        let viewport = view.transcript().feed().state().viewport_bounds();
        (
            view.transcript()
                .prompt_row_top("u")
                .expect("latest prompt")
                - viewport.top(),
            viewport.size.height,
        )
    });
    assert!(
        top > height / 2.,
        "unanchored prompt {top:?} is not by the composer in {height:?}"
    );
    let prefs = Preferences::load(&runtime.store.borrow()).expect("saved chat preferences");
    assert_eq!(prefs.transcript_layout, "chat");
    assert!(!prefs.transcript_anchor);
    press(&mut world.capture, settings.into(), "anchor-prompts");
    assert!(
        unanchored != capture("chat-reanchored", &mut world),
        "turning anchoring on did not restore the prompt"
    );
    let (top, height) = view.read_with(world.capture.app(), |view, _| {
        let viewport = view.transcript().feed().state().viewport_bounds();
        (
            view.transcript()
                .prompt_row_top("u")
                .expect("latest prompt")
                - viewport.top(),
            viewport.size.height,
        )
    });
    assert!(
        top < height / 4.,
        "anchored prompt {top:?} is not at the top in {height:?}"
    );
}

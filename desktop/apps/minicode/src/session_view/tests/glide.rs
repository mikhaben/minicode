use super::*;

const FRAME: std::time::Duration = std::time::Duration::from_nanos(16_666_667);

pub(super) fn glide_frame(cx: &mut gpui::VisualTestContext) {
    cx.executor().advance_clock(FRAME);
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
}

pub(super) fn finish_glide(view: &Entity<SessionView>, cx: &mut gpui::VisualTestContext) {
    let frames = minicode_ui::glide::GLIDE.as_nanos() / FRAME.as_nanos() + 4;
    for _ in 0..frames {
        glide_frame(cx);
    }
    assert!(
        !view.read_with(cx, |view, _| view.transcript.feed().glide().is_running()),
        "the glide ends within {frames} frames"
    );
    glide_frame(cx);
    settle(cx);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen filmstrips of a prompt glide and Jump to latest; GLIDE_CAPTURE_OUT saves them"]
fn capture_prompt_glides() {
    use crate::session_view::scroll_perf_tests::bench;
    let out = std::path::PathBuf::from(
        std::env::var_os("GLIDE_CAPTURE_OUT").expect("GLIDE_CAPTURE_OUT names a scratch folder"),
    );
    std::fs::create_dir_all(&out).expect("capture folder");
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
        .open_window(gpui::size(px(900.), px(640.)), move |_, cx| {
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
    window
        .update(capture.app(), |view, _, cx| {
            view.seed(bench::session(12, "minicode"), cx);
            view.error = None;
            cx.notify();
        })
        .expect("seed the prompts");
    bench::settle(&mut capture, window.into());
    let strip =
        |capture: &mut minicode_launch::headless::Capture,
         name: &str,
         start: &dyn Fn(&mut SessionView, &mut Window, &mut Context<SessionView>)| {
            let mut frames = vec![
                capture
                    .app()
                    .capture_screenshot(window.into())
                    .expect("frame"),
            ];
            window
                .update(capture.app(), |view, window, cx| start(view, window, cx))
                .expect("start the glide");
            for step in 1..=40 {
                capture
                    .app()
                    .advance_clock(std::time::Duration::from_micros(8_333));
                capture
                    .app()
                    .update_window(window.into(), |_, window, cx| {
                        window.simulate_next_frame(cx);
                    })
                    .expect("headless window");
                capture.app().run_until_parked();
                if [3, 8, 16].contains(&step) {
                    frames.push(
                        capture
                            .app()
                            .capture_screenshot(window.into())
                            .expect("frame"),
                    );
                }
            }
            frames.push(
                capture
                    .app()
                    .capture_screenshot(window.into())
                    .expect("frame"),
            );
            let gap = 16;
            let (width, height) = frames[0].dimensions();
            let count = frames.len() as u32;
            let mut sheet = image::RgbaImage::from_pixel(
                width * count + gap * (count - 1),
                height,
                image::Rgba([128, 128, 128, 255]),
            );
            for (index, frame) in frames.iter().enumerate() {
                image::imageops::replace(
                    &mut sheet,
                    frame,
                    i64::from((width + gap) * index as u32),
                    0,
                );
            }
            sheet
                .save(out.join(format!("{name}.png")))
                .expect("save the filmstrip");
        };
    strip(&mut capture, "owner-prompt-nav", &|view, window, cx| {
        let at = view.position.0;
        let id = view.prompts[at.saturating_sub(1)].id.clone();
        view.jump_to_prompt(&id, window, cx);
    });
    strip(&mut capture, "far-prompt", &|view, window, cx| {
        let id = view.prompts[0].id.clone();
        view.jump_to_prompt(&id, window, cx);
    });
    strip(&mut capture, "owner-jump-latest", &|view, window, cx| {
        view.jump_to_latest(window, cx)
    });
}

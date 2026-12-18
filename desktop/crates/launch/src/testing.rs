use gpui::VisualTestContext;
use minicode_ui::locator::{self, Find, Located, Target};
use std::time::{Duration, Instant};

pub fn render_frame(cx: &mut VisualTestContext) {
    let _ = snapshot(cx);
}

fn snapshot(cx: &mut VisualTestContext) -> Vec<Located> {
    with_frame(cx, |frame, _, _| frame.to_vec())
}

pub fn with_frame<R>(
    cx: &mut VisualTestContext,
    use_frame: impl FnOnce(&[Located], &mut gpui::Window, &mut gpui::App) -> R,
) -> R {
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        let frame = locator::fresh_frame(window, cx);
        use_frame(&frame, window, cx)
    })
}

pub fn locate(cx: &mut VisualTestContext, query: &Find, target: Option<Target>) -> Option<Located> {
    locator::find(&snapshot(cx), query, target).cloned()
}

pub fn wait_for(
    cx: &mut VisualTestContext,
    query: &Find,
    target: Option<Target>,
    timeout: Duration,
) -> Located {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if let Some(found) = locate(cx, query, target) {
            return found;
        }
        assert!(
            started.elapsed() < timeout,
            "{query} is not drawn within {timeout:?}; elapsed {:?}",
            started.elapsed()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

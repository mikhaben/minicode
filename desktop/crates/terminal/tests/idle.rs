use std::time::Duration;

use gpui::{Focusable, TestAppContext, VisualTestContext};
use minicode_terminal::TerminalView;
use minicode_terminal::element::TerminalLook;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::motion::running;

fn wait(cx: &mut VisualTestContext, duration: Duration) {
    cx.executor().advance_clock(duration);
    cx.run_until_parked();
}

mod idle {
    use super::*;

    #[gpui::test]
    fn an_idle_terminal_requests_no_frame_beyond_the_cursor_blink(cx: &mut TestAppContext) {
        let look = cx.update(|cx| TerminalLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), cx));
        let (view, cx) = cx.add_window_view(|_, cx| TerminalView::new(look, cx));
        view.update(cx, |view, cx| view.feed(b"$ echo ok\r\nok\r\n$ ", cx));
        cx.run_until_parked();
        wait(cx, Duration::from_secs(2));
        assert!(
            !cx.update(|_, cx| running(cx)),
            "an unfocused terminal holds no lease"
        );
        assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 0);

        cx.update(|window, cx| {
            let focus = view.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
        wait(cx, Duration::from_secs(2));
        assert!(cx.update(|_, cx| running(cx)), "a focused cursor blinks");

        cx.update(|window, cx| window.blur(cx));
        cx.run_until_parked();
        wait(cx, Duration::from_secs(2));
        assert!(
            !cx.update(|_, cx| running(cx)),
            "blurring ends the blink lease"
        );
    }
}

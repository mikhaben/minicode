use super::*;
use gpui::AppContext;

#[path = "../../../../crates/ui/tests/support/scroll_perf.rs"]
pub(super) mod bench;

#[test]
#[ignore = "optimized off-screen scroll measurement; run explicitly with --release --ignored --nocapture"]
fn scroll_conversation_feed() {
    for count in bench::counts() {
        let mut capture = minicode_launch::headless::Capture::new(crate::mascot::MiniAssets);
        capture.app().update(|cx| {
            crate::app::register_fonts(cx).expect("bundled fonts");
            crate::app::apply_theme(minicode_theme::MiniMode::Night, cx);
        });
        let session = bench::session(count, "minibot");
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
            live.home = Some(session);
            live.images.insert("scroll-image".into(), bench::image(cx));
            live
        });
        let window = capture
            .app()
            .open_window(bench::VIEWPORT, |_, cx| {
                cx.new(|cx| Conversation::new(live, None, cx))
            })
            .expect("off-screen Conversation");
        let list = window
            .update(capture.app(), |conversation, _, _| {
                conversation.feed.state().clone()
            })
            .expect("conversation list");
        bench::measure(&mut capture, window.into(), &list, "minibot-feed", count);
    }
}

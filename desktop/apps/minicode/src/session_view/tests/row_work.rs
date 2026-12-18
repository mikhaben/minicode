use super::*;

fn counted(stats: &gpui::frame_stats::FrameStats, name: &str) -> u32 {
    stats
        .counters
        .iter()
        .find(|(counter, _)| *counter == name)
        .map_or(0, |(_, count)| *count)
}

fn short_turns() -> Result<Step<SessionTopic>, CommandError> {
    let blocks: Vec<serde_json::Value> = (0..12)
        .flat_map(|turn| {
            [
                json!({ "id": format!("u{turn}"), "role": "user", "text": format!("Prompt {turn}") }),
                json!({ "id": format!("a{turn}"), "role": "assistant", "text": format!("Reply {turn}") }),
            ]
        })
        .collect();
    snapshot(json!(blocks))
}

#[gpui::test]
fn a_drawn_feed_builds_its_reply_actions_once_not_for_every_row(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(short_turns(), cx);
    });
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    opened.cx.update(|window, _| window.refresh());
    opened.cx.run_until_parked();
    let stats = gpui::frame_stats::take();
    assert_eq!(
        (stats.frames, counted(&stats, "reply actions built")),
        (1, 1),
        "the feed's rows share one set of reply actions"
    );
}

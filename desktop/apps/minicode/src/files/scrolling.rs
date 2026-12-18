use gpui::VisualTestContext;

pub(crate) fn page_down_at_the_windows_right_edge(cx: &mut VisualTestContext) {
    minicode_launch::testing::render_frame(cx);
    let window = cx.update(|window, _| window.viewport_size());
    let track = gpui::point(window.width - gpui::px(3.), window.height - gpui::px(8.));
    cx.simulate_mouse_move(track, None, gpui::Modifiers::none());
    minicode_launch::testing::render_frame(cx);
    cx.simulate_click(track, gpui::Modifiers::none());
    cx.run_until_parked();
}

use gpui::{App, Window};

pub fn redraw_next_frame(window: &Window) {
    window.on_next_frame(|window, _| window.refresh());
}

pub fn repaint_next_frame(window: &Window) {
    let view = window.current_view();
    window.on_next_frame(move |_, cx| cx.notify_paint(view));
}

pub fn redraw_windows(cx: &mut App) {
    cx.defer(|cx| {
        for window in cx.windows() {
            let _ = window.update(cx, |root, _, cx| cx.notify(root.entity_id()));
        }
    });
}

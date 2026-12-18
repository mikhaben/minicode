use super::*;
use gpui::Window;

struct Visible {
    _release: Subscription,
}

impl Queue {
    pub(super) fn watch_editor_visibility(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit.is_none() {
            return;
        }
        let queue = cx.weak_entity();
        window.use_keyed_state("queued-editor-visible", cx, move |_, cx| {
            let show = queue.clone();
            cx.defer(move |cx| {
                let _ = show.update(cx, |queue, cx| {
                    queue.visible = true;
                    queue.sync_edit(cx);
                });
            });
            Visible {
                _release: cx.on_release(move |_, cx| {
                    cx.defer(move |cx| {
                        let _ = queue.update(cx, |queue, cx| {
                            queue.visible = false;
                            queue.leave(cx);
                        });
                    });
                }),
            }
        });
    }
}

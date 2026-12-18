use super::*;
use minicode_ui::photos::{
    decoded_image_with_source, release_embedded_images, release_unused_image,
};

impl SessionView {
    pub(crate) fn set_on_screen(&mut self, on_screen: bool, cx: &mut Context<Self>) {
        if self.transcript.is_parked() != on_screen {
            return;
        }
        if on_screen {
            self.restore_from_tab(cx);
        } else {
            for full in self.transcript.park() {
                release_unused_image(full, cx);
            }
            release_embedded_images(cx.entity_id(), cx);
        }
    }

    fn restore_from_tab(&mut self, cx: &mut Context<Self>) {
        for (key, source) in self.transcript.unpark() {
            let svg = cx.svg_renderer();
            cx.spawn(async move |view, cx| {
                let decoded = {
                    let source = source.clone();
                    cx.background_spawn(async move { decoded_image_with_source(source, svg) })
                        .await
                };
                let Ok(full) = decoded else {
                    return;
                };
                let _ = view.update(cx, |view, cx| {
                    if let Some(small) = view.transcript.restore_image(&key, &source, full) {
                        small.release_from_atlas(cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.schedule_pending_documents(cx);
        cx.notify();
    }
}

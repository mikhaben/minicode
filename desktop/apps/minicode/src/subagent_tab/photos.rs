use super::*;
use minicode_ui::viewer::{Gallery, Viewing, viewer};

impl SubagentTab {
    pub(super) fn open_photo(
        &mut self,
        gallery: Gallery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(viewing) = self.viewing.take() {
            viewing.release_from_atlas(cx);
        }
        self.viewer_opener = window.focused(cx);
        self.viewing = Some(Viewing::new(gallery, cx.background_executor().now()));
        self.viewer_focus.focus(window, cx);
        cx.notify();
    }

    fn close_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(viewing) = self.viewing.take() {
            viewing.release_from_atlas(cx);
        }
        if let Some(opener) = self.viewer_opener.take() {
            window.focus(&opener, cx);
        }
        cx.notify();
    }

    pub(super) fn render_photo(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let viewing = self.viewing.as_ref()?;
        let tab = cx.weak_entity();
        Some(viewer(
            &crate::photos::viewer_look(theme(cx)),
            window,
            cx,
            viewing,
            &self.viewer_focus,
            move |window, cx| {
                let _ = tab.update(cx, |tab, cx| tab.close_photo(window, cx));
            },
        ))
    }
}

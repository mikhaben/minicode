use std::rc::Rc;

use gpui::{Context, Focusable, Window};
use minicode_ui::modal::{self, Phase};
use minicode_ui::viewer::Viewing;

use crate::draft_files::DraftFile;
use crate::viewer;
use minicode_ui::minibot_tokens;

use super::Composer;

impl Composer {
    pub(super) fn open_photo(
        &mut self,
        file: &DraftFile,
        window: &mut Window,
        cx: &mut Context<Composer>,
    ) {
        let weak = cx.entity().downgrade();
        let notice: crate::file_preview::NoticeFn = Rc::new(move |msg, cx| {
            let _ = weak.update(cx, |composer, cx| {
                composer.notice = Some(msg);
                cx.notify();
            });
        });
        if crate::file_preview::play_draft_video(file, notice, cx) {
            return;
        }
        let Some(key) = self.shown.as_ref() else {
            return;
        };
        let files = self.drafts.read(cx).drafts.files(key);
        let Some(gallery) = minicode_ui::draft_files::gallery(files, &file.id, None) else {
            return;
        };
        self._viewer_leave = None;
        self.viewing = Some(Viewing::new(gallery, cx.background_executor().now()));
        self.viewer_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_photo(&mut self, window: &mut Window, cx: &mut Context<Composer>) {
        let Some(viewing) = &mut self.viewing else {
            return;
        };
        viewing.phase = Phase::Leaving;
        viewing.since = cx.background_executor().now();
        window.focus(&self.field.focus_handle(cx), cx);
        let leave = modal::transition(viewer::look(minibot_tokens(cx)).motion, cx);
        self._viewer_leave = Some(cx.spawn(async move |composer, cx| {
            cx.background_executor().timer(leave).await;
            let _gone = composer.update(cx, |composer, cx| {
                composer.viewing = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

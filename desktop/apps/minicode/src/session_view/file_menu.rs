use super::*;
use crate::files::{
    file_actions::{FileAction, run_file_action},
    reference_menu::ReferenceMenu,
};

impl SessionView {
    pub(super) fn open_inline_file(&mut self, path: &CodePath, cx: &mut Context<Self>) {
        let local = crate::scope::unscoped(&self.row_id).0.is_none();
        if crate::files::file_actions::inline_opens_default(&path.path, local) {
            if let Err(failure) = run_file_action(FileAction::OpenDefault, &path.path, None, cx) {
                cx.emit(SessionEvent::FileActionFailed(failure));
            }
        } else {
            cx.emit(SessionEvent::OpenFile(path.clone()));
        }
    }

    pub(super) fn render_file_menu(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (path, position, focus) = self.file_menu.clone()?;
        let view = cx.weak_entity();
        let open = view.clone();
        let cwd = self
            .live
            .value()
            .map(|host| crate::session_review::work_cwd(host).to_owned());
        let local = crate::scope::unscoped(&self.row_id).0.is_none();
        let done = Rc::new(move |failure, _: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |view, cx| {
                view.file_menu = None;
                if let Some(failure) = failure {
                    cx.emit(SessionEvent::FileActionFailed(failure));
                }
                cx.notify();
            });
        });
        let view = cx.weak_entity();
        Some(
            ReferenceMenu {
                path,
                position,
                focus,
                cwd,
                local,
            }
            .render(
                "transcript-file-menu",
                move |path, _, cx| {
                    let _ = open.update(cx, |view, cx| {
                        view.file_menu = None;
                        cx.emit(SessionEvent::OpenFile(path));
                        cx.notify();
                    });
                },
                done,
                move |_, _, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.file_menu = None;
                        cx.notify();
                    });
                },
            ),
        )
    }
}

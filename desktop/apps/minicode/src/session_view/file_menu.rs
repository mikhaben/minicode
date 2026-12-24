use super::*;
use crate::files::file_actions::check_local_html_open;
use crate::files::reference_menu::ReferenceMenu;
use minicode_app_client::rules::file_preview::{DocumentPreviewKind, document_preview_kind};
use minicode_app_client::rules::paths::resolve_workspace_path;

impl SessionView {
    pub(super) fn open_inline_file(&mut self, path: &CodePath, cx: &mut Context<Self>) {
        let local = crate::scope::unscoped(&self.row_id).0.is_none();
        let cwd = self
            .live
            .value()
            .map(|host| crate::session_review::work_cwd(host).to_owned());
        if local
            && let Some(resolved) = resolve_workspace_path(&path.path, cwd.as_deref(), None)
            && document_preview_kind(&resolved) == Some(DocumentPreviewKind::Html)
        {
            if let Err(failure) = check_local_html_open(&resolved) {
                cx.emit(SessionEvent::FileActionFailed(failure));
                return;
            }
            cx.emit(SessionEvent::OpenFile(CodePath {
                path: resolved,
                line: path.line,
            }));
            return;
        }
        cx.emit(SessionEvent::OpenFile(path.clone()));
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

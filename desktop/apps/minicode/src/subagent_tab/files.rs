use super::*;
use minicode_files::file_actions::check_local_html_open;
use minicode_files::reference_menu::ReferenceMenu;
use minicode_app_client::rules::file_preview::{DocumentPreviewKind, document_preview_kind};
use minicode_app_client::rules::paths::resolve_workspace_path;

impl SubagentTab {
    pub(super) fn open_inline_file(&mut self, path: &CodePath, cx: &mut Context<Self>) {
        let local = self.source.env.is_none();
        let cwd = self
            .live
            .value()
            .map(|host| crate::session_review::work_cwd(host).to_owned());
        if local
            && let Some(resolved) = resolve_workspace_path(&path.path, cwd.as_deref(), None)
            && document_preview_kind(&resolved) == Some(DocumentPreviewKind::Html)
        {
            if let Err(failure) = check_local_html_open(&resolved) {
                cx.emit(SubagentTabEvent::FileActionFailed(failure));
                return;
            }
            cx.emit(SubagentTabEvent::OpenFile(CodePath {
                path: resolved,
                line: path.line,
            }));
            return;
        }
        cx.emit(SubagentTabEvent::OpenFile(path.clone()));
    }

    pub(super) fn render_file_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (path, position, focus) = self.file_menu.clone()?;
        let tab = cx.weak_entity();
        let opened = tab.clone();
        let failed = tab.clone();
        let cwd = self
            .live
            .value()
            .map(|host| crate::session_review::work_cwd(host).to_owned());
        Some(
            ReferenceMenu {
                path,
                position,
                focus,
                cwd,
                local: self.source.env.is_none(),
            }
            .render(
                "subagent-file-menu",
                move |path, _, cx| {
                    let _ = opened.update(cx, |tab, cx| {
                        tab.file_menu = None;
                        cx.emit(SubagentTabEvent::OpenFile(path));
                        cx.notify();
                    });
                },
                Rc::new(move |failure, cx| {
                    let _ = failed.update(cx, |tab, cx| {
                        tab.file_menu = None;
                        if let Some(failure) = failure {
                            cx.emit(SubagentTabEvent::FileActionFailed(failure));
                        }
                        cx.notify();
                    });
                }),
                move |_, _, cx| {
                    let _ = tab.update(cx, |tab, cx| {
                        tab.file_menu = None;
                        cx.notify();
                    });
                },
            ),
        )
    }
}

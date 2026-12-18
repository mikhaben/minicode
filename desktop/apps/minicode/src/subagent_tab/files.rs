use super::*;
use crate::files::{
    file_actions::{FileAction, inline_opens_default, run_file_action},
    reference_menu::ReferenceMenu,
};

impl SubagentTab {
    pub(super) fn open_inline_file(&mut self, path: &CodePath, cx: &mut Context<Self>) {
        if inline_opens_default(&path.path, self.source.env.is_none()) {
            if let Err(failed) = run_file_action(FileAction::OpenDefault, &path.path, None, cx) {
                cx.emit(SubagentTabEvent::FileActionFailed(failed));
            }
        } else {
            cx.emit(SubagentTabEvent::OpenFile(path.clone()));
        }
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
                Rc::new(move |failure, _, cx| {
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

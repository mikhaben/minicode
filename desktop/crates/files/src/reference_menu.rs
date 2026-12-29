use std::rc::Rc;

use gpui::{AnyElement, App, FocusHandle, IntoElement, Pixels, Point, Window};
use minicode_app_client::rules::paths::resolve_workspace_path;
use minicode_ui::{
    code_block::CodePath,
    menu::{ActionMenu, MenuEntry, MenuItem},
    popover::{Anchor, Dismiss},
};

use super::file_actions::{
    FileAction, FileActionDone, PickFileAction, dispatch_file_action, file_actions_for,
};

pub struct ReferenceMenu {
    pub path: CodePath,
    pub position: Point<Pixels>,
    pub focus: Option<FocusHandle>,
    pub cwd: Option<String>,
    pub local: bool,
}

impl ReferenceMenu {
    pub fn render(
        self,
        id: &'static str,
        open: impl Fn(CodePath, &mut Window, &mut App) + 'static,
        done: FileActionDone,
        dismiss: impl Fn(Dismiss, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let path = self.path.clone();
        let focus = self.focus.clone();
        let mut entries: Vec<MenuEntry> = vec![
            MenuItem::new("Open in Minicode", move |window, cx| {
                if let Some(focus) = &focus {
                    window.focus(focus, cx);
                }
                open(path.clone(), window, cx);
            })
            .icon(minicode_ui::HugeIcon::File)
            .into(),
        ];
        let local = self.local
            && minicode_app_core::scope::host_path(&self.path.path)
                .0
                .is_none();
        let browser_path = if local && super::file_actions::is_html_file(&self.path.path) {
            resolve_workspace_path(&self.path.path, self.cwd.as_deref(), None)
        } else {
            None
        };
        let (path, cwd, focus) = (self.path.path, self.cwd, self.focus.clone());
        let actions = file_actions_for(local, &path);
        let pick: PickFileAction = Rc::new(move |action, window, cx| {
            if let Some(focus) = &focus {
                window.focus(focus, cx);
            }
            let reported = Rc::new(std::cell::Cell::new(false));
            let done_fail = done.clone();
            let reported_fail = reported.clone();
            let target = match action {
                FileAction::OpenDefaultBrowser => browser_path.as_deref().unwrap_or(&path),
                _ => &path,
            };
            dispatch_file_action(action, target, cwd.as_deref(), cx, move |failed, cx| {
                reported_fail.set(true);
                done_fail(Some(failed), cx);
            });
            if !reported.get() {
                done(None, cx);
            }
        });
        entries.extend(
            actions
                .into_iter()
                .filter(|action| *action != Some(FileAction::CopyName))
                .map(|action| match action {
                    None => MenuEntry::Separator,
                    Some(action) => {
                        let pick = pick.clone();
                        MenuItem::new(action.label(), move |window, cx| pick(action, window, cx))
                            .icon(action.icon())
                            .into()
                    }
                }),
        );
        ActionMenu::new(
            id,
            Anchor::Point(self.position),
            "File actions",
            move |reason, window, cx| {
                if matches!(reason, Dismiss::Escape)
                    && let Some(focus) = &self.focus
                {
                    window.focus(focus, cx);
                }
                dismiss(reason, window, cx);
            },
        )
        .entries(entries)
        .into_any_element()
    }
}

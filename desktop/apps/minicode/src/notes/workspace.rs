use super::*;
use crate::notes::{Event, Notes};
use minicode_display::paths::looks_like_project;

impl Workspace {
    pub fn open_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cx
            .try_global::<crate::settings::remaining::local::Local>()
            .is_some_and(|local| !local.notes)
        {
            return;
        }
        self.settings_view = None;
        self.leave_automations();
        self.close_jobs();
        self.close_inbox(cx);
        if let Some(view) = &self.notes.view {
            let cwd = self.tree_root(cx).filter(|cwd| host_path(cwd).0.is_none());
            let projects = self.picker_projects(None);
            view.update(cx, |notes, cx| {
                notes.set_context(cwd, projects, cx);
                notes.refresh(cx);
            });
            window.focus(&view.focus_handle(cx), cx);
            self.notes.open = true;
            cx.notify();
            return;
        }
        let Some(machine) = self.machine.clone() else {
            self.report("Connect this machine to read notes".into());
            cx.notify();
            return;
        };
        let cwd = self.tree_root(cx).filter(|cwd| host_path(cwd).0.is_none());
        let projects = self.picker_projects(None);
        let view = cx.new(|cx| Notes::new(machine, cwd, projects, cx));
        let focus = window.focused(cx);
        cx.subscribe_in(
            &view,
            window,
            move |workspace, _, event: &Event, window, cx| {
                match event {
                    Event::Close => {
                        workspace.notes.open = false;
                        if let Some(focus) = &focus {
                            window.focus(focus, cx);
                        }
                    }
                    Event::AddToChat(note) => {
                        let source = note
                            .source_cwd
                            .clone()
                            .filter(|cwd| looks_like_project(cwd));
                        if let Some(draft) = workspace.fresh_session(source, window, cx) {
                            let composer = draft.read(cx).composer().clone();
                            composer.update(cx, |composer, cx| composer.add_note(note, cx));
                            workspace.notes.open = false;
                            window.focus(&composer.focus_handle(cx), cx);
                        }
                    }
                }
                cx.notify();
            },
        )
        .detach();
        window.focus(&view.focus_handle(cx), cx);
        self.notes.view = Some(view);
        self.notes.open = true;
        cx.notify();
    }
}

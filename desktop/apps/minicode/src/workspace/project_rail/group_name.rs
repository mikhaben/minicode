use super::*;
use gpui::{Render, Styled, WeakEntity};
use minicode_ui::{InputLook, TextInput};

pub struct GroupName {
    id: String,
    field: Entity<Field>,
    workspace: WeakEntity<Workspace>,
    _submit: Subscription,
    blur: Option<Subscription>,
}

impl Render for GroupName {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        if self.blur.is_none() {
            let workspace = self.workspace.clone();
            self.blur = Some(
                cx.on_blur(&self.field.focus_handle(cx), window, move |_, _, cx| {
                    let workspace = workspace.clone();
                    cx.defer(move |cx| {
                        let _ =
                            workspace.update(cx, |workspace, cx| workspace.commit_group_name(cx));
                    });
                }),
            );
        }
        let theme = theme(cx);
        div().mb(px(8.)).child(TextInput::new(
            "project-group-name",
            self.field.clone(),
            InputLook::minicode(theme)
                .padded(px(10.), px(6.))
                .radius(minicode_theme::RADIUS_DESKTOP.md)
                .fill(theme.fill_subtle),
        ))
    }
}

impl Workspace {
    pub(super) fn prepare_group_name(&mut self, cx: &mut Context<Self>) {
        let Some(RailMenu::Group { id, .. }) = &self.projects_ui.menu else {
            return;
        };
        let Some(group) = self.projects.groups.iter().find(|group| group.id == *id) else {
            return;
        };
        let (id, name) = (id.clone(), group.name.clone());
        let workspace = cx.weak_entity();
        self.projects_ui.group_name = Some(cx.new(|cx| {
            let field = cx.new(|cx| {
                let mut field = Field::new(FieldKind::SingleLine, cx);
                field.set_label("Group name");
                field.set_text(name, cx);
                field
            });
            let submitted = workspace.clone();
            let submit = cx.subscribe(&field, move |_: &mut GroupName, _, event, cx| {
                if *event == FieldEvent::Submit {
                    let submitted = submitted.clone();
                    cx.defer(move |cx| {
                        let _ = submitted.update(cx, |workspace, cx| {
                            workspace.commit_group_name(cx);
                            workspace.close_rail_menu(cx);
                        });
                    });
                }
            });
            GroupName {
                id,
                field,
                workspace,
                _submit: submit,
                blur: None,
            }
        }));
    }

    pub(super) fn commit_group_name(&mut self, cx: &mut Context<Self>) {
        let Some(RailMenu::Group { id, .. }) = &self.projects_ui.menu else {
            return;
        };
        let Some(editor) = &self.projects_ui.group_name else {
            return;
        };
        let editor = editor.read(cx);
        if editor.id != *id {
            return;
        }
        let name = editor.field.read(cx).text().trim().to_owned();
        if name.is_empty() {
            return;
        }
        if let Some(group) = self
            .projects
            .groups
            .iter_mut()
            .find(|group| group.id == *id)
            && group.name != name
        {
            group.name = name;
            self.save_projects(cx);
        }
    }
    pub fn start_group_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.projects_ui.menu = None;
        let Some(name) = self
            .projects
            .groups
            .iter()
            .find(|group| group.id == id)
            .map(|group| group.name.clone())
        else {
            return;
        };
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("Group name");
            let end = name.len();
            field.set_text(name, cx);
            field.select_range(0..end, cx);
            field
        });
        let events = cx.subscribe(&field, |workspace, _, event, cx| {
            if *event == FieldEvent::Submit {
                workspace.finish_group_rename(true, cx);
            }
        });
        let handle = field.focus_handle(cx);
        let blur = cx.on_blur(&handle, window, |workspace, _, cx| {
            workspace.finish_group_rename(true, cx)
        });
        window.focus(&handle, cx);
        self.projects_ui.renaming = Some(GroupRename {
            id: id.to_owned(),
            field,
            _events: events,
            _blur: blur,
        });
        cx.notify();
    }

    pub fn finish_group_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some(renaming) = self.projects_ui.renaming.take() else {
            return;
        };
        cx.notify();
        let name = renaming.field.read(cx).text().trim().to_owned();
        if !commit || name.is_empty() {
            return;
        }
        if let Some(group) = self
            .projects
            .groups
            .iter_mut()
            .find(|group| group.id == renaming.id)
        {
            group.name = name;
            self.save_projects(cx);
        }
    }
}

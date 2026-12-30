use super::*;
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::Dismiss;

impl ProjectPicker {
    pub(super) fn context_key(
        &mut self,
        event: &KeyDownEvent,
        path: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.mode != PickerMode::Switch
            || !(event.keystroke.key == "contextmenu"
                || (event.keystroke.key == "f10" && event.keystroke.modifiers.shift))
        {
            return;
        }
        let path = path.map(str::to_owned).or_else(|| {
            self.active
                .checked_sub(usize::from(self.all_shown(cx)))
                .and_then(|index| {
                    self.shown(cx)
                        .get(index)
                        .map(|project| project.path.clone())
                })
        });
        let bounds = path.as_ref().and_then(|path| {
            self.row_anchors
                .borrow()
                .get(path)
                .and_then(AnchorSlot::bounds)
                .or_else(|| self.anchor.bounds())
        });
        if let (Some(path), Some(bounds)) = (path, bounds) {
            self.open_context_menu(
                &path,
                gpui::point(bounds.left(), bounds.bottom()),
                window,
                cx,
            );
            cx.stop_propagation();
        }
    }

    pub(super) fn trigger_name(&self, label: &str, in_project: bool) -> String {
        if self.names_any_folder {
            return label.to_owned();
        }
        if !in_project && !self.all.as_ref().is_some_and(|all| all.selected) {
            return "Choose project for note".into();
        }
        let action = if self.mode == PickerMode::Move {
            "Move note to project"
        } else {
            "Switch project"
        };
        format!("{action}, current project {label}")
    }

    pub(super) fn plain_menu(&self, cx: &mut Context<Self>) -> ActionMenu {
        let closed = cx.weak_entity();
        let projects = self.listed(cx);
        let initial = projects
            .iter()
            .position(|project| same_project_path(&project.path, &self.cwd))
            .unwrap_or(0);
        let entries = projects
            .iter()
            .zip(self.movable(&projects, cx))
            .map(|(project, movable)| {
                let picker = cx.weak_entity();
                let dragged = picker.clone();
                let dragged_path = project.path.clone();
                let path = project.path.clone();
                let mark_path = path.clone();
                let mark = project.mark.clone();
                let current = same_project_path(&path, &self.cwd);
                let item = MenuItem::new(project.label.clone(), move |window, cx| {
                    let _ = picker.update(cx, |picker, cx| {
                        picker.close(cx);
                        if !current {
                            cx.emit(ProjectPickerEvent::Selected(path.clone()));
                        }
                        picker.trigger_focus.focus(window, cx);
                    });
                })
                .leading(move |cx| {
                    let selector = format!("project-menu-mark-{mark_path}");
                    div()
                        .debug_selector(move || selector.clone())
                        .flex_none()
                        .children(project_mark(&mark, px(16.), MarkPlace::Leading, cx))
                        .into_any_element()
                })
                .selected(current);
                if !movable {
                    return item.into();
                }
                item.wrap(move |row, cx| {
                    dragged
                        .update(cx, |picker, cx| picker.draggable(row, &dragged_path, cx))
                        .unwrap_or_else(|_| div().into_any_element())
                })
                .into()
            })
            .collect::<Vec<MenuEntry>>();
        let new_project = self.new_project.then(|| {
            let picker = cx.weak_entity();
            MenuItem::new(NEW_PROJECT, move |_, cx| {
                let _ = picker.update(cx, |picker, cx| {
                    picker.close(cx);
                    cx.emit(ProjectPickerEvent::OpenProject);
                });
            })
            .icon(HugeIcon::FolderPlus)
        });
        ActionMenu::new(
            "project-picker-menu",
            Anchor::Slot(self.anchor.clone()),
            "Projects",
            move |reason, window, cx| {
                let _ = closed.update(cx, |picker, cx| {
                    picker.close(cx);
                    if reason == Dismiss::Escape {
                        picker.trigger_focus.focus(window, cx);
                    }
                });
            },
        )
        .width(px(240.))
        .max_height(px(320.))
        .initial_active(initial)
        .track_scroll(&self.drag.scroll)
        .align(Align::Start)
        .when(self.activity.is_keyboard(), |menu| {
            menu.opened_by_keyboard()
        })
        .entries(entries)
        .when_some(new_project, |menu, item| menu.footer(item))
    }
}

use super::*;
use minicode_ui::menu::picker::PickerRowState;
use minicode_ui::menu::picker::{
    PickerList, picker_empty, picker_footer, picker_line, picker_line_row, picker_panel,
    picker_popover, picker_search_over,
};

impl ProjectPicker {
    fn row(
        &self,
        index: usize,
        project: &PickerProject,
        movable: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = project.path.clone();
        let anchor = self
            .row_anchors
            .borrow_mut()
            .entry(path.clone())
            .or_default()
            .clone();
        let selector = format!("project-picker-row-{index}");
        let row = picker_line_row(
            SharedString::from(selector.clone()),
            gpui::Role::Button,
            project.label.clone(),
            self.activity.lit(self.active == index),
            theme,
        )
        .reachable(minicode_outline(theme));
        let row = self
            .face(row, project, theme, cx)
            .child(anchor.probe())
            .debug_selector(move || selector.clone())
            .tooltip(minicode_ui::tooltip::tooltip(project.path.clone()))
            .on_hover(cx.listener(move |picker, hovered: &bool, _, cx| {
                if *hovered && (picker.activity.pointer() || picker.active != index) {
                    picker.active = index;
                    cx.notify();
                }
            }))
            .when(self.mode == PickerMode::Switch, |row| {
                let path = path.clone();
                let keyed = path.clone();
                row.on_key_down(
                    cx.listener(move |picker, event: &KeyDownEvent, window, cx| {
                        picker.context_key(event, Some(&keyed), window, cx)
                    }),
                )
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |picker, event: &gpui::MouseDownEvent, window, cx| {
                        picker.open_context_menu(&path, event.position, window, cx)
                    }),
                )
            })
            .on_click(cx.listener(move |picker, _, _, cx| picker.pick(path.clone(), cx)));
        if movable {
            self.draggable(row, &project.path, cx)
        } else {
            row.into_any_element()
        }
    }

    pub(super) fn popover(&self, theme: &Theme, cx: &mut Context<Self>) -> Popover {
        let shown = self.shown(cx);
        let movable = self.movable(&shown, cx);
        let all = self.all.clone().filter(|_| self.all_shown(cx));
        let offset = usize::from(all.is_some());
        let count = shown.len() + offset;
        let keys = all
            .iter()
            .map(|_| SharedString::from("all"))
            .chain(
                shown
                    .iter()
                    .map(|project| SharedString::from(project.path.clone())),
            )
            .collect();
        let owner = cx.weak_entity();
        let colors = *theme;
        let list = if count == 0 {
            picker_panel()
                .child(picker_empty(NO_PROJECTS, theme))
                .into_any_element()
        } else {
            PickerList::new(
                "project-picker-list",
                keys,
                Some(self.active),
                px(ROW_HEIGHT),
                move |index, _, cx| {
                    owner
                        .update(cx, |picker, cx| {
                            if index == 0
                                && let Some(all) = &all
                            {
                                return picker_line(
                                    "project-picker-all",
                                    gpui::Role::Button,
                                    Icon::new(HugeIcon::Folder, px(16.), colors.text_tertiary),
                                    all.label.clone(),
                                    all.selected,
                                    picker.activity.lit(picker.active == 0),
                                    &colors,
                                )
                                .reachable(minicode_outline(&colors))
                                .debug_selector(|| "project-picker-all".to_owned())
                                .on_hover(cx.listener(|picker, hovered: &bool, _, cx| {
                                    if *hovered && (picker.activity.pointer() || picker.active != 0)
                                    {
                                        picker.active = 0;
                                        cx.notify();
                                    }
                                }))
                                .on_click(cx.listener(|picker, _, _, cx| picker.pick_all(cx)))
                                .into_any_element();
                            }
                            let project = index - offset;
                            picker.row(index, &shown[project], movable[project], &colors, cx)
                        })
                        .unwrap_or_else(|_| div().into_any_element())
                },
            )
            .track_scroll(&self.drag.scroll)
            .into_any_element()
        };
        let new_project = self.new_project.then(|| {
            picker_footer(
                picker_line(
                    "project-picker-new",
                    gpui::Role::Button,
                    Icon::new(HugeIcon::Plus, px(16.), theme.text_tertiary),
                    NEW_PROJECT,
                    false,
                    PickerRowState::Idle,
                    theme,
                )
                .debug_selector(|| "project-picker-new".to_owned())
                .reachable(minicode_outline(theme))
                .on_click(cx.listener(|picker, _, _, cx| {
                    picker.close(cx);
                    cx.emit(ProjectPickerEvent::OpenProject);
                })),
                theme,
            )
        });
        let dismiss = cx.weak_entity();
        picker_popover("project-picker-popover", Anchor::Slot(self.anchor.clone()))
            .options(PopoverOptions {
                side: Side::Top,
                align: Align::Start,
                gap: px(POPOVER_GAP),
                width: Some(px(POPOVER_WIDTH)),
                max_height: Some(px(POPOVER_MAX)),
                ..Default::default()
            })
            .on_dismiss(move |reason, window, cx| {
                let _ = dismiss.update(cx, |picker, cx| {
                    if picker.project_menu.read(cx).is_active() {
                        return;
                    }
                    picker.close(cx);
                    if reason == minicode_ui::popover::Dismiss::Escape {
                        picker.trigger_focus.focus(window, cx);
                    }
                });
            })
            .child(
                div()
                    .debug_selector(|| "project-picker-popover".to_owned())
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .capture_key_down(cx.listener(|picker, event: &KeyDownEvent, window, cx| {
                        if picker.query.focus_handle(cx).is_focused(window) {
                            picker.context_key(event, None, window, cx);
                            picker.arrow(event, cx);
                        }
                    }))
                    .child(picker_search_over(
                        self.choices(cx).len(),
                        self.query.clone(),
                        theme,
                        cx,
                    ))
                    .child(list)
                    .children(new_project),
            )
    }
}

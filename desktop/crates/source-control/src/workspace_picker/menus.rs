use super::*;
use minicode_ui::menu::picker::PickerRowState;
use minicode_ui::menu::picker::{
    PickerList, picker_check, picker_detail, picker_empty, picker_footer, picker_header,
    picker_label, picker_line, picker_line_row, picker_mark, picker_panel, picker_row,
    picker_search_over, picker_title,
};

impl WorkspacePicker {
    pub(super) fn mode_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let rows = [
            (WorkspaceMode::Current, "Current checkout"),
            (WorkspaceMode::Worktree, "New worktree"),
        ]
        .map(|(mode, text)| {
            let id = SharedString::from(format!("workspace-{}", workspace_label(mode)));
            let selector = id.clone();
            picker_line(
                id,
                gpui::Role::Button,
                Icon::new(workspace_icon(mode), px(16.), theme.text_tertiary),
                text,
                self.mode == mode,
                PickerRowState::Idle,
                theme,
            )
            .debug_selector(move || selector.to_string())
            .reachable(minicode_outline(theme))
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default()
            })
            .on_hover(cx.listener(|picker, over: &bool, _, cx| {
                if *over {
                    picker.close_existing(cx);
                }
            }))
            .on_click(cx.listener(move |picker, _, _, cx| picker.choose_mode(mode, cx)))
        });
        let existing = self.select.is_some().then(|| {
            picker_line_row(
                "workspace-existing",
                gpui::Role::Button,
                "Existing worktree…",
                PickerRowState::Idle,
                theme,
            )
            .debug_selector(|| "workspace-existing".to_owned())
            .reachable(minicode_outline(theme))
            .child(self.existing_anchor.probe())
            .child(picker_mark(Icon::new(
                HugeIcon::FolderTree,
                px(16.),
                theme.text_tertiary,
            )))
            .child(picker_label("Existing worktree…"))
            .child(picker_check(false, theme).child(Icon::new(
                HugeIcon::ChevronRight,
                px(14.),
                theme.text_tertiary,
            )))
            .on_hover(cx.listener(|picker, over: &bool, _, cx| {
                if *over {
                    picker.open_existing(cx);
                }
            }))
            .on_click(cx.listener(|picker, _, _, cx| picker.open_existing(cx)))
        });
        let settings = self.offers_settings.then(|| {
            picker_footer(
                picker_line(
                    "workspace-settings",
                    gpui::Role::Button,
                    Icon::new(HugeIcon::Settings, px(16.), theme.text_tertiary),
                    "Worktree settings",
                    false,
                    PickerRowState::Idle,
                    theme,
                )
                .debug_selector(|| "workspace-settings".to_owned())
                .reachable(minicode_outline(theme))
                .tooltip(tooltip("Open worktree settings"))
                .on_hover(cx.listener(|picker, over: &bool, _, cx| {
                    if *over {
                        picker.close_existing(cx);
                    }
                }))
                .on_click(cx.listener(|picker, _, _, cx| picker.open_settings(cx))),
                theme,
            )
        });
        let dismiss = cx.weak_entity();
        self.popover(
            "workspace-mode-menu",
            &self.mode_anchor,
            PopoverOptions {
                side: self.side,
                align: Align::Start,
                width: Some(px(MODE_WIDTH)),
                ..Default::default()
            },
        )
        .ignore(self.existing_surface.clone())
        .on_dismiss(move |_, _, cx| {
            let _ = dismiss.update(cx, |picker, cx| picker.close(true, cx));
        })
        .child(
            div()
                .debug_selector(|| "workspace-mode-menu".to_owned())
                .track_focus(&self.focus)
                .on_key_down(
                    cx.listener(|picker, event: &KeyDownEvent, _, cx| picker.mode_key(event, cx)),
                )
                .flex()
                .flex_col()
                .child(
                    picker_panel()
                        .child(
                            picker_header("Workspace", theme)
                                .flex()
                                .items_center()
                                .justify_between()
                                .children(
                                    Self::shortcut(cx)
                                        .map(|shortcut| div().text_step(TINY).child(shortcut)),
                                ),
                        )
                        .children(rows)
                        .children(existing),
                )
                .children(settings),
        )
        .into_any_element()
    }

    fn existing_row(
        &self,
        index: usize,
        tree: Worktree,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = SharedString::from(format!("workspace-tree-{index}"));
        let selector = id.clone();
        let path = tree.path.clone();
        let title = worktree_name(&tree);
        let busy = self.busy_path.as_deref() == Some(path.as_str());
        let blocked = self.busy_path.is_some();
        let mark = if busy {
            spinner("workspace-tree-busy", 16., theme.text_tertiary)
        } else {
            Icon::new(HugeIcon::FolderTree, px(16.), theme.text_tertiary).into_any_element()
        };
        picker_row(
            id,
            gpui::Role::MenuItem,
            title.clone(),
            self.activity
                .lit(self.active_existing == index)
                .disabled(blocked),
            theme,
        )
        .debug_selector(move || selector.to_string())
        .tooltip(tooltip(path.clone()))
        .when(blocked, |row| row.opacity(DISABLED).cursor_default())
        .when(!blocked, |row| {
            row.reachable(minicode_outline(theme)).on_click(
                cx.listener(move |picker, _, _, cx| picker.select_worktree(tree.clone(), cx)),
            )
        })
        .on_hover(cx.listener(move |picker, over: &bool, _, cx| {
            if *over && (picker.activity.pointer() || picker.active_existing != index) {
                picker.active_existing = index;
                cx.notify();
            }
        }))
        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.prevent_default()
        })
        .child(picker_mark(mark).mt(px(1.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(picker_title(title, theme.text).truncate())
                .child(picker_detail(pretty_cwd(&path), theme).truncate()),
        )
        .child(picker_check(false, theme).mt(px(2.)))
        .into_any_element()
    }

    pub(super) fn existing_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (trees, error) = match &self.worktrees {
            Some(Ok(list)) => (existing_worktrees(list), None),
            Some(Err(error)) => (Vec::new(), Some(error.clone())),
            None => (Vec::new(), None),
        };
        let content = if trees.is_empty() {
            picker_panel()
                .child(picker_empty(
                    if self.worktrees.is_none() {
                        "Loading worktrees…"
                    } else {
                        "No existing worktrees"
                    },
                    theme,
                ))
                .into_any_element()
        } else {
            let keys = trees
                .iter()
                .map(|tree| SharedString::from(tree.path.clone()))
                .collect();
            let owner = cx.weak_entity();
            let colors = *theme;
            PickerList::new(
                "workspace-existing-list",
                keys,
                Some(self.active_existing),
                px(50.),
                move |index, _, cx| {
                    owner
                        .update(cx, |picker, cx| {
                            picker.existing_row(index, trees[index].clone(), &colors, cx)
                        })
                        .unwrap_or_else(|_| div().into_any_element())
                },
            )
            .into_any_element()
        };
        self.popover(
            "workspace-existing-menu",
            &self.existing_anchor,
            PopoverOptions {
                side: Side::Right,
                align: Align::Start,
                gap: px(SUBMENU_GAP),
                width: Some(px(SUBMENU_WIDTH)),
                max_height: Some(px(SUBMENU_MAX)),
                ..Default::default()
            },
        )
        .keep_on_escape()
        .track(self.existing_surface.clone())
        .child(
            div()
                .id("workspace-existing-menu")
                .debug_selector(|| "workspace-existing-menu".to_owned())
                .on_hover(cx.listener(|picker, over: &bool, _, cx| {
                    if *over {
                        picker.open_existing(cx);
                    }
                }))
                .flex()
                .flex_col()
                .min_h_0()
                .child(content)
                .children(self.pick_error.clone().or(error).map(|error| {
                    picker_panel().child(picker_empty(error, theme).text_color(theme.failed))
                })),
        )
        .into_any_element()
    }

    pub(super) fn base_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.rows(cx);
        let keys = rows.iter().cloned().map(SharedString::from).collect();
        let owner = cx.weak_entity();
        let colors = *theme;
        let selected = self.base();
        let list = if rows.is_empty() {
            picker_panel()
                .child(picker_empty("No matching branches", theme))
                .into_any_element()
        } else {
            PickerList::new(
                "workspace-base-list",
                keys,
                Some(self.active),
                px(30.),
                move |index, _, cx| {
                    owner
                        .update(cx, |picker, cx| {
                            let name = rows[index].clone();
                            let id = SharedString::from(format!("workspace-base-{index}"));
                            let selector = id.clone();
                            picker_line(
                                id,
                                gpui::Role::ListBoxOption,
                                Icon::new(HugeIcon::GitBranch, px(16.), colors.text_tertiary),
                                name.clone(),
                                name == selected,
                                picker.activity.lit(index == picker.active),
                                &colors,
                            )
                            .debug_selector(move || selector.to_string())
                            .reachable(minicode_outline(&colors))
                            .on_hover(cx.listener(move |picker, over: &bool, _, cx| {
                                if *over {
                                    picker.activity.pointer();
                                    picker.active = index;
                                    cx.notify();
                                }
                            }))
                            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                                window.prevent_default()
                            })
                            .on_click(
                                cx.listener(move |picker, _, _, cx| picker.pick_base(index, cx)),
                            )
                            .into_any_element()
                        })
                        .unwrap_or_else(|_| div().into_any_element())
                },
            )
            .into_any_element()
        };
        let dismiss = cx.weak_entity();
        self.popover(
            "workspace-base-menu",
            &self.base_anchor,
            PopoverOptions {
                side: self.side,
                align: Align::Start,
                width: Some(px(BASE_WIDTH)),
                min_height: Some(px(BASE_MIN)),
                max_height: Some(px(BASE_MAX)),
                ..Default::default()
            },
        )
        .on_dismiss(move |_, _, cx| {
            let _ = dismiss.update(cx, |picker, cx| picker.close(true, cx));
        })
        .child(
            div()
                .debug_selector(|| "workspace-base-menu".to_owned())
                .capture_key_down(
                    cx.listener(|picker, event: &KeyDownEvent, _, cx| picker.arrow(event, cx)),
                )
                .flex()
                .flex_col()
                .min_h_0()
                .size_full()
                .child(picker_search_over(
                    base_rows(self.base_branches(), "").len(),
                    self.query.clone(),
                    theme,
                    cx,
                ))
                .child(list),
        )
        .into_any_element()
    }
}

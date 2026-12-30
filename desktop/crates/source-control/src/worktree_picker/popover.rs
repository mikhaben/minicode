use super::*;
use minicode_ui::menu::picker::PickerRowState;
use minicode_ui::menu::picker::{
    PickerList, picker_check, picker_detail, picker_empty, picker_footer, picker_line, picker_mark,
    picker_panel, picker_row, picker_search_over, picker_title,
};

impl WorktreePicker {
    fn row(
        &self,
        index: usize,
        tree: &Worktree,
        active: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = !self.removed && same_project_path(&tree.path, &self.execution_cwd);
        let selector = format!("working-copy-{index}");
        let (path, picked) = (tree.path.clone(), tree.clone());
        let enabled = !tree.missing && !self.pending;
        picker_row(
            SharedString::from(selector.clone()),
            gpui::Role::Button,
            tree_title(tree),
            self.activity.lit(active).disabled(!enabled),
            theme,
        )
        .debug_selector(move || selector.clone())
        .tooltip(minicode_ui::tooltip::tooltip(tree.path.clone()))
        .when(!enabled, |row| row.opacity(DISABLED).cursor_default())
        .on_mouse_move(cx.listener(move |picker, _: &gpui::MouseMoveEvent, _, cx| {
            if picker.activity.pointer() || picker.active_path.as_deref() != Some(path.as_str()) {
                picker.active_path = Some(path.clone());
                cx.notify();
            }
        }))
        .when(enabled, |row| {
            row.reachable(minicode_outline(theme))
                .on_click(cx.listener(move |picker, _, _, cx| picker.select(picked.clone(), cx)))
        })
        .child(
            picker_mark(Icon::new(
                if tree.is_main {
                    HugeIcon::GitBranch
                } else {
                    HugeIcon::FolderTree
                },
                px(16.),
                theme.text_tertiary,
            ))
            .mt(px(1.)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(picker_title(tree_title(tree), theme.text).truncate())
                .child(picker_detail(tree_place(tree), theme).truncate()),
        )
        .child(picker_check(current, theme).mt(px(2.)))
        .into_any_element()
    }

    fn footer_button(
        id: &'static str,
        icon: HugeIcon,
        label: &'static str,
        enabled: bool,
        theme: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        picker_line(
            id,
            gpui::Role::Button,
            Icon::new(icon, px(16.), theme.text_tertiary),
            label,
            false,
            PickerRowState::Idle.disabled(!enabled),
            theme,
        )
        .debug_selector(move || id.to_owned())
        .when(!enabled, |row| row.opacity(DISABLED).cursor_default())
        .when(enabled, |row| row.reachable(minicode_outline(theme)))
    }

    pub(super) fn popover(&self, theme: &Theme, cx: &mut Context<Self>) -> Popover {
        let rows = self.rows(cx);
        let active = self.active(&rows);
        let notice = if self.removed {
            Some("This session’s worktree was deleted. Select a working copy to continue.")
        } else if self.opens_new_session {
            Some("Another working copy opens a new session.")
        } else {
            None
        };
        let list = if rows.is_empty() {
            picker_panel()
                .child(picker_empty(
                    if self.data.is_none() && self.load_error.is_none() {
                        "Loading working copies…"
                    } else {
                        "No matching working copies"
                    },
                    theme,
                ))
                .into_any_element()
        } else {
            let owner = cx.weak_entity();
            let colors = *theme;
            let keys = rows
                .iter()
                .map(|tree| SharedString::from(tree.path.clone()))
                .collect();
            PickerList::new(
                "working-copies-list",
                keys,
                Some(active),
                px(50.),
                move |index, _, cx| {
                    owner
                        .update(cx, |picker, cx| {
                            picker.row(index, &rows[index], index == active, &colors, cx)
                        })
                        .unwrap_or_else(|_| div().into_any_element())
                },
            )
            .into_any_element()
        };
        let create = Self::footer_button(
            "working-copy-create",
            HugeIcon::Plus,
            "Create worktree…",
            !self.pending,
            theme,
        )
        .when(!self.pending, |row| {
            row.on_click(cx.listener(|picker, _, window, cx| picker.start_create(window, cx)))
        });
        let branch = Self::footer_button(
            "working-copy-branch",
            HugeIcon::GitBranch,
            "Switch branch in this working copy…",
            !self.removed && !self.pending,
            theme,
        )
        .when(!self.removed && !self.pending, |row| {
            row.on_click(cx.listener(|picker, _, window, cx| picker.switch_branch(window, cx)))
        });
        let manage = self.manage.then(|| {
            Self::footer_button(
                "working-copy-manage",
                HugeIcon::Settings,
                "Manage worktrees…",
                !self.pending,
                theme,
            )
            .when(!self.pending, |row| {
                row.on_click(cx.listener(|picker, _, _, cx| picker.manage(cx)))
            })
        });
        let footer = picker_footer(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(create)
                .child(branch)
                .children(manage),
            theme,
        );
        let dismiss = cx.weak_entity();
        minicode_ui::menu::picker::picker_popover(
            "working-copies",
            Anchor::Slot(self.anchor.clone()),
        )
        .options(PopoverOptions {
            side: Side::Top,
            align: Align::Start,
            width: Some(px(MENU_WIDTH)),
            max_height: Some(px(MENU_MAX)),
            ..Default::default()
        })
        .on_dismiss(move |_, _, cx| {
            let _ = dismiss.update(cx, |picker, cx| picker.dismiss(cx));
        })
        .child(
            div()
                .debug_selector(|| "working-copies".to_owned())
                .flex()
                .flex_col()
                .min_h_0()
                .size_full()
                .overflow_hidden()
                .capture_key_down(
                    cx.listener(|picker, event: &KeyDownEvent, _, cx| picker.arrow(event, cx)),
                )
                .child(picker_search_over(
                    working_copy_rows(self.data.as_ref(), "").len(),
                    self.query.clone(),
                    theme,
                    cx,
                ))
                .children(notice.map(|notice| picker_panel().child(picker_empty(notice, theme))))
                .child(list)
                .children(
                    self.pick_error
                        .clone()
                        .or(self.load_error.clone())
                        .map(|error| {
                            picker_panel()
                                .child(picker_empty(error, theme).text_color(theme.failed))
                        }),
                )
                .child(footer),
        )
    }
}

use super::*;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::menu::picker::PickerRowState;
use minicode_ui::menu::picker::{
    PickerList, picker_check, picker_empty, picker_footer, picker_label, picker_line,
    picker_line_row, picker_mark, picker_popover, picker_search_over,
};

impl BranchPicker {
    fn render_branch_row(
        &self,
        index: usize,
        row: BranchRow,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = match &row.remote {
            Some(remote) => format!("{} {remote}", row.name),
            None => row.name.clone(),
        };
        let named = match &row.worktree {
            Some(worktree) => format!("{label} {worktree}"),
            None => label.clone(),
        };
        let selector = format!("branch-row-{index}");
        let (icon_id, title_id, check_id) = (
            format!("{selector}-icon"),
            format!("{selector}-title"),
            format!("{selector}-check"),
        );
        let picked = row.clone();
        picker_line_row(
            SharedString::from(selector.clone()),
            gpui::Role::Button,
            named,
            self.activity.lit(index == self.active).disabled(self.busy),
            theme,
        )
        .child(
            picker_mark(Icon::new(HugeIcon::GitBranch, px(16.), theme.text_tertiary))
                .debug_selector(move || icon_id.clone()),
        )
        .child(
            match row.worktree {
                Some(_) => div()
                    .flex_none()
                    .max_w(gpui::relative(0.7))
                    .min_w_0()
                    .truncate()
                    .child(label),
                None => picker_label(label),
            }
            .debug_selector(move || title_id.clone()),
        )
        .children(row.worktree.clone().map(|worktree| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.text_tertiary)
                .child(worktree)
        }))
        .child(picker_check(row.current, theme).debug_selector(move || check_id.clone()))
        .debug_selector(move || selector.clone())
        .aria_selected(row.current)
        .when(self.busy, |row| row.opacity(LOADING_ALPHA).cursor_default())
        .on_hover(cx.listener(move |picker, hovered: &bool, _, cx| {
            if *hovered && (picker.activity.pointer() || picker.active != index) {
                picker.active = index;
                cx.notify();
            }
        }))
        .when(!self.busy, |row| {
            row.reachable(minicode_outline(theme)).on_click(
                cx.listener(move |picker, _, _, cx| picker.pick_branch(picked.clone(), cx)),
            )
        })
        .into_any_element()
    }

    pub(super) fn popover(&self, theme: &Theme, cx: &mut Context<Self>) -> Popover {
        let rows = self.rows(cx);
        let query = self.query.read(cx).text().to_owned();
        let keys = rows
            .iter()
            .map(|row| SharedString::from(format!("{}:{:?}", row.name, row.remote)))
            .collect();
        let owner = cx.weak_entity();
        let colors = *theme;
        let list = if rows.is_empty() {
            minicode_ui::menu::picker::picker_panel()
                .flex_1()
                .min_h_0()
                .child(picker_empty(
                    if query.trim().is_empty() {
                        "No branches"
                    } else {
                        "No matching branches"
                    },
                    theme,
                ))
                .into_any_element()
        } else {
            PickerList::new(
                "branch-picker-list",
                keys,
                Some(self.active),
                px(30.),
                move |index, _, cx| {
                    owner
                        .update(cx, |picker, cx| {
                            picker.render_branch_row(index, rows[index].clone(), &colors, cx)
                        })
                        .unwrap_or_else(|_| div().into_any_element())
                },
            )
            .named(gpui::Role::ListBox, "Branches")
            .into_any_element()
        };
        let error = self.error.clone().map(|error| {
            minicode_ui::menu::picker::picker_panel()
                .child(picker_empty(error, theme).text_color(theme.failed))
        });
        let create = create_row(self.branches.as_ref(), &query).map(|name| {
            let label = create_label(&name);
            picker_footer(
                picker_line(
                    "branch-picker-create",
                    gpui::Role::Button,
                    Icon::new(HugeIcon::Plus, px(16.), theme.text_tertiary),
                    label,
                    false,
                    PickerRowState::Idle.disabled(self.busy),
                    theme,
                )
                .debug_selector(|| "branch-picker-create".to_owned())
                .when(self.busy, |row| row.opacity(LOADING_ALPHA).cursor_default())
                .when(!self.busy, |row| {
                    row.reachable(minicode_outline(theme)).on_click(cx.listener(
                        move |picker, _, window, cx| picker.pick_create(name.clone(), window, cx),
                    ))
                }),
                theme,
            )
        });
        let dismiss = cx.weak_entity();
        picker_popover("branch-picker-popover", Anchor::Slot(self.anchor.clone()))
            .inline(self.inline)
            .options(PopoverOptions {
                side: self.side,
                align: Align::Start,
                width: Some(px(MENU_WIDTH)),
                min_height: Some(px(MENU_MIN)),
                max_height: Some(px(MENU_MAX)),
                ..PopoverOptions::default()
            })
            .on_dismiss(move |reason, _, cx| {
                let escape = matches!(reason, minicode_ui::popover::Dismiss::Escape);
                let _gone = dismiss.update(cx, |picker, cx| picker.dismiss(escape, cx));
            })
            .child(
                div()
                    .debug_selector(|| "branch-picker-popover".to_owned())
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .size_full()
                    .overflow_hidden()
                    .capture_key_down(cx.listener(|picker, event: &KeyDownEvent, window, cx| {
                        picker.arrow(event, window, cx)
                    }))
                    .child(picker_search_over(
                        branch_rows(self.branches.as_ref(), self.branch.as_deref(), "").len(),
                        self.query.clone(),
                        theme,
                        cx,
                    ))
                    .child(list)
                    .children(error)
                    .children(create),
            )
    }
}

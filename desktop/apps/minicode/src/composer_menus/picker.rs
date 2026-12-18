use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, Role, ScrollHandle,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::theme::theme;

use super::ComposerMenus;
use super::view::list_height;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerSource {
    Skills,
    Files,
    Automations,
}

impl PickerSource {
    fn row_selector(self) -> &'static str {
        match self {
            PickerSource::Skills => "skill-row",
            PickerSource::Files => "mention-row",
            PickerSource::Automations => "automation-row",
        }
    }

    fn list_id(self) -> &'static str {
        match self {
            PickerSource::Skills => "skill-list",
            PickerSource::Files => "mention-list",
            PickerSource::Automations => "automation-list",
        }
    }
}

#[derive(Default)]
pub(super) struct PickerList {
    pub(super) active: usize,
    pub(super) scroll: ScrollHandle,
}

impl PickerList {
    pub(super) fn reset(&mut self) {
        self.active = 0;
    }

    pub(super) fn clamp(&mut self, count: usize) {
        self.active = self.active.min(count.saturating_sub(1));
    }

    pub(super) fn step(&mut self, count: usize, forward: bool) {
        if count == 0 {
            return;
        }
        self.active = if forward {
            (self.active + 1) % count
        } else {
            (self.active + count - 1) % count
        };
        self.scroll.scroll_to_item(self.active);
    }
}

impl ComposerMenus {
    pub(super) fn picker_row(
        &self,
        source: PickerSource,
        index: usize,
        name: String,
        content: Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = *theme(cx);
        let prefix = source.row_selector();
        content
            .id((prefix, index))
            .debug_selector(move || format!("{prefix}-{index}"))
            .named(Role::ListBoxOption, name)
            .w_full()
            .px(px(8.))
            .rounded(RADIUS_DESKTOP.sm)
            .text_color(look.text)
            .when(index == self.list.active, |row| row.bg(look.fill_selected))
            .on_hover(cx.listener(move |menus, hovered: &bool, _, cx| {
                if *hovered && menus.list.active != index {
                    menus.list.active = index;
                    cx.notify();
                }
            }))
            .cursor_pointer()
            .on_click(cx.listener(move |menus, _, window, cx| {
                menus.pick_at(source, index, cx);
                if let Some(focus) = menus.take_focus() {
                    window.focus(&focus, cx);
                }
            }))
            .into_any_element()
    }

    pub(super) fn picker_list(
        &self,
        source: PickerSource,
        label: &'static str,
        rows: Vec<AnyElement>,
        window: &Window,
    ) -> AnyElement {
        div()
            .id(source.list_id())
            .named(Role::ListBox, label)
            .relative()
            .max_h(list_height(window))
            .overflow_y_scroll()
            .track_scroll(&self.list.scroll)
            .px(px(4.))
            .py(px(4.))
            .children(rows)
            .into_any_element()
    }
}

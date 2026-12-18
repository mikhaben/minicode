use super::{PickerRowState, picker_panel, picker_row};
use crate::a11y::Named;
use crate::icon::{HugeIcon, Icon};
use crate::popover::{Anchor, Popover};
use crate::type_scale::{PX_13, TypeScaled};
use gpui::Focusable;
use gpui::{
    Div, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    Stateful, StatefulInteractiveElement, Styled, div, px,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};

pub fn picker_popover(id: impl Into<ElementId>, anchor: Anchor) -> Popover {
    Popover::new(id, anchor)
}

pub fn picker_line_row(
    id: impl Into<ElementId>,
    role: Role,
    label: impl Into<SharedString>,
    state: PickerRowState,
    theme: &Theme,
) -> Stateful<Div> {
    picker_row(id, role, label, state, theme)
        .items_center()
        .py(px(6.))
        .text_step(PX_13)
        .font_weight(FontWeight::NORMAL)
        .line_height(px(18.))
}

pub fn picker_mark(mark: impl IntoElement) -> Div {
    div()
        .size(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(mark)
}

pub fn picker_label(label: impl Into<SharedString>) -> Div {
    div().flex_1().min_w_0().truncate().child(label.into())
}

pub fn picker_check(checked: bool, theme: &Theme) -> Div {
    div()
        .relative()
        .size(px(14.))
        .flex_none()
        .children(checked.then(|| Icon::new(HugeIcon::Check, px(14.), theme.text_tertiary)))
}

pub fn picker_line(
    id: impl Into<ElementId>,
    role: Role,
    mark: impl IntoElement,
    label: impl Into<SharedString>,
    checked: bool,
    state: PickerRowState,
    theme: &Theme,
) -> Stateful<Div> {
    let id = id.into();
    let label = label.into();
    let icon_id = format!("{id}-icon");
    let title_id = format!("{id}-title");
    let check_id = format!("{id}-check");
    picker_line_row(id, role, label.clone(), state, theme)
        .child(picker_mark(mark).debug_selector(move || icon_id.clone()))
        .child(picker_label(label).debug_selector(move || title_id.clone()))
        .child(picker_check(checked, theme).debug_selector(move || check_id.clone()))
}

pub fn picker_separator(theme: &Theme) -> Div {
    div()
        .h(px(1.))
        .w_full()
        .flex_none()
        .bg(theme.stroke_separator)
}

pub fn picker_search(field: gpui::Entity<crate::field::Field>, theme: &Theme) -> Div {
    let look = crate::InputLook {
        height: Some(px(18.)),
        border: None,
        focus_border: None,
        padding_left: px(0.),
        padding_right: px(0.),
        text_size: PX_13,
        ..crate::InputLook::minicode(theme)
    };
    div()
        .debug_selector(|| "picker-search".to_owned())
        .flex_none()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .p(px(8.))
                .text_step(PX_13)
                .line_height(px(18.))
                .child(
                    picker_mark(Icon::new(HugeIcon::Search, px(16.), theme.text_tertiary))
                        .debug_selector(|| "picker-search-icon".to_owned()),
                )
                .child(
                    div()
                        .debug_selector(|| "picker-search-field".to_owned())
                        .flex_1()
                        .min_w_0()
                        .child(crate::TextInput::new("picker-search-input", field, look)),
                ),
        )
        .child(picker_separator(theme).debug_selector(|| "picker-search-divider".to_owned()))
}

pub const SEARCH_ABOVE: usize = 15;

pub fn picker_search_over(
    items: usize,
    field: gpui::Entity<crate::field::Field>,
    theme: &Theme,
    cx: &gpui::App,
) -> Div {
    picker_search_or_focus(items > SEARCH_ABOVE, field, theme, cx)
}

pub fn picker_search_or_focus(
    search: bool,
    field: gpui::Entity<crate::field::Field>,
    theme: &Theme,
    cx: &gpui::App,
) -> Div {
    if search {
        picker_search(field, theme)
    } else {
        let submit = field.clone();
        div()
            .debug_selector(|| "picker-search-hidden".to_owned())
            .key_context(crate::field::KEY_CONTEXT)
            .track_focus(&field.focus_handle(cx))
            .on_action(move |_: &crate::field::Submit, _, cx| {
                submit.update(cx, |_, cx| cx.emit(crate::field::FieldEvent::Submit));
            })
    }
}

pub fn picker_footer(row: impl IntoElement, theme: &Theme) -> Div {
    div()
        .debug_selector(|| "picker-footer".to_owned())
        .flex_none()
        .flex()
        .flex_col()
        .child(picker_separator(theme))
        .child(picker_panel().child(row))
}

pub fn picker_empty(label: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .px(px(8.))
        .py(px(6.))
        .text_step(PX_13)
        .font_weight(FontWeight::NORMAL)
        .line_height(px(18.))
        .text_color(theme.text_tertiary)
        .child(label.into())
}

pub fn picker_ring(picked: bool, theme: &Theme) -> Option<Div> {
    picked.then(|| {
        div()
            .absolute()
            .inset_0()
            .rounded(RADIUS_DESKTOP.md)
            .border_1()
            .border_color(theme.stroke_control)
    })
}

pub fn picker_grid() -> Div {
    div().flex().flex_wrap().gap(px(2.))
}

pub fn picker_glyph(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    picked: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let hover = theme.fill_subtle;
    div()
        .id(id)
        .named(Role::Button, label)
        .aria_selected(picked)
        .relative()
        .size(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(RADIUS_DESKTOP.md)
        .cursor_pointer()
        .hover(move |button| button.bg(hover))
        .children(picker_ring(picked, theme))
}

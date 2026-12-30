use gpui::{
    Div, ElementId, FontWeight, Hsla, InteractiveElement, ParentElement, Pixels, Role,
    SharedString, Stateful, Styled, div, prelude::FluentBuilder, px,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};

use crate::a11y::Named;
use crate::icon::{Glyph, HugeIcon, Icon};
use crate::type_scale::{PX_10, PX_11, PX_13, TypeScaled};

mod activity;
mod parts;
mod virtual_list;
pub use activity::{PickerActivity, PickerRowState};
pub use parts::*;
pub use virtual_list::{PICKER_ROW_GAP, PickerList};

pub const MENU_INSET: Pixels = px(4.);
pub const CARD_INSET: Pixels = px(8.);

pub fn picker_panel() -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .min_w_0()
        .p(MENU_INSET)
        .gap(px(2.))
}

pub fn picker_card() -> Div {
    div().relative().flex().flex_col().min_w_0().p(CARD_INSET)
}

pub fn picker_header(label: impl Into<SharedString>, theme: &Theme) -> Div {
    let label: SharedString = label.into();
    div()
        .debug_selector(|| "picker-header".to_owned())
        .px(px(8.))
        .pt(px(2.))
        .pb(px(4.))
        .text_step(PX_10)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_faint)
        .letter_spacing(PX_10.tracking(0.025))
        .child(label.to_uppercase())
}

pub struct PickerOption {
    pub icon: Glyph,
    pub icon_ink: Hsla,
    pub label: SharedString,
    pub label_ink: Hsla,
    pub detail: Option<SharedString>,
    pub checked: bool,
    pub state: PickerRowState,
}

pub fn picker_title(label: impl Into<SharedString>, ink: Hsla) -> gpui::Div {
    div()
        .text_step(PX_13)
        .line_height(px(18.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .child(label.into())
}

pub fn picker_detail(detail: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .text_step(PX_11)
        .line_height(px(16.))
        .font_weight(FontWeight::NORMAL)
        .text_color(theme.text_tertiary)
        .child(detail.into())
}

pub fn picker_row(
    id: impl Into<ElementId>,
    role: Role,
    label: impl Into<SharedString>,
    state: PickerRowState,
    theme: &Theme,
) -> Stateful<Div> {
    let hover = theme.fill_subtle;
    div()
        .id(id)
        .named(role, label)
        .flex()
        .w_full()
        .flex_none()
        .items_start()
        .gap(px(10.))
        .p(px(8.))
        .rounded(RADIUS_DESKTOP.md)
        .text_color(theme.text)
        .cursor_pointer()
        .when(state == PickerRowState::Disabled, |row| {
            row.cursor_default()
        })
        .when(state == PickerRowState::KeyboardActive, |row| {
            row.bg(theme.fill_selected)
        })
        .when(state == PickerRowState::Idle, |row| {
            row.hover(move |row| row.bg(hover))
        })
}

pub fn picker_option(
    id: impl Into<ElementId>,
    role: Role,
    option: PickerOption,
    theme: &Theme,
) -> Stateful<Div> {
    let id = id.into();
    let title_id = format!("{id}-title");
    let detail_id = format!("{id}-detail");
    let icon_id = format!("{id}-icon");
    let check_id = format!("{id}-check");
    picker_row(id, role, option.label.clone(), option.state, theme)
        .child(
            div()
                .debug_selector(move || icon_id.clone())
                .mt(px(1.))
                .flex_none()
                .size(px(16.))
                .child(Icon::new(option.icon, px(16.), option.icon_ink)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    picker_title(option.label, option.label_ink)
                        .debug_selector(move || title_id.clone()),
                )
                .when_some(option.detail, |column, detail| {
                    column.child(
                        picker_detail(detail, theme).debug_selector(move || detail_id.clone()),
                    )
                }),
        )
        .child(
            div()
                .debug_selector(move || check_id.clone())
                .mt(px(2.))
                .flex_none()
                .size(px(14.))
                .when(option.checked, |slot| {
                    slot.child(Icon::new(HugeIcon::Check, px(14.), theme.text_tertiary))
                }),
        )
}

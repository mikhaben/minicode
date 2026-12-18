use gpui::{App, Div, FontWeight, IntoElement, SharedString, Window, div, prelude::*, px};
use minicode_theme::{MOTION, RADIUS_DESKTOP, Theme};
use minicode_ui::menu::ActionMenu;
use minicode_ui::modal::{Modal, ModalFocus, Motion, Phase};
use minicode_ui::popover::{Anchor, AnchorSlot, Dismiss};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::type_scale::{PX_12, PX_14, TypeScaled};
use minicode_ui::{Button, HugeIcon, IconButton, button::IconButtonSize};

pub(super) fn provider_section(
    harness: &str,
    title: &str,
    empty: bool,
    actions: impl IntoElement,
    look: &Theme,
) -> Div {
    use crate::settings::providers::chrome;
    div()
        .relative()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(RADIUS_DESKTOP.lg)
        .border_1()
        .border_color(look.stroke_control)
        .bg(look.fill_subtle)
        .text_step(PX_12)
        .text_color(look.text)
        .child(
            chrome::header(harness, look)
                .rounded_t(RADIUS_DESKTOP.lg)
                .when(empty, |header| {
                    header.rounded_b(RADIUS_DESKTOP.lg).border_b_0()
                })
                .child(chrome::brand_logo(harness, look))
                .child(
                    div()
                        .flex_1()
                        .text_step(PX_14.em(14.5 / 14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .letter_spacing(PX_14.em(14.5 / 14.).tracking(-0.005))
                        .child(title.to_owned()),
                )
                .child(actions),
        )
}

pub(super) fn add_login(id: impl Into<gpui::ElementId>, has_menu: bool) -> Button {
    Button::secondary(id, "Add login")
        .icon(HugeIcon::Plus)
        .when(has_menu, |button| button.trailing(HugeIcon::ChevronDown))
}

pub(super) fn login_grid(window: &Window) -> Div {
    div()
        .grid()
        .grid_cols(if window.viewport_size().width >= px(904.) {
            2
        } else {
            1
        })
        .gap_3()
        .p(px(14.))
}

pub(super) fn login_tile(id: &str, look: &Theme) -> Div {
    let selector = format!("login-card-{id}");
    div()
        .debug_selector(move || selector.clone())
        .relative()
        .flex()
        .flex_col()
        .gap(px(super::details::CARD_GAP))
        .min_w_0()
        .p(px(14.))
        .rounded(RADIUS_DESKTOP.md)
        .border_1()
        .border_color(look.stroke_control)
        .bg(look.fill_subtle)
}

pub(super) fn login_tile_header(identity: Div, actions: Div) -> Div {
    div()
        .flex()
        .justify_between()
        .items_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(identity),
        )
        .child(actions)
}

pub(super) fn login_actions(
    id: &str,
    name: String,
    disabled: bool,
    working: bool,
    locate: Option<&AnchorSlot>,
    click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Div {
    div()
        .relative()
        .self_start()
        .mt(px(-4.))
        .mr(px(-4.))
        .children(locate.map(AnchorSlot::probe))
        .child(
            IconButton::new(
                SharedString::from(format!("account-actions-{id}")),
                HugeIcon::MoreHorizontal,
                px(15.),
                format!("Actions for {name}"),
            )
            .size(IconButtonSize::Large)
            .disabled(disabled)
            .loading(working)
            .on_click(click),
        )
}

pub(super) fn account_menu(
    id: &'static str,
    anchor: &AnchorSlot,
    on_close: impl Fn(Dismiss, &mut Window, &mut App) + 'static,
) -> ActionMenu {
    ActionMenu::new(
        id,
        Anchor::Slot(anchor.clone()),
        "Account actions",
        on_close,
    )
}

pub(super) fn account_dialog(
    id: &'static str,
    title: &str,
    opening: u64,
    focus: &ModalFocus,
    hide_close: bool,
    look: &Theme,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> StepDialog {
    let mut dialog_look = DialogLook::minicode(look, 0.85);
    dialog_look.width = px(420.);
    dialog_look.top = Some(DialogLook::STEP_FLOW_TOP);
    if hide_close {
        dialog_look.close = None;
    }
    StepDialog::new(
        id,
        title.to_owned(),
        Vec::new(),
        0,
        dialog_look,
        Modal {
            id: id.into(),
            scrim: look.scrim,
            ease: MOTION.ease,
            blur: None,
            motion: Motion::Lift,
            phase: Phase::Entering,
            opening,
        },
        focus,
        on_close,
    )
}

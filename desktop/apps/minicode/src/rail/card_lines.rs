use gpui::{
    AnyElement, Context, Entity, FontWeight, KeyDownEvent, Role, SharedString, Stateful, div,
    prelude::*, px, relative,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{PX_11, TypeScaled};
use minicode_ui::{Field, InputLook, TextInput};

use super::{
    AUTOMATION_MARK, AUTOMATION_SLOT, Card, FOOTER_GAP, FOOTER_ICON_GAP, FOOTER_SPACE, META_ICON,
    RENAME_PAD_X, RENAME_PAD_Y, RENAME_RING_OPACITY, TITLE_LEADING, TITLE_TEXT,
};
use crate::workspace::Workspace;

pub(super) fn rename_box(
    id: &'static str,
    field: Entity<Field>,
    theme: &Theme,
    finish: fn(&mut Workspace, bool, &mut Context<Workspace>),
    cx: &mut Context<Workspace>,
) -> Stateful<gpui::Div> {
    let ring = theme.accent.opacity(RENAME_RING_OPACITY);
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .line_height(relative(TITLE_LEADING))
        .font_weight(FontWeight::SEMIBOLD)
        .on_click(|_, _, cx| cx.stop_propagation())
        .on_key_down(cx.listener(move |workspace, event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                finish(workspace, false, cx);
            }
        }))
        .child(TextInput::new(
            SharedString::from(format!("{id}-input")),
            field,
            InputLook {
                border: Some(ring),
                focus_border: Some(ring),
                ..InputLook::minicode(theme)
                    .padded(px(RENAME_PAD_X), px(RENAME_PAD_Y))
                    .radius(RADIUS_DESKTOP.xs)
                    .fill(theme.fill_control)
                    .text(TITLE_TEXT)
            },
        ))
}

pub(super) fn card_footer(card: &Card, theme: &Theme) -> AnyElement {
    let selector = format!("session-footer-{}", card.id);
    div()
        .debug_selector(move || selector)
        .w_full()
        .mt(px(FOOTER_GAP))
        .flex()
        .items_center()
        .gap(px(FOOTER_SPACE))
        .child(match &card.branch {
            Some(branch) => div()
                .id(SharedString::from(format!("session-branch-{}", card.id)))
                .tooltip(minicode_ui::tooltip::tooltip(branch.clone()))
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(FOOTER_ICON_GAP))
                .text_step(PX_11)
                .text_color(theme.text_tertiary)
                .child(Icon::new(
                    HugeIcon::GitBranch,
                    px(META_ICON),
                    theme.text_tertiary,
                ))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(branch.clone())),
                )
                .into_any_element(),
            None => div().flex_1().min_w_0().into_any_element(),
        })
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(1.))
                .children(card.automation.then(|| {
                    div()
                        .id(SharedString::from(format!(
                            "session-automation-{}",
                            card.id
                        )))
                        .named(Role::Image, AUTOMATION_MARK)
                        .tooltip(minicode_ui::tooltip::tooltip(AUTOMATION_MARK))
                        .size(px(AUTOMATION_SLOT))
                        .mr(px(-4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(
                            minicode_ui::icon::AUTOMATION_ICON,
                            px(META_ICON),
                            theme.text_faint,
                        ))
                })),
        )
        .into_any_element()
}

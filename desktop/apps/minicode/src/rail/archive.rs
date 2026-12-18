use super::*;
use minicode_ui::a11y::Named;
use minicode_ui::focus::TracksButton;
use minicode_ui::locator::{Target, locator};
use minicode_ui::tooltip::tooltip;

pub(super) const BUTTON_SIZE: f32 = 20.;

pub(super) fn make_room(
    status: gpui::Stateful<gpui::Div>,
    revealed: bool,
) -> gpui::Stateful<gpui::Div> {
    status
        .when(revealed, |status| status.pr(px(BUTTON_SIZE)))
        .group_hover(HOVER_GROUP, |status| status.pr(px(BUTTON_SIZE)))
}

pub(super) fn focus(
    key: &RailKey,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> minicode_ui::focus::ButtonFocus {
    focus::tab_stop(
        SharedString::from(format!("{}-archive", selector(key))),
        window,
        cx,
    )
}

pub(super) fn button(
    card: &Card,
    key: &RailKey,
    focus: &minicode_ui::focus::ButtonFocus,
    revealed: bool,
    theme: &Theme,
    window: &Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let id = format!("{}-archive", selector(key));
    let verb = if card.archived {
        "Unarchive"
    } else {
        "Archive"
    };
    let label = SharedString::from(format!("{verb} {}", card.title));
    let probe = locator(cx, Target::Press, Some(id.clone().into()), label.clone());
    let row_id = card.id.clone();
    let archived = !card.archived;
    let ring = focus.is_focus_visible(window).then(|| {
        div()
            .absolute()
            .top(px(-1.))
            .right(px(-1.))
            .bottom(px(-1.))
            .left(px(-1.))
            .rounded(RADIUS_DESKTOP.sm + px(1.))
            .border_1()
            .border_color(theme.accent.opacity(0.5))
    });
    let button = div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .group("session-archive")
        .named(Role::Button, label)
        .track_button(focus)
        .relative()
        .flex_none()
        .size(px(BUTTON_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .rounded(RADIUS_DESKTOP.sm)
        .opacity(if revealed { 1. } else { 0. })
        .group_hover(HOVER_GROUP, |style| style.opacity(1.))
        .hover(|style| style.bg(theme.fill_control).text_color(theme.text))
        .tooltip(tooltip(verb))
        .child(
            Icon::new(HugeIcon::Archive, px(12.), theme.text_tertiary)
                .group_hover_color("session-archive", theme.text),
        )
        .children(ring)
        .children(probe)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |workspace, _, window, cx| {
            cx.stop_propagation();
            workspace.archive_sessions(vec![row_id.clone()], archived, window, cx);
        }));
    div()
        .absolute()
        .right(px(6.))
        .top(px(CARD_PAD_Y + CARD_BORDER))
        .h(px(TITLE_LINE))
        .flex()
        .items_center()
        .child(button)
}

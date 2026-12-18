use gpui::TestAppContext;

use super::drafts_journey::{first_side_chat, open};
use super::journey_app::{app, settled};
use crate::accessibility::staged_window;
use minibot_native::settings::appearance::SideChats;

#[gpui::test]
fn double_escape_belongs_to_the_side_column_holding_focus_beyond_its_composer(
    cx: &mut TestAppContext,
) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    app.update(cx, |app, cx| {
        let mut preferences = app.preferences.clone();
        preferences.side_chats = SideChats::Columns;
        app.set_preferences(preferences, cx);
    });
    let id = first_side_chat(&app, cx);
    let side = open(&app, &id, cx);
    let (column, main) = app.read_with(cx, |app, _| {
        (app.chats[&id].focus.clone(), app.composer.clone())
    });
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&column, cx);
    });
    settled(cx);
    cx.update(|window, cx| window.focus_next(cx));
    settled(cx);
    let (inside, itself) = cx.update(|window, cx| {
        (
            column.contains_focused(window, cx),
            column.is_focused(window),
        )
    });
    assert!(
        inside && !itself,
        "a control inside the side column holds focus"
    );
    let owner = app.update_in(cx, |app, window, cx| app.escape_owner(window, cx));
    assert_eq!(owner, Some(side), "the focused column owns Escape");
    cx.update(|window, cx| window.blur(cx));
    let owner = app.update_in(cx, |app, window, cx| app.escape_owner(window, cx));
    assert_eq!(
        owner,
        Some(main),
        "with focus in no column the main chat does"
    );
}

use super::*;
use crate::composer::test_keys::{activate, tab_to};
use minicode_ui::a11y::Tree;

#[gpui::test]
fn tab_reaches_add_files_and_its_rows_and_enter_runs_them(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    composer(&host, cx).update(cx, |composer, cx| {
        composer.follow_draft(None, "/work".into(), "claude".into(), cx)
    });
    tab_to(composer_files::ADD_FILES, cx);
    activate("enter", cx);
    assert!(cx.debug_bounds("composer-plus-menu").is_some());
    tab_to("Draft", cx);
    activate("enter", cx);
    assert!(cx.debug_bounds("composer-plus-menu").is_none());
    assert!(cx.debug_bounds(DRAFT_PILL).is_some(), "Draft mode is on");
    tab_to("Turn off Draft mode", cx);
    activate("space", cx);
    assert!(cx.debug_bounds(DRAFT_PILL).is_none(), "its pill clears it");
}

#[gpui::test]
fn escape_on_a_keyboard_opened_plus_menu_returns_focus_to_plus(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    composer(&host, cx).update(cx, |composer, cx| {
        composer.follow_draft(None, "/work".into(), "claude".into(), cx)
    });
    tab_to(composer_files::ADD_FILES, cx);
    activate("enter", cx);
    assert!(cx.debug_bounds("composer-plus-menu").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("composer-plus-menu").is_none());
    assert_eq!(
        crate::composer::test_keys::focused(cx).map(|control| control.name),
        Some(composer_files::ADD_FILES.to_owned())
    );
}

#[gpui::test]
fn tab_reaches_stop_and_space_stops_the_turn(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(&host, true, serde_json::json!({}), cx);
    tab_to(stop::STOP, cx);
    activate("space", cx);
    assert!(events(&host, cx).contains(&ComposerEvent::Stop));
}

#[gpui::test]
fn tab_reaches_cancel_edit_and_enter_cancels_it(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    composer(&host, cx).update(cx, |composer, cx| composer.set_editing(true, cx));
    tab_to(crate::transcript::CANCEL_EDIT, cx);
    activate("enter", cx);
    assert!(events(&host, cx).contains(&ComposerEvent::CancelEdit));
}

#[gpui::test]
fn tab_reaches_undo_while_a_send_is_held(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let until = SystemTimeMs::now() + 60_000;
    composer(&host, cx).update(cx, |composer, cx| composer.sent("cmd-1".into(), cx));
    follow(
        &host,
        false,
        serde_json::json!({ "sending": [
            { "id": "cmd-1", "method": "send", "text": "ship it", "until": until }
        ]}),
        cx,
    );
    tab_to(UNDO_SEND, cx);
}

#[gpui::test]
fn tab_reaches_a_chips_remove_button_and_enter_removes_its_file(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let dir = tempfile::tempdir().expect("a temporary folder");
    add_paths(&host, &[file_at(&dir, "notes.txt")], cx);
    tab_to("Remove notes.txt", cx);
    activate("enter", cx);
    assert!(composer(&host, cx).read_with(cx, |composer, _| composer.files().is_empty()));
}

#[gpui::test]
fn tab_reaches_the_model_and_access_triggers_and_enter_opens_them(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({ "model": "claude:opus-5-5" }),
        cx,
    );
    super::undo_lock::models_ready(&host, cx);
    tab_to("Access: Supervised", cx);
    activate("enter", cx);
    assert!(cx.debug_bounds(crate::access_picker::ACCESS_MENU).is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(
        crate::composer::test_keys::focused(cx).map(|control| control.name),
        Some("Access: Supervised".to_owned()),
        "Esc returns focus to the access button"
    );
    let label = cx.update(|window, _| {
        Tree::read(window)
            .expect("a reader tree")
            .controls()
            .into_iter()
            .find(|control| control.role == "Button" && control.name.contains("Opus 5.5"))
            .map(|control| control.name)
    });
    tab_to(&label.expect("the model trigger is named"), cx);
    activate("enter", cx);
    assert!(
        cx.debug_bounds(crate::composer::MODEL_CARD).is_some(),
        "Enter on the model button opens the model card"
    );
}

use gpui::{Entity, TestAppContext, VisualTestContext};
use minibot_native::routines::{RoutineLeave, Routines};
use minibot_native::settings::Page;
use minibot_native::side_chats::SideKey;

use super::super::MiniApp;
use super::super::drafts_journey::{first_side_chat, open};
use super::super::journey_app::{app, settled, wait_until};
use crate::accessibility::staged_window;
use crate::side_column::SideView;

fn routines_in_settings(app: &Entity<MiniApp>, cx: &mut VisualTestContext) -> Entity<Routines> {
    app.update(cx, |app, cx| app.open_settings(Page::Routines, cx));
    settled(cx);
    app.read_with(cx, |app, cx| {
        app.settings
            .read(cx)
            .screen
            .as_ref()
            .expect("Settings on the machine")
            .read(cx)
            .routines
            .clone()
    })
}

fn leave(routines: &Entity<Routines>, leave: RoutineLeave, cx: &mut VisualTestContext) {
    let hook = routines.read_with(cx, |routines, _| routines.leave.clone());
    let hook = hook.expect("the host gives Routines a way to leave Settings");
    cx.update(|window, cx| hook(leave, window, cx));
    settled(cx);
}

fn settings_open(app: &Entity<MiniApp>, cx: &mut VisualTestContext) -> bool {
    app.read_with(cx, |app, cx| app.settings.read(cx).is_open())
}

#[gpui::test]
fn the_routines_page_in_settings_can_open_a_run_or_mini(cx: &mut TestAppContext) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    let routines = routines_in_settings(&app, cx);
    assert!(
        routines.read_with(cx, |routines, _| routines.leave.is_some()),
        "without a way to leave, Open run and Ask Mini to fix stay hidden"
    );
}

#[gpui::test]
fn open_run_closes_settings_and_opens_the_runs_chat_at_the_routines_message(
    cx: &mut TestAppContext,
) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    let chat = first_side_chat(&app, cx);
    open(&app, &chat, cx);
    let message = app.read_with(cx, |app, cx| {
        let live = app.chats[&chat].live.read(cx);
        let home = live.home.as_ref().expect("the side chat loaded");
        home.session
            .blocks
            .last()
            .expect("a message")
            .id()
            .to_owned()
    });
    let key = SideView::Session(chat.clone()).key();
    app.update(cx, |app, cx| app.close_side(&key, cx));
    settled(cx);
    let routines = routines_in_settings(&app, cx);
    leave(
        &routines,
        RoutineLeave::OpenRun {
            session_id: chat.clone(),
            message_id: Some(message),
        },
        cx,
    );
    assert!(!settings_open(&app, cx), "Settings cannot cover the run");
    wait_until(cx, "the run's chat lands on the routine's message", |cx| {
        app.read_with(cx, |app, cx| {
            app.chats
                .get(&chat)
                .is_some_and(|opened| opened.conversation.read(cx).landed_jump())
        })
    });
    assert_eq!(
        app.read_with(cx, |app, _| app.sides.active().map(SideKey::key)),
        Some(key),
        "the run's own chat is the one shown"
    );
}

#[gpui::test]
fn ask_mini_to_fix_closes_settings_and_leaves_the_request_unsent_in_minis_composer(
    cx: &mut TestAppContext,
) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    let chat = first_side_chat(&app, cx);
    open(&app, &chat, cx);
    let home = app.read_with(cx, |app, cx| {
        app.live.read(cx).home_id().expect("home").to_owned()
    });
    let routines = routines_in_settings(&app, cx);
    const REQUEST: &str = "Please fix the routine (automation:brief)";
    leave(
        &routines,
        RoutineLeave::AskMini {
            session_id: home,
            text: REQUEST.to_owned(),
        },
        cx,
    );
    app.read_with(cx, |app, cx| {
        assert!(
            !app.settings.read(cx).is_open(),
            "Settings cannot cover Mini"
        );
        assert_eq!(app.sides.active(), None, "Mini's home chat is shown");
        assert_eq!(app.composer.read(cx).field_text(cx), REQUEST);
        assert!(
            app.live.read(cx).sending.is_none(),
            "the request waits for the owner to send it"
        );
    });
    assert!(cx.update(|window, cx| app.read(cx).composer.read(cx).field_focused(window, cx)));
}

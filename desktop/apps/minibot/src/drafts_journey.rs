use gpui::{Entity, TestAppContext, VisualTestContext};
use minicode_connection::machines::MachineId;
use serde_json::json;

use super::MiniApp;
use super::journey_app::{app, settled, wait_until};
use crate::accessibility::staged_window;
use crate::composer::Composer;
use crate::live::Outcome;
use crate::side_column::SideView;
use crate::support::mock_fault::FaultControl;
use minibot_native::side_chats::SideKey;

pub(super) fn first_side_chat(app: &Entity<MiniApp>, cx: &mut VisualTestContext) -> String {
    wait_until(cx, "the machine lists a side chat", |cx| {
        app.read_with(cx, |app, cx| {
            let home = app.live.read(cx).home_id();
            !app.side_data.read(cx).side_chats(home).is_empty()
        })
    });
    app.read_with(cx, |app, cx| {
        let home = app.live.read(cx).home_id();
        app.side_data.read(cx).side_chats(home)[0].id.clone()
    })
}

pub(super) fn open(
    app: &Entity<MiniApp>,
    id: &str,
    cx: &mut VisualTestContext,
) -> Entity<Composer> {
    let opened = id.to_owned();
    app.update_in(cx, |app, window, cx| app.open_session(opened, window, cx));
    wait_until(cx, "the side chat loads", |cx| {
        app.read_with(cx, |app, cx| {
            app.chats
                .get(id)
                .is_some_and(|chat| chat.live.read(cx).home.is_some())
        })
    });
    app.read_with(cx, |app, _| app.chats[id].composer.clone())
}

fn close(app: &Entity<MiniApp>, id: &str, cx: &mut VisualTestContext) {
    let key = SideView::Session(id.to_owned()).key();
    app.update(cx, |app, cx| app.close_side(&key, cx));
    settled(cx);
}

fn type_into(composer: &Entity<Composer>, text: &str, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.activate_window();
        composer.update(cx, |composer, cx| composer.focus_field(window, cx));
    });
    settled(cx);
    cx.simulate_input(text);
    settled(cx);
}

fn shown(composer: &Entity<Composer>, cx: &mut VisualTestContext) -> String {
    composer.read_with(cx, |composer, cx| composer.field_text(cx))
}

#[gpui::test]
fn a_side_chats_unsent_draft_survives_closing_and_reopening_it(cx: &mut TestAppContext) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    let id = first_side_chat(&app, cx);
    let composer = open(&app, &id, cx);
    type_into(&composer, "half a thought", cx);
    close(&app, &id, cx);
    let reopened = open(&app, &id, cx);
    assert_ne!(reopened, composer, "reopening mounts a new composer");
    assert_eq!(shown(&reopened, cx), "half a thought");
}

#[gpui::test]
fn a_send_pending_when_its_side_chat_closes_keeps_its_live_and_clears_the_draft_once_accepted(
    cx: &mut TestAppContext,
) {
    let Some((cx, (server, _data))) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    let id = first_side_chat(&app, cx);
    let composer = open(&app, &id, cx);
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let control = FaultControl::open(runtime.handle(), &server);
    control.send(json!({ "action": "hold", "method": "sessions.send" }));
    type_into(&composer, "on its way", cx);
    assert!(composer.update(cx, |composer, cx| composer.send(cx)));
    let live = app.read_with(cx, |app, _| app.chats[&id].live.clone());
    close(&app, &id, cx);
    let reopened = open(&app, &id, cx);
    let same = app.read_with(cx, |app, _| app.chats[&id].live == live);
    assert!(
        same,
        "the conversation holding the unsettled send comes back"
    );
    assert_eq!(
        live.read_with(cx, |live, _| live
            .sending
            .as_ref()
            .map(|sending| sending.outcome.clone())),
        Some(Outcome::Pending)
    );
    assert_eq!(shown(&reopened, cx), "on its way");
    control.send(json!({ "action": "release", "method": "sessions.send" }));
    wait_until(cx, "the held send is accepted", |cx| {
        live.read_with(cx, |live, _| live.sending.is_none())
    });
    assert_eq!(shown(&reopened, cx), "", "the accepted draft empties");
}

#[gpui::test]
fn the_home_draft_and_the_new_side_chat_draft_survive_switching_machines(cx: &mut TestAppContext) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    wait_until(cx, "the home opens", |cx| {
        app.read_with(cx, |app, cx| app.live.read(cx).home.is_some())
    });
    let home = app.read_with(cx, |app, _| app.composer.clone());
    type_into(&home, "for atlas", cx);
    let new_chat = app.read_with(cx, |app, _| app.new_chat.clone());
    new_chat.update(cx, |dialog, cx| dialog.set_text("an idea".into(), cx));
    app.update_in(cx, |app, window, cx| {
        app.choose_machine(MachineId("boreal".into()), window, cx)
    });
    settled(cx);
    let on_boreal = app.read_with(cx, |app, _| app.composer.clone());
    assert_ne!(on_boreal, home);
    assert_eq!(shown(&on_boreal, cx), "");
    assert_eq!(
        app.read_with(cx, |app, cx| app.new_chat.read(cx).text(cx)),
        "an idea"
    );
    app.update_in(cx, |app, window, cx| {
        app.choose_machine(MachineId("atlas".into()), window, cx)
    });
    wait_until(cx, "Atlas's home opens again", |cx| {
        app.read_with(cx, |app, cx| app.live.read(cx).home_id().is_some())
    });
    let back = app.read_with(cx, |app, _| app.composer.clone());
    assert_eq!(shown(&back, cx), "for atlas");
}

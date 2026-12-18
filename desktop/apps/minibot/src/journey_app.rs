use std::sync::Arc;

use gpui::{App, Entity, Global, Modifiers, TestAppContext, VisualTestContext};
use minicode_connection::link::HeldRetries;
use minicode_connection::machines::Machines;

use super::MiniApp;
use minicode_app_client::rules::machine_status::RECONNECT_GRACE_MS;

use crate::accessibility::staged_window;
use crate::live::Status;
use crate::support::mock_fault::FaultControl;

struct HeldBackoff(Arc<HeldRetries>);

impl Global for HeldBackoff {}

pub(super) fn hold_backoff(machines: &mut Machines, cx: &App) {
    if let Some(held) = cx.try_global::<HeldBackoff>() {
        machines.time_retries(held.0.clone());
    }
}

pub(super) fn app(cx: &mut VisualTestContext) -> Entity<MiniApp> {
    cx.update(|window, _| window.root::<MiniApp>())
        .flatten()
        .expect("the window's MiniApp")
}

pub(super) fn press(cx: &mut VisualTestContext, selector: &'static str) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let bounds = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(bounds.center(), Modifiers::none());
}

pub(super) fn settled(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
}

#[gpui::test]
fn j7_2_a_double_press_on_the_settings_opener_leaves_one_open_settings(cx: &mut TestAppContext) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    press(cx, "rail-settings");
    press(cx, "rail-settings");
    settled(cx);
    assert!(
        app.read_with(cx, |app, cx| app.settings.read(cx).is_open()),
        "the second press keeps Settings open"
    );
}

#[gpui::test]
fn j4_5_a_blank_side_chat_cannot_start_closing_keeps_the_draft_and_starting_clears_it(
    cx: &mut TestAppContext,
) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let dialog = app(cx).read_with(cx, |app, _| app.new_chat.clone());
    let draft =
        |cx: &mut VisualTestContext| dialog.read_with(cx, |dialog, cx| dialog.draft(cx).to_owned());
    press(cx, "rail-new-chat");
    settled(cx);
    cx.simulate_input("   ");
    cx.simulate_keystrokes("enter");
    press(cx, "new-side-chat-start");
    settled(cx);
    assert!(
        dialog.read_with(cx, |dialog, _| dialog.is_open()),
        "a blank draft starts nothing"
    );
    cx.simulate_input("A separate job");
    cx.simulate_keystrokes("escape");
    settled(cx);
    assert!(
        !dialog.read_with(cx, |dialog, _| dialog.is_open()),
        "Escape closes"
    );
    press(cx, "rail-new-chat");
    settled(cx);
    assert_eq!(draft(cx), "   A separate job", "closing kept the draft");
    press(cx, "new-side-chat-start");
    let started = std::time::Instant::now();
    while dialog.read_with(cx, |dialog, _| dialog.is_open()) {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "the side chat starts"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        settled(cx);
    }
    press(cx, "rail-new-chat");
    settled(cx);
    assert_eq!(draft(cx), "", "starting cleared the draft");
}

#[gpui::test]
fn j4_6_a_fixed_default_model_on_this_device_starts_the_new_side_chat(cx: &mut TestAppContext) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    settled(cx);
    let machine = app.read_with(cx, |app, cx| {
        app.live
            .read(cx)
            .machine()
            .map(|(_, id)| id.0)
            .expect("the home's machine")
    });
    cx.update(|_, cx| {
        cx.set_global(minibot_native::settings::DefaultModels(
            std::collections::BTreeMap::from([(
                machine,
                minibot_native::settings::DefaultModel {
                    harness: minicode_connection::minicode_protocol::HarnessId::new("codex"),
                    model: "codex:gpt-5.4".into(),
                    model_settings: Default::default(),
                },
            )]),
        ))
    });
    press(cx, "rail-new-chat");
    settled(cx);
    cx.simulate_input("Start on the fixed default");
    press(cx, "new-side-chat-start");
    let started = |cx: &mut VisualTestContext| {
        app.read_with(cx, |app, cx| {
            app.chats.values().find_map(|chat| {
                chat.live
                    .read(cx)
                    .home
                    .as_ref()
                    .map(|home| (home.session.harness, home.session.model.clone()))
            })
        })
    };
    wait_until(cx, "the side chat starts and loads", |cx| {
        started(cx).is_some()
    });
    assert_eq!(
        started(cx),
        Some((
            minicode_connection::minicode_protocol::HarnessId::new("codex"),
            "codex:gpt-5.4".to_owned()
        )),
        "the side chat runs the fixed default, not Mini's current model"
    );
}

#[gpui::test]
fn j8_1_the_model_card_stays_open_while_effort_changes_are_sent(cx: &mut TestAppContext) {
    let Some((cx, (server, _data))) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    settled(cx);
    let live = app.read_with(cx, |app, _| app.live.clone());
    let agent = cx.update(|_, cx| crate::session_agent::SessionAgent::shared(&live, cx));
    wait_until(cx, "the model options load", |cx| {
        agent.read_with(cx, |agent, _| agent.options().is_some())
    });
    let runtime = minicode_connection::runtime().expect("runtime");
    let control = FaultControl::open(runtime.handle(), &server);
    control.send(serde_json::json!({"action":"hold", "method":"sessions.configure"}));
    press(cx, crate::model_pill::PILL);
    settled(cx);
    let effort = |cx: &mut VisualTestContext| {
        agent.read_with(cx, |agent, cx| {
            agent
                .shown(cx)
                .and_then(|shown| shown.model_settings.get("effort").cloned())
        })
    };
    for (end, level) in [(false, "low"), (true, "high")] {
        let rail = cx
            .debug_bounds(minicode_ui::effort_rail::EFFORT_RAIL)
            .expect("the open card's effort rail");
        let x = if end {
            rail.right() - gpui::px(4.)
        } else {
            rail.left() + gpui::px(4.)
        };
        cx.simulate_click(gpui::point(x, rail.center().y), Modifiers::none());
        settled(cx);
        assert!(
            cx.debug_bounds("composer-model-card").is_some(),
            "the card stays open after choosing {level}"
        );
        assert_eq!(effort(cx).as_deref(), Some(level), "the pill holds {level}");
    }
    control.send(serde_json::json!({"action":"release", "method":"sessions.configure"}));
    wait_until(cx, "both changes are sent", |cx| {
        agent.read_with(cx, |agent, _| !agent.busy)
    });
    assert!(cx.debug_bounds("composer-model-card").is_some());
    assert_eq!(effort(cx).as_deref(), Some("high"), "the last choice wins");
}

fn selector(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

#[gpui::test]
fn drop_light_routes_each_file_only_to_the_targeted_side_chat(cx: &mut TestAppContext) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    wait_until(cx, "a side chat is listed", |cx| {
        app.read_with(cx, |app, cx| {
            !app.side_data
                .read(cx)
                .side_chats(app.live.read(cx).home_id())
                .is_empty()
        })
    });
    let id = app.read_with(cx, |app, cx| {
        app.side_data
            .read(cx)
            .side_chats(app.live.read(cx).home_id())[0]
            .id
            .clone()
    });
    app.update_in(cx, |app, window, cx| {
        app.preferences.side_chats = minibot_native::settings::appearance::SideChats::Columns;
        app.open_session(id.clone(), window, cx);
    });
    wait_until(cx, "the side chat is loaded", |cx| {
        app.read_with(cx, |app, cx| {
            app.chats
                .get(&id)
                .is_some_and(|chat| chat.live.read(cx).home.is_some())
        })
    });
    settled(cx);
    let side = cx
        .debug_bounds(selector(format!("session:{id}-column")))
        .expect("side chat");
    let dir = tempfile::tempdir().expect("synthetic files");
    let files = ["check-side.txt", "check-also.txt"].map(|name| {
        let file = dir.path().join(name);
        std::fs::write(&file, "synthetic").expect("write fixture");
        file
    });
    let header = gpui::point(side.center().x, side.top() + gpui::px(10.));
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position: header,
        paths: gpui::ExternalPaths(files.into_iter().collect()),
    });
    settled(cx);
    assert!(cx.debug_bounds("drop-light").is_none());
    let corner = gpui::point(side.right() - gpui::px(8.), side.bottom() - gpui::px(12.));
    cx.simulate_event(gpui::FileDropEvent::Pending { position: corner });
    settled(cx);
    let overlay = cx.debug_bounds("drop-light").expect("side chat overlay");
    assert_eq!(overlay.left(), side.left());
    assert_eq!(overlay.right(), side.right());
    assert_eq!(overlay.bottom(), side.bottom());
    cx.simulate_event(gpui::FileDropEvent::Submit { position: corner });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(340));
    settled(cx);
    assert!(cx.debug_bounds("drop-light").is_none());
    for name in ["draft-file-check-side.txt", "draft-file-check-also.txt"] {
        assert!(side.contains(&cx.debug_bounds(name).expect(name).center()));
    }

    let home_file = dir.path().join("check-home.txt");
    std::fs::write(&home_file, "synthetic").expect("write fixture");
    let home = gpui::point(side.left() - gpui::px(32.), side.center().y);
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position: corner,
        paths: gpui::ExternalPaths([home_file].into_iter().collect()),
    });
    settled(cx);
    assert_eq!(
        cx.debug_bounds("drop-light")
            .expect("side chat glow")
            .left(),
        side.left(),
    );
    cx.simulate_event(gpui::FileDropEvent::Submit { position: home });
    cx.simulate_event(gpui::FileDropEvent::Submit { position: home });
    settled(cx);
    app.read_with(cx, |app, cx| {
        let drafts = &app.drafts.read(cx).drafts;
        let names = |live: &crate::live::Live| {
            let key = crate::drafts::DraftKey {
                environment: live.environment().expect("draft environment").to_owned(),
                session: live.home_id().expect("draft session").to_owned(),
            };
            drafts
                .files(&key)
                .iter()
                .map(|file| file.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(app.live.read(cx)), ["check-home.txt"]);
        assert_eq!(
            names(app.chats[&id].live.read(cx)),
            ["check-side.txt", "check-also.txt"]
        );
    });
}

pub(super) fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let started = std::time::Instant::now();
    while !done(cx) {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "{what} within 20 seconds"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
        settled(cx);
    }
}

#[gpui::test]
fn j1_3_a_double_retry_on_a_dropped_link_dials_once_reads_connecting_and_connects_after_release(
    cx: &mut TestAppContext,
) {
    let retries = Arc::new(HeldRetries::default());
    cx.update(|cx| cx.set_global(HeldBackoff(retries.clone())));
    let Some((cx, (server, _data))) = staged_window("minibot-home", cx) else {
        return;
    };
    let live = app(cx).read_with(cx, |app, _| app.live.clone());
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let control = FaultControl::open(runtime.handle(), &server);
    control.drop_link();
    wait_until(cx, "the dropped link reconnects", |cx| {
        live.read_with(cx, |live, _| {
            matches!(live.status, Status::Reconnecting { .. })
        })
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(
            RECONNECT_GRACE_MS as u64 + 1,
        ));
    wait_until(cx, "the island offers Retry", |cx| {
        cx.debug_bounds("island-action").is_some()
    });
    let retry = cx.debug_bounds("island-action").expect("Retry");
    assert_eq!(control.refused_dials(), 0, "the held backoff dials nothing");
    cx.simulate_click(retry.center(), Modifiers::none());
    cx.simulate_click(retry.center(), Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("island-action").is_none(),
        "Retry reads Connecting at once"
    );
    let started = std::time::Instant::now();
    while control.refused_dials() == 0 {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "the press dials"
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    std::thread::sleep(std::time::Duration::from_millis(60));
    assert_eq!(control.refused_dials(), 1, "a double press dials once");
    control.release_link();
    retries.release();
    wait_until(cx, "the home reconnects", |cx| {
        live.read_with(cx, |live, _| matches!(live.status, Status::Open { .. }))
    });
}

#[gpui::test]
fn j8_4_a_narrower_window_keeps_every_side_chat_and_folds_all_but_the_newest_two(
    cx: &mut TestAppContext,
) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    app.update(cx, |app, _| {
        app.preferences.side_chats = minibot_native::settings::appearance::SideChats::Columns
    });
    wait_until(cx, "the machine lists three side chats", |cx| {
        app.read_with(cx, |app, cx| {
            let home = app.live.read(cx).home_id();
            app.side_data.read(cx).side_chats(home).len() >= 3
        })
    });
    let opened: Vec<String> = app.read_with(cx, |app, cx| {
        let home = app.live.read(cx).home_id();
        let rows = app.side_data.read(cx).side_chats(home);
        rows.iter().take(3).map(|row| row.id.clone()).collect()
    });
    for id in &opened {
        let id = id.clone();
        app.update_in(cx, |app, window, cx| app.open_session(id, window, cx));
        settled(cx);
    }
    let shown = |cx: &mut VisualTestContext| {
        cx.update(|window, _| window.refresh());
        settled(cx);
        let width = cx.update(|window, _| f32::from(window.viewport_size().width));
        opened
            .iter()
            .map(|id| {
                let strip = cx.debug_bounds(selector(format!("session:{id}-strip")));
                let column = cx.debug_bounds(selector(format!("session:{id}-column")));
                match (strip, column) {
                    (Some(_), None) => "strip",
                    (None, Some(column)) if f32::from(column.right()) <= width + 0.5 => "open",
                    (None, Some(_)) => "clipped",
                    _ => "missing",
                }
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(cx), ["strip", "open", "open"]);
    for narrow in [900., 600.] {
        cx.simulate_resize(gpui::size(gpui::px(narrow), gpui::px(900.)));
        assert_eq!(shown(cx), ["strip", "open", "open"], "at {narrow} pt");
    }
}

#[gpui::test]
fn j2_4_a_side_chat_reopened_after_the_machine_moved_on_shows_the_machines_current_copy(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{Block, SessionsSend};
    let Some((cx, (server, _data))) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    wait_until(cx, "the machine lists a side chat", |cx| {
        app.read_with(cx, |app, cx| {
            let home = app.live.read(cx).home_id();
            !app.side_data.read(cx).side_chats(home).is_empty()
        })
    });
    let id = app.read_with(cx, |app, cx| {
        let home = app.live.read(cx).home_id();
        app.side_data.read(cx).side_chats(home)[0].id.clone()
    });
    let key = minibot_native::side_chats::SideKey::key(&crate::side_column::SideView::Session(
        id.clone(),
    ));
    let opened = id.clone();
    app.update_in(cx, |app, window, cx| app.open_session(opened, window, cx));
    wait_until(cx, "the side chat loads", |cx| {
        app.read_with(cx, |app, cx| {
            app.chats
                .get(&id)
                .is_some_and(|chat| chat.live.read(cx).home.is_some())
        })
    });
    app.update(cx, |app, cx| app.close_side(&key, cx));
    settled(cx);
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let control = FaultControl::open(runtime.handle(), &server);
    const WHILE_CLOSED: &str = "Sent while the chat was closed";
    control.call::<SessionsSend>(
        serde_json::from_value(serde_json::json!({ "sessionId": id, "text": WHILE_CLOSED }))
            .expect("send params"),
    );
    let reopened = id.clone();
    app.update_in(cx, |app, window, cx| app.open_session(reopened, window, cx));
    wait_until(cx, "the reopened chat shows the machine's message", |cx| {
        app.read_with(cx, |app, cx| {
            app.chats.get(&id).is_some_and(|chat| {
                chat.live.read(cx).home.as_ref().is_some_and(|home| {
                    home.session.blocks.iter().any(
                        |block| matches!(&**block, Block::User(user) if user.text == WHILE_CLOSED),
                    )
                })
            })
        })
    });
}

#[gpui::test]
fn a_side_chats_sub_agents_panel_replaces_the_home_panel_and_toggles_closed(
    cx: &mut TestAppContext,
) {
    let Some((cx, _kept)) = staged_window("minibot-home", cx) else {
        return;
    };
    let app = app(cx);
    wait_until(cx, "the machine lists a side chat", |cx| {
        app.read_with(cx, |app, cx| {
            let home = app.live.read(cx).home_id();
            !app.side_data.read(cx).side_chats(home).is_empty()
        })
    });
    let id = app.read_with(cx, |app, cx| {
        let home = app.live.read(cx).home_id();
        app.side_data.read(cx).side_chats(home)[0].id.clone()
    });
    let opened = id.clone();
    app.update_in(cx, |app, window, cx| app.open_session(opened, window, cx));
    settled(cx);
    let (home, side) = app.read_with(cx, |app, _| {
        (app.subagents.clone(), app.chats[&id].subagents.clone())
    });
    home.update(cx, |subagents, cx| subagents.toggle(cx));
    settled(cx);
    side.update(cx, |subagents, cx| subagents.toggle(cx));
    settled(cx);
    app.read_with(cx, |app, cx| {
        assert!(
            !home.read(cx).is_open(),
            "the side chat's panel replaces the home's"
        );
        assert_eq!(app.open_subagents(cx), Some(side.clone()));
    });
    side.update(cx, |subagents, cx| subagents.toggle(cx));
    settled(cx);
    app.read_with(cx, |app, cx| assert_eq!(app.open_subagents(cx), None));
}

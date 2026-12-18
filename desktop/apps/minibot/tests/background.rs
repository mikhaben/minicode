use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use minibot_native::background::{BackgroundStops, StopAnswer, StopCall};
use minicode_connection::minicode_protocol::sessions::HostSession;
use minicode_minibot_logic::rules::background_stops::CommandKind;
use minicode_theme::MiniMode;
use serde_json::json;

fn home() -> HostSession {
    serde_json::from_value(json!({
        "projectId": "p", "app": "minibot", "revision": 1, "createdAt": 0, "updatedAt": 0, "status": "idle",
        "session": { "id": "root", "title": "Mini", "cwd": "/synthetic", "harness": "claude",
            "model": "claude:opus", "modelSettings": {}, "runtimeMode": "supervised", "blocks": [],
            "backgroundTasks": ["pnpm dev"] }
    }))
    .expect("a synthetic home session")
}

fn screen(
    cx: &mut TestAppContext,
) -> (
    Entity<BackgroundStops>,
    Rc<RefCell<Vec<StopCall>>>,
    &mut VisualTestContext,
) {
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Night)));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    let (stops, cx) = cx.add_window_view(|_, _| {
        let mut stops = BackgroundStops::new("root", true);
        stops.session(Some(&home()));
        stops.projects(vec!["p".into()]);
        stops.agents(Vec::new());
        stops.active(Vec::new());
        stops
    });
    cx.update(|_, cx| {
        cx.subscribe(&stops, move |_, call: &StopCall, _| {
            seen.borrow_mut().push(call.clone())
        })
        .detach()
    });
    cx.run_until_parked();
    (stops, calls, cx)
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    cx.run_until_parked();
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn command(stops: &Entity<BackgroundStops>, cx: &mut VisualTestContext) -> Option<CommandKind> {
    cx.update(|_, cx| stops.read(cx).state().command)
}

fn command_id(stops: &Entity<BackgroundStops>, cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| stops.read(cx).command_id())
        .expect("a stop was sent")
}

#[gpui::test]
fn stop_sends_one_stop_and_shows_stopping_until_the_result(cx: &mut TestAppContext) {
    let (stops, calls, cx) = screen(cx);
    cx.update(|_, cx| stops.update(cx, |stops, cx| stops.ask(cx)));
    click(cx, "stop-all");
    click(cx, "stop-all");
    let sent = calls
        .borrow()
        .iter()
        .filter(|call| matches!(call, StopCall::Send(_)))
        .count();
    assert_eq!(sent, 1, "a second press while stopping sends nothing");
    assert_eq!(command(&stops, cx), Some(CommandKind::Pending));
    assert!(
        cx.update(|_, cx| stops.read(cx).asking()),
        "the dialog shows Stopping…"
    );
    assert!(cx.debug_bounds("background-stop-status").is_some());
    let id = command_id(&stops, cx);
    cx.update(|_, cx| stops.update(cx, |stops, cx| stops.answer(&id, StopAnswer::Accepted, cx)));
    cx.run_until_parked();
    assert_eq!(command(&stops, cx), Some(CommandKind::Accepted));
    assert!(!cx.update(|_, cx| stops.read(cx).asking()));
    assert!(cx.debug_bounds("background-stop-status").is_none());
}

#[gpui::test]
fn a_timed_out_stop_offers_retry_and_never_shows_stopped_twice(cx: &mut TestAppContext) {
    let (stops, calls, cx) = screen(cx);
    cx.update(|_, cx| stops.update(cx, |stops, cx| stops.ask(cx)));
    click(cx, "stop-all");
    let id = command_id(&stops, cx);
    cx.update(|_, cx| {
        stops.update(cx, |stops, cx| {
            stops.answer(
                &id,
                StopAnswer::Uncertain {
                    link_command_id: "link-1".into(),
                },
                cx,
            )
        })
    });
    cx.run_until_parked();
    assert_eq!(command(&stops, cx), Some(CommandKind::Uncertain));
    click(cx, "retry-stop");
    assert_eq!(
        calls.borrow().last(),
        Some(&StopCall::Retry {
            command_id: "link-1".into()
        })
    );
    assert_eq!(command(&stops, cx), Some(CommandKind::Pending));
    let stopped = Rc::new(Cell::new(0));
    let counted = stopped.clone();
    cx.update(|_, cx| {
        cx.observe(&stops, move |stops, cx| {
            if stops.read(cx).state().command == Some(CommandKind::Accepted) {
                counted.set(counted.get() + 1);
            }
        })
        .detach()
    });
    for _ in 0..2 {
        cx.update(|_, cx| {
            stops.update(cx, |stops, cx| stops.answer(&id, StopAnswer::Accepted, cx))
        });
        cx.run_until_parked();
    }
    assert_eq!(command(&stops, cx), Some(CommandKind::Accepted));
    assert_eq!(stopped.get(), 1, "the late answer publishes nothing");
    assert!(cx.debug_bounds("retry-stop").is_none());
}

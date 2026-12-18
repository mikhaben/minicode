#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext, Entity, Focusable, IntoElement, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, div, px,
};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::sessions::{HostSession, RuntimeMode};
use minicode_native::access_picker::{ACCESS_MENU, ACCESS_NOTE, ACCESS_PICKER};
use minicode_native::composer::Composer;
use minicode_native::machine::Machine;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use serde_json::Value;

struct Host {
    composer: Entity<Composer>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(div().w(px(640.)).child(self.composer.clone()))
    }
}

struct Served {
    _server: support::MockServer,
    sent: Arc<support::flow::Sent>,
    _runtime: tokio::runtime::Runtime,
}

impl Served {
    fn frames(&self, method: &str) -> Vec<Value> {
        self.sent
            .frames
            .lock()
            .expect("sent frames")
            .iter()
            .filter_map(|frame| serde_json::from_str::<Value>(frame).ok())
            .filter(|frame| frame["method"] == method)
            .collect()
    }
}

fn session(status: &str) -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "project-minicode", "app": "minicode", "revision": 1, "status": status,
        "createdAt": 0, "updatedAt": 0,
        "session": {
            "id": "session-rich", "harness": "claude", "model": "claude:opus-5-5",
            "modelSettings": {}, "runtimeMode": "supervised", "title": "S",
            "cwd": "/Users/demo/code/minicode", "blocks": []
        }
    }))
    .expect("a session in the demo project")
}

fn until(
    cx: &mut VisualTestContext,
    label: &str,
    mut probe: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let started = Instant::now();
    while !probe(cx) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{label} did not happen"
        );
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
}

fn mount(cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext, Served) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        minicode_ui::field::bind_keys(cx);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let (options, sent) = support::flow::observed(support::options());
    let machine = cx.update(|cx| {
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
        Machine::local(machines, source, cx)
    });
    let followed = session("idle");
    let (host, cx) = cx.add_window_view(|_, cx| {
        let composer = cx.new(|cx| {
            let mut composer = Composer::new(None, false, machine, cx);
            composer.follow_session(&followed, cx);
            composer
        });
        Host { composer }
    });
    host.update_in(cx, |host, window, cx| {
        window.focus(&host.composer.focus_handle(cx), cx);
    });
    cx.run_until_parked();
    let served = Served {
        _server: server,
        sent,
        _runtime: runtime,
    };
    (host, cx, served)
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    until(cx, &format!("{selector} is drawn"), |cx| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.debug_bounds(selector).is_some()
    });
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn picking_full_access_from_the_keyboard_configures_the_session_and_remembers_the_pick(
    cx: &mut TestAppContext,
) {
    let (host, cx, served) = mount(cx);
    let composer = host.read_with(cx, |host, _| host.composer.clone());
    click(cx, ACCESS_PICKER);
    assert!(
        cx.debug_bounds(ACCESS_MENU).is_some(),
        "the trigger opens the access list"
    );
    assert!(
        cx.debug_bounds(ACCESS_NOTE).is_none(),
        "an idle session needs no next-turn note"
    );
    cx.simulate_keystrokes("down down down enter");
    assert!(
        cx.debug_bounds(ACCESS_MENU).is_none(),
        "a pick closes the list"
    );
    until(cx, "the session is configured", |_| {
        !served.frames("sessions.configure").is_empty()
    });
    let configure = &served.frames("sessions.configure")[0]["params"];
    assert_eq!(configure["runtimeMode"], "full-access");
    assert_eq!(
        configure["model"], "claude:opus-5-5",
        "the model stays as it was"
    );
    assert_eq!(configure["harness"], "claude");
    until(cx, "the pick is remembered", |_| {
        served
            .frames("settings.set")
            .iter()
            .any(|frame| frame["params"]["value"]["runtimeMode"] == "full-access")
    });
    let field = composer.read_with(cx, |composer, cx| composer.focus_handle(cx));
    assert!(
        cx.update(|window, cx| field.contains_focused(window, cx)),
        "focus returns to the prompt"
    );
}

#[gpui::test]
fn a_running_turn_says_access_changes_wait_for_the_next_turn(cx: &mut TestAppContext) {
    let (host, cx, _served) = mount(cx);
    let composer = host.read_with(cx, |host, _| host.composer.clone());
    let running = session("running");
    composer.update(cx, |composer, cx| composer.follow_session(&running, cx));
    click(cx, ACCESS_PICKER);
    assert!(cx.debug_bounds(ACCESS_NOTE).is_some());
    cx.simulate_keystrokes("escape");
    assert!(
        cx.debug_bounds(ACCESS_MENU).is_none(),
        "escape closes the list first"
    );
    let value = composer.read_with(cx, |composer, cx| {
        composer
            .access_picker()
            .map(|picker| picker.read(cx).value())
    });
    assert_eq!(value, Some(RuntimeMode::Supervised), "escape picks nothing");
}

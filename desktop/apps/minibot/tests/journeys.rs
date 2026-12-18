#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::sync::Arc;

use futures::StreamExt;
use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
use minibot_native::machines::{MachinesPage, Panel};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::AppId;
use minicode_theme::MiniMode;

const PHONE: &str = "synthetic-mini-phone";
const LAPTOP: &str = "synthetic-minicode-mac";

struct Screen<'a> {
    runtime: tokio::runtime::Runtime,
    _server: support::MockServer,
    sent: Arc<support::flow::Sent>,
    cx: &'a mut VisualTestContext,
    page: Entity<MachinesPage>,
}

fn screen(cx: &mut TestAppContext) -> Screen<'_> {
    cx.executor().allow_parking();
    let tokens = minicode_theme::minibot_tokens(MiniMode::Night);
    cx.update(|cx| {
        cx.set_global(minicode_ui::FieldColors {
            placeholder: tokens.ink3,
            selection: tokens.accent,
            caret: tokens.ink,
        });
        cx.set_global(tokens);
    });
    let runtime = minicode_connection::runtime().expect("connection runtime");
    let server = support::serve_minibot("home");
    let (options, sent) = support::flow::observed(support::options());
    let machines = cx.new(|_| {
        Machines::new(
            runtime.handle().clone(),
            minicode_connection::minicode_client::ClientOptions {
                app: Some(AppId::new("minibot")),
                ..options
            },
        )
    });
    machines.update(cx, |machines, cx| {
        machines.connect_url(atlas(), &server.url, &server.ticket, cx)
    });
    let (page, cx) = cx.add_window_view(move |_, cx| MachinesPage::connected(machines, cx));
    cx.simulate_resize(gpui::size(gpui::px(1920.), gpui::px(1600.)));
    Screen {
        runtime,
        _server: server,
        sent,
        cx,
        page,
    }
}

fn atlas() -> MachineId {
    MachineId("atlas".into())
}

fn every_read_answered(panel: &Panel) -> bool {
    panel.stats.is_some()
        && panel.description.is_some()
        && panel.backend.is_some()
        && panel.release.is_some()
        && panel.devices.is_some()
}

fn until_panel(screen: &mut Screen, ready: impl Fn(&Panel) -> bool) {
    let page = screen.page.clone();
    let mut changed = screen.cx.notifications(&page);
    let cx = &mut *screen.cx;
    cx.foreground_executor().clone().block_test(async {
        loop {
            if page.read_with(cx, |page, _| page.panels.get(&atlas()).is_some_and(&ready)) {
                return;
            }
            changed
                .next()
                .await
                .expect("the machines page stays mounted");
        }
    });
}

fn until_still(screen: &mut Screen) {
    until_panel(screen, |panel| every_read_answered(panel) && !panel.busy);
}

fn drawn(cx: &mut VisualTestContext, selector: &str) -> Option<gpui::Bounds<gpui::Pixels>> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector.to_owned().leak())
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    let bounds = drawn(cx, selector).unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn revokes(sent: &support::flow::Sent) -> Vec<serde_json::Value> {
    sent.frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
        .filter(|frame| frame["t"] == "req" && frame["method"] == "auth.devices.revoke")
        .collect()
}

fn until_revoke_sent(screen: &mut Screen, device: &str) {
    let sent = screen.sent.clone();
    let needle = format!("\"deviceId\":\"{device}\"");
    let waiting = screen
        .runtime
        .spawn(async move { support::flow::until_sent(&sent, &needle).await });
    screen
        .cx
        .foreground_executor()
        .block_test(waiting)
        .expect("the revoke observation completes");
}

fn ask_to_revoke(screen: &mut Screen, device: &str, revoked: &[&str]) {
    until_still(screen);
    click(screen.cx, &format!("revoke-device-{device}"));
    assert!(
        drawn(screen.cx, "confirm-machine").is_some(),
        "revoking asks first"
    );
    assert_eq!(
        revokes(&screen.sent).len(),
        revoked.len(),
        "asking sends nothing"
    );
}

#[gpui::test]
fn cancel_and_the_backdrop_close_the_revoke_question_without_revoking(cx: &mut TestAppContext) {
    let mut screen = screen(cx);
    for dismiss in ["Cancel", "backdrop"] {
        ask_to_revoke(&mut screen, PHONE, &[]);
        match dismiss {
            "Cancel" => click(screen.cx, "cancel-confirm"),
            _ => {
                screen
                    .cx
                    .simulate_click(gpui::point(gpui::px(4.), gpui::px(4.)), Modifiers::none());
                screen.cx.run_until_parked();
            }
        }
        assert!(
            drawn(screen.cx, "confirm-machine").is_none(),
            "{dismiss} closes the question"
        );
        assert!(
            drawn(screen.cx, &format!("device-{PHONE}")).is_some(),
            "{dismiss} keeps the device"
        );
    }
    assert_eq!(revokes(&screen.sent), Vec::<serde_json::Value>::new());
}

#[gpui::test]
fn revoking_each_device_asks_first_and_sends_one_revoke_for_it(cx: &mut TestAppContext) {
    let mut screen = screen(cx);
    let mut revoked = Vec::new();
    for device in [PHONE, LAPTOP] {
        ask_to_revoke(&mut screen, device, &revoked);
        click(screen.cx, "confirm-machine");
        until_revoke_sent(&mut screen, device);
        let sent = revokes(&screen.sent);
        assert_eq!(sent.len(), revoked.len() + 1);
        assert_eq!(sent[revoked.len()]["params"]["deviceId"], device);
        assert!(drawn(screen.cx, "confirm-machine").is_none());
        revoked.push(device);
    }
}

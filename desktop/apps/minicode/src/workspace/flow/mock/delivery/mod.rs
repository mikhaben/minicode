use gpui::{Focusable, Modifiers};
use serde_json::Value;

use super::*;
use crate::composer::Composer;
use crate::support::MockServer;
use crate::support::mock_fault::FaultControl;
use minicode_app_client::rules::pending_send::UNDO_SEND_DELAY_MS;

mod faults;
mod launches;
mod pending;
mod queued;
mod recovery;
mod refusal;
mod transport;
mod undo;
mod undo_images;
mod workspace_retry;

struct Journey<'a> {
    flow: Flow<'a>,
    clock: FaultControl,
    _server: MockServer,
    transport: transport::Transport,
    _runtime: tokio::runtime::Runtime,
}

impl<'a> Journey<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        cx.update(minicode_ui::field::bind_keys);
        cx.update(minicode_ui::locator::start_locating);
        let runtime = minicode_connection::runtime().expect("connection runtime");
        let server = crate::support::serve_manual("demo");
        let clock = FaultControl::open(runtime.handle(), &server);
        let transport = transport::Transport::start(&runtime, &server);
        let source = Arc::new(ConnectInfo {
            url: transport.url.clone(),
            ticket: server.ticket.clone(),
        });
        let mut flow = start(cx, runtime.handle().clone(), source);
        flow.workspace.update(flow.cx, |workspace, _| {
            workspace
                .settings
                .set(device::UNDO_SEND, "1")
                .expect("Undo enabled");
        });
        flow.open("session-6");
        use minicode_connection::minicode_protocol::sessions::SessionsConfigure;
        flow.call::<SessionsConfigure>(serde_json::from_value(serde_json::json!({
            "sessionId": "session-6", "harness": "pi", "model": "pi:default", "runtimeMode": "supervised"
        })).expect("React's configured session"));
        Self {
            flow,
            clock,
            _server: server,
            transport,
            _runtime: runtime,
        }
    }

    fn elapse_undo(&self) {
        self.clock
            .send(serde_json::json!({ "action": "advance", "milliseconds": UNDO_SEND_DELAY_MS }));
    }

    fn composer(&mut self) -> Entity<Composer> {
        self.flow
            .view()
            .read_with(self.flow.cx, |view, _| view.composer().clone())
    }

    fn text(&mut self) -> String {
        self.composer().read_with(self.flow.cx, |input, cx| {
            input.draft(cx).map_or_else(String::new, |draft| draft.text)
        })
    }

    fn type_text(&mut self, text: &str) {
        let input = self.composer();
        input.update_in(self.flow.cx, |input, window, cx| {
            input.set_text(text, cx);
            input.focus_handle(cx).focus(window, cx);
        });
        self.flow.cx.run_until_parked();
    }

    fn click(&mut self, id: &'static str) {
        self.flow.cx.update(|window, _| window.refresh());
        self.flow.cx.run_until_parked();
        let bounds = self
            .flow
            .cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        self.flow
            .cx
            .simulate_click(bounds.center(), Modifiers::none());
    }

    fn shows(&mut self, id: &str) -> bool {
        minicode_launch::testing::locate(
            self.flow.cx,
            &minicode_ui::locator::Find::Id(id.into()),
            None,
        )
        .is_some()
    }

    fn locate(&mut self, id: &str) -> gpui::Bounds<gpui::Pixels> {
        minicode_launch::testing::locate(
            self.flow.cx,
            &minicode_ui::locator::Find::Id(id.into()),
            None,
        )
        .unwrap_or_else(|| panic!("missing {id}"))
        .bounds
    }

    fn press(&mut self, id: &str) {
        let bounds = self.locate(id);
        self.flow
            .cx
            .simulate_click(bounds.center(), Modifiers::none());
    }

    fn edit_text(&mut self) -> Option<String> {
        let input = self.composer();
        input.read_with(self.flow.cx, |input, cx| {
            input.queued_input(cx).map(|edit| {
                edit.read(cx)
                    .draft(cx)
                    .map_or_else(String::new, |draft| draft.text)
            })
        })
    }

    fn set_edit_text(&mut self, text: &str) {
        let input = self.composer();
        let edit = input
            .read_with(self.flow.cx, |input, cx| input.queued_input(cx))
            .expect("queued editor");
        edit.update(self.flow.cx, |input, cx| input.set_text(text, cx));
    }

    fn held(&mut self, text: &str) {
        let log = self.flow.sent.clone();
        self.flow
            .until("the message request leaves this window", |_, _| {
                log.frames
                    .lock()
                    .expect("sent")
                    .iter()
                    .filter_map(|frame| serde_json::from_str::<Value>(frame).ok())
                    .any(|frame| {
                        frame["params"]["text"]
                            .as_str()
                            .or_else(|| frame["params"]["initialMessage"]["text"].as_str())
                            .is_some_and(|sent| sent.trim() == text.trim())
                    })
                    .then_some(())
            });
        let command = self
            .flow
            .sent
            .frames
            .lock()
            .expect("sent")
            .iter()
            .rev()
            .filter_map(|frame| serde_json::from_str::<Value>(frame).ok())
            .find(|frame| {
                frame["params"]["text"]
                    .as_str()
                    .or_else(|| frame["params"]["initialMessage"]["text"].as_str())
                    .is_some_and(|sent| sent.trim() == text.trim())
            })
            .expect("a message was sent")["commandId"]
            .as_str()
            .expect("command ID")
            .to_owned();
        self.flow
            .until("the machine holds the message", |workspace, cx| {
                live_value(workspace, cx)?
                    .session
                    .sending
                    .iter()
                    .any(|held| held.id == command)
                    .then_some(())
            });
        self.flow.cx.run_until_parked();
    }

    fn calls(&self, method: &str) -> Vec<Value> {
        self.flow
            .sent
            .frames
            .lock()
            .expect("frames")
            .iter()
            .filter_map(|frame| serde_json::from_str::<Value>(frame).ok())
            .filter(|frame| frame["method"] == method)
            .collect()
    }

    fn restored(&mut self, raw: &str) {
        let input = self.composer();
        self.flow.until("Undo restores the exact draft", |_, cx| {
            (input
                .read(cx)
                .draft(cx)
                .is_some_and(|draft| draft.text == raw))
            .then_some(())
        });
    }

    fn messages(&mut self, text: &str) -> usize {
        self.flow
            .workspace
            .read_with(self.flow.cx, |workspace, cx| {
                let view = open_view(workspace).read(cx);
                let host = view.live().value().expect("live session");
                user_texts(host)
                    .iter()
                    .filter(|entry| *entry == text)
                    .count()
                    + host
                        .session
                        .sending
                        .iter()
                        .filter(|entry| entry.text == text)
                        .count()
                    + view
                        .outgoing()
                        .iter()
                        .filter(|entry| entry.text == text)
                        .count()
            })
    }

    fn prompt_ids(&mut self, text: &str) -> Vec<String> {
        self.flow
            .workspace
            .read_with(self.flow.cx, |workspace, cx| {
                open_view(workspace)
                    .read(cx)
                    .transcript()
                    .turns()
                    .iter()
                    .filter_map(|turn| match turn {
                        Turn::User(turn) if turn.block.text.trim() == text.trim() => {
                            Some(turn.id.clone())
                        }
                        _ => None,
                    })
                    .collect()
            })
    }

    fn send_enabled(&mut self, enabled: bool) {
        self.flow
            .view()
            .update(self.flow.cx, |view, _| view.set_undo_send(enabled));
    }

    fn navigation_kind(&mut self) -> minicode_app_client::rules::session_list::RowIndicatorKind {
        self.flow.workspace.read_with(self.flow.cx, |workspace, _| {
            workspace
                .rail_items
                .iter()
                .find_map(|row| match &row.item {
                    Item::Session(card) if card.id == "session-6" => Some(card.indicator.kind),
                    _ => None,
                })
                .expect("the open session's visible navigation row")
        })
    }

    fn running(&mut self, text: &str) {
        self.send_enabled(false);
        self.flow.send(text);
        self.flow
            .until("the actual mock turn is running", |workspace, cx| {
                let host = live_value(workspace, cx)?;
                (host.status == SessionStatus::Running
                    && user_texts(host).iter().any(|row| row == text))
                .then_some(())
            });
        self.send_enabled(true);
    }
}

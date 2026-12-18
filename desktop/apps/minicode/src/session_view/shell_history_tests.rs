use std::sync::Arc;

use minicode_app_client::rules::session_turns::Turn;
use minicode_app_client::rules::turn_items::block_text;
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::sessions::HostSession;
use serde_json::json;

use super::*;

fn historical() -> HostSession {
    serde_json::from_value(json!({
        "projectId": "project", "app": "minicode", "revision": 1,
        "status": "idle", "createdAt": 0, "updatedAt": 0,
        "session": {
            "id": "historical", "harness": "claude", "providerSessionId": "provider",
            "model": "", "modelSettings": {}, "runtimeMode": "supervised",
            "title": "History", "cwd": "/synthetic/project", "blocks": [
                { "role": "user", "id": "prompt", "text": "Check" },
                { "role": "tool", "id": "shell", "kind": "execute", "callId": "call-shell",
                  "title": "Shell", "status": "completed", "detail": "tests passed" }
            ]
        }
    }))
    .expect("historical Claude session")
}

fn create_view(
    runtime: &tokio::runtime::Runtime,
    server: &crate::support::MockServer,
    cx: &mut gpui::TestAppContext,
) -> Entity<SessionView> {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let machine = cx.update(|cx| {
        Machine::local(
            machines,
            Arc::new(ConnectInfo {
                url: server.url.clone(),
                ticket: server.ticket.clone(),
            }),
            cx,
        )
    });
    let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
    let key = DraftKey {
        environment_id: MachineId::local().0,
        session_id: "historical".into(),
    };
    let view = cx.new(|cx| {
        SessionView::new(
            key,
            "historical".into(),
            composer,
            machine,
            Rc::new(Clock::system()),
            cx,
        )
    });
    view.update(cx, |view, _| view._follow = Task::ready(()));
    view
}

fn title(view: &SessionView) -> Option<&str> {
    view.transcript.turns().iter().find_map(|turn| {
        let Turn::Agent(turn) = turn else { return None };
        turn.blocks
            .iter()
            .find(|block| block.id() == "shell")
            .map(|block| block_text(block))
    })
}

#[gpui::test]
async fn shell_history_enriches_the_native_feed_over_the_mock_wire_without_changing_its_base(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    let server = crate::support::serve("demo");
    let runtime = minicode_connection::runtime().expect("isolated connection runtime");
    let view = create_view(&runtime, &server, cx);
    view.update(cx, |view, cx| view.seed(historical(), cx));
    cx.condition(&view, |view, _| title(view) == Some("pnpm check"))
        .await;
    view.update(cx, |view, cx| {
        assert_eq!(
            block_text(&view.live.value().expect("raw session").session.blocks[1]),
            "Shell"
        );
        let mut next = historical();
        next.revision = 2;
        next.session.title = "Renamed".into();
        next.session.busy = true;
        view.seed(next, cx);
        assert_eq!(title(view), Some("pnpm check"));
    });
}

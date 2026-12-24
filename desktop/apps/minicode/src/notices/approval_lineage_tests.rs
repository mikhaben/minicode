use super::*;
use gpui::TestAppContext;
use minicode_connection::machines::{MachineId, Machines};
use serde_json::json;

#[gpui::test]
fn a_nested_agents_request_names_its_ancestors_and_opens_the_outermost_one(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let (workspace, cx, _data) = crate::workspace::narrow::tests::open(cx);
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let row = |id: &str, parent: Option<&str>, needs_input: bool, archived: bool| {
        json!({
            "id": id, "projectId": "p", "revision": 1, "status": "running", "createdAt": 0,
            "updatedAt": 1, "title": format!("Title {id}"), "harness": "claude", "cwd": "/work/p",
            "model": "", "runtimeMode": "supervised", "parentSessionId": parent,
            "needsInput": needs_input, "archived": archived,
        })
    };
    let rows = serde_json::from_value(json!([
        row("root", None, false, false),
        row("middle", Some("root"), false, false),
        row("asking", Some("middle"), true, false),
        row("orphan", Some("unlisted"), true, false),
        row("loop-a", Some("loop-b"), true, false),
        row("loop-b", Some("loop-a"), false, false),
        row("put-away", None, true, true),
    ]))
    .expect("session rows");
    workspace.update(cx, |workspace, cx| {
        workspace.machine = Some(Machine {
            machines,
            id: MachineId::local(),
        });
        workspace
            .sessions
            .apply_snapshot("p", rows)
            .expect("the project's sessions");
        workspace.refresh_rail(cx);
        let approvals = workspace.cards.approvals.read(cx);
        let mut routed: Vec<_> = approvals
            .targets()
            .map(|target| {
                (
                    target.id.as_str(),
                    target.title.as_str(),
                    target.open_id.as_str(),
                )
            })
            .collect();
        routed.sort_unstable();
        assert_eq!(
            routed,
            [
                ("asking", "Title root › Title middle › Title asking", "root"),
                ("loop-a", "Title loop-b › Title loop-a", "loop-b"),
                ("orphan", "Title orphan", "unlisted"),
            ]
        );
    });
}

#[gpui::test]
fn async_asks_preserve_machine_scope_lineage_and_open_their_own_session(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let (workspace, cx, _data) = crate::workspace::narrow::tests::open(cx);
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let row = |id: &str,
               parent: Option<&str>,
               open_ask: Option<serde_json::Value>,
               archived: bool| {
        json!({
            "id": id, "projectId": "p", "revision": 1, "status": "running", "createdAt": 0,
            "updatedAt": 1, "title": format!("Title {id}"), "harness": "claude", "cwd": "/work/p",
            "model": "", "runtimeMode": "supervised", "parentSessionId": parent,
            "openAsk": open_ask, "archived": archived,
        })
    };
    let question = json!({ "kind": "question", "title": "Keep CSV?" });
    let decision = json!({ "kind": "approval", "title": "Split migration?" });
    let rows = serde_json::from_value(json!([
        row("root", None, Some(question.clone()), false),
        row("child", Some("root"), Some(decision.clone()), false),
        row("plain", None, None, false),
        row("archived", None, Some(question.clone()), true),
        row(r#"["detached","remote-1"]"#, None, Some(question), false),
    ]))
    .expect("session rows");
    workspace.update(cx, |workspace, cx| {
        workspace.machine = Some(Machine {
            machines,
            id: MachineId::local(),
        });
        workspace
            .sessions
            .apply_snapshot("p", rows)
            .expect("the project's sessions");
        workspace.refresh_rail(cx);
        let approvals = workspace.cards.approvals.read(cx);
        assert!(approvals.targets().next().is_none());
        let mut routed: Vec<_> = approvals
            .async_asks()
            .iter()
            .map(|ask| {
                (
                    ask.id.as_str(),
                    ask.title.as_str(),
                    ask.open_id.as_str(),
                    ask.kind,
                    ask.ask_title.as_str(),
                )
            })
            .collect();
        routed.sort_unstable_by_key(|entry| entry.0);
        assert_eq!(
            routed,
            [
                (
                    "child",
                    "Title root › Title child",
                    "child",
                    minicode_connection::minicode_protocol::sessions::SessionAttentionKind::Approval,
                    "Split migration?",
                ),
                (
                    "root",
                    "Title root",
                    "root",
                    minicode_connection::minicode_protocol::sessions::SessionAttentionKind::Question,
                    "Keep CSV?",
                ),
            ]
        );
    });
}

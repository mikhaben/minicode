use minicode_app_client::rules::inbox_start::linked_work_item;
use minicode_connection::minicode_protocol::inbox::InboxKind;

use super::inbox_activity::{bumped, post_comment, snapshot_item};
use super::*;
use minicode_source_control::changes::ChangesEvent;

#[gpui::test]
fn a_push_from_the_changes_panel_is_not_announced_back_on_its_linked_pr(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    let item = snapshot_item(&mut flow, InboxKind::Pr);
    let linked = linked_work_item(&item).expect("a GitHub PR links");
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_linked_work_item(&session, Some(linked), cx)
    });
    flow.until("the session holds its link", {
        let session = session.clone();
        move |workspace, _| {
            workspace
                .sessions
                .rows()
                .find(|row| row.id == session && row.linked_work_item.is_some())
                .map(|_| ())
        }
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.changes_event(
            &ChangesEvent::PrActivity {
                number: item.number,
                cwd: item.project_path.clone(),
            },
            window,
            cx,
        )
    });
    post_comment(&mut flow, &item, "Pushed from the Changes panel");
    bumped(&mut flow, &item);
    flow.cx.run_until_parked();
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .linked_update(&session)
            .is_none()),
        "the app's own push does not announce itself"
    );
    let current = snapshot_item(&mut flow, InboxKind::Pr);
    post_comment(&mut flow, &current, "From a teammate");
    flow.until("a later teammate change still announces", {
        let session = session.clone();
        move |workspace, _| workspace.linked_update(&session).map(|_| ())
    });
    assert_eq!(flow.problems(), Vec::<String>::new());
}

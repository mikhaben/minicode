use futures::StreamExt;
use minicode_connection::minicode_protocol::sessions::{SessionCancelParams, SessionsCancel};

use super::*;

fn changed_until<T>(flow: &mut Flow, ready: impl Fn(&Workspace, &App) -> Option<T>) -> T {
    let mut changes = flow.cx.notifications(&flow.workspace);
    flow.cx.foreground_executor().clone().block_test(async {
        loop {
            if let Some(value) = flow
                .workspace
                .read_with(flow.cx, |workspace, cx| ready(workspace, cx))
            {
                return value;
            }
            changes.next().await.expect("the workspace remains mounted");
        }
    })
}

#[gpui::test]
fn closing_a_remote_tab_mid_turn_releases_its_settled_copy_and_deleting_never_stops_it_again(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    let card = run_remote_turn(&mut flow);
    let local_tab = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .decks
            .session_tab(SAVED)
            .expect("local tab")
            .id
            .clone()
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.close_tab(&local_tab, window, cx)
    });
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert_eq!(workspace.decks.active_session(), Some(card.as_str()));
        assert!(
            workspace.views.contains_key(&card),
            "closing another tab must keep the running remote view"
        );
    });
    let remote_tab = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .decks
            .session_tab(&card)
            .expect("remote tab")
            .id
            .clone()
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.close_tab(&remote_tab, window, cx)
    });
    assert!(
        requests(&flow.sent, "sessions.cancel").is_empty(),
        "closing a tab must not stop its real remote work"
    );
    flow.call_on::<SessionsCancel>(
        Some(REMOTE),
        SessionCancelParams {
            session_id: SAVED.into(),
            run_id: None,
            agents: None,
            app: None,
        },
    );
    changed_until(&mut flow, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id == card)
            .filter(|row| row.status == SessionStatus::Idle && !row.needs_input)
            .map(|_| ())
    });
    flow.cx.run_until_parked();
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert_ne!(workspace.decks.active_session(), Some(card.as_str()));
        assert!(
            !workspace.views.contains_key(&card),
            "a closed remote copy must be released once the daemon settles it"
        );
        assert!(
            !workspace
                .loaded_sessions(cx)
                .iter()
                .any(|row| row.id == card && row.busy)
        );
    });
    marked(
        &mut flow,
        "the closed remote rail clears its working mark",
        &card,
        false,
    );
    let cancels = requests(&flow.sent, "sessions.cancel").len();
    assert_eq!(
        cancels, 1,
        "the wire observer must see the controlled daemon-side completion"
    );
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.delete_sessions(vec![card.clone()], window, cx)
    });
    flow.cx.run_until_parked();
    assert!(
        flow.cx.has_pending_prompt(),
        "a remote delete asks first, as React does"
    );
    flow.cx.simulate_prompt_answer("Yes");
    changed_until(&mut flow, |workspace, _| {
        (!workspace.sessions.rows().any(|row| row.id == card)).then_some(())
    });
    assert_eq!(
        requests(&flow.sent, "sessions.cancel").len(),
        cancels,
        "deleting the settled remote row must send no stale stop"
    );
    assert_eq!(flow.problems(), Vec::<String>::new());
}

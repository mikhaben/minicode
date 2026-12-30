use minicode_app_client::rules::inbox_start::linked_work_item;
use minicode_app_client::rules::linked_activity::CardStatus;
use minicode_connection::minicode_protocol::inbox::{
    InboxCommentParams, InboxCommentPost, InboxItem, InboxKind,
};

use super::*;
use crate::inbox::update_notice::NoticeAction;
use minicode_inbox::detail::item_params;

pub(super) fn snapshot_item(flow: &mut Flow, kind: InboxKind) -> InboxItem {
    flow.until(
        "the Inbox topic lists a GitHub item",
        move |workspace, cx| {
            let state = workspace.inbox_state.as_ref()?;
            state
                .read(cx)
                .snapshot()
                .items
                .iter()
                .map(|entry| entry.item.clone())
                .find(|item| item.provider.as_str() == "github" && item.kind == kind)
        },
    )
}

pub(super) fn post_comment(flow: &mut Flow, item: &InboxItem, body: &str) {
    let request = flow.workspace.update(flow.cx, |workspace, cx| {
        let state = workspace.inbox_state.clone().expect("the Inbox state");
        state.read(cx).machine().request::<InboxCommentPost>(
            InboxCommentParams {
                provider: item.provider,
                item: item_params(item),
                body: body.to_owned(),
                reply_to: None,
            },
            cx,
        )
    });
    flow.workspace.update(flow.cx, |_, cx| {
        cx.spawn(async move |_, _| {
            request.await.expect("the comment posts");
        })
        .detach()
    });
}

pub(super) fn bumped(flow: &mut Flow, item: &InboxItem) {
    let (key, before) = (
        minicode_app_client::rules::inbox::item_key(item),
        item.updated_at.clone(),
    );
    flow.until("the item's new revision arrives", move |workspace, cx| {
        let state = workspace.inbox_state.as_ref()?;
        state
            .read(cx)
            .snapshot()
            .items
            .iter()
            .find(|entry| minicode_app_client::rules::inbox::item_key(&entry.item) == key)
            .filter(|entry| entry.item.updated_at != before)
            .map(|_| ())
    });
}

#[gpui::test]
fn the_rail_dot_shows_unseen_items_and_mark_all_read_clears_it(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("stress");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.first_idle();
    flow.until("an unseen item lights the rail", |workspace, cx| {
        workspace.inbox_unseen(cx).then_some(())
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(flow.cx.debug_bounds("rail-inbox-dot").is_some());
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.open_inbox_menu(gpui::point(gpui::px(40.), gpui::px(80.)), cx)
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(
        flow.workspace
            .update(flow.cx, |workspace, cx| workspace.inbox_menu(cx).is_some())
    );
    flow.workspace
        .update(flow.cx, |workspace, cx| workspace.mark_inbox_read(cx));
    flow.until(
        "mark all read clears the dot and closes the menu",
        |workspace, cx| (!workspace.inbox_unseen(cx) && !workspace.inbox_menu_open()).then_some(()),
    );
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn a_teammates_comment_on_a_linked_item_raises_the_update_notice_until_handled(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    let item = snapshot_item(&mut flow, InboxKind::Issue);
    let linked = linked_work_item(&item).expect("a GitHub issue links");
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_linked_work_item(&session, Some(linked.clone()), cx)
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
    flow.workspace.update(flow.cx, |workspace, cx| {
        let state = workspace.inbox_state.clone().expect("the Inbox state");
        state.update(cx, |state, _| {
            state.record_self_activity(&item, crate::usage_limit::unix_ms())
        });
    });
    post_comment(&mut flow, &item, "My own note");
    bumped(&mut flow, &item);
    flow.cx.run_until_parked();
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .linked_update(&session)
            .is_none()),
        "the app's own comment does not announce itself"
    );
    let current = snapshot_item(&mut flow, InboxKind::Issue);
    post_comment(&mut flow, &current, "From a teammate");
    flow.until("the linked session shows an update", {
        let session = session.clone();
        move |workspace, _| workspace.linked_update(&session).map(|_| ())
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(
        flow.cx
            .debug_bounds(Box::leak(
                format!("linked-update-{session}").into_boxed_str()
            ))
            .is_some(),
        "the rail card shows the update dot"
    );
    let card = flow
        .workspace
        .read_with(flow.cx, |workspace, _| {
            workspace
                .rail_items
                .iter()
                .find_map(|item| match &item.item {
                    crate::rail::Item::Session(card) if card.id == session => Some(card.clone()),
                    _ => None,
                })
        })
        .expect("the linked session's rail card");
    assert!(card.linked.is_some() && card.branch.is_none() && !card.automation);
    assert!(
        flow.cx
            .debug_bounds(Box::leak(
                format!("session-footer-{session}").into_boxed_str()
            ))
            .is_none(),
        "a linked session without a branch or automation keeps a one-line row"
    );
    let row = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.summary_of(&session))
        .expect("the session row");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open(&row, window, cx)
    });
    let card = flow.until("the notice reads the new comment", {
        let session = session.clone();
        move |workspace, _| {
            workspace
                .linked_card(&session)
                .filter(|card| card.status == CardStatus::Ready)
                .cloned()
        }
    });
    assert!(
        card.entries
            .iter()
            .any(|entry| entry.text == "From a teammate"),
        "{:?}",
        card.entries
    );
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(flow.cx.debug_bounds("linked-activity-notice").is_some());
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.linked_notice_action(&session, NoticeAction::Agent, window, cx)
    });
    let draft = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .open
            .as_ref()
            .and_then(|view| view.read(cx).composer().read(cx).draft(cx))
            .map(|draft| draft.text)
    });
    assert!(
        draft.is_some_and(|text| text.contains("Address the new feedback")),
        "the agent prompt lands in the composer"
    );
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .linked_update(&session)
            .is_none()),
        "acting on the notice marks the update seen"
    );
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.linked_notice_action(&session, NoticeAction::Dismiss, window, cx)
    });
    assert!(flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.linked_card(&session).is_none()
    }));
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn a_remote_machines_inbox_state_lives_as_long_as_the_app(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.until("the remote machine is bridged", |workspace, _| {
        workspace.remotes.contains_key(MOCK_REMOTE).then_some(())
    });
    let (first, again, local) = flow.workspace.update(flow.cx, |workspace, cx| {
        let first = workspace.inbox_state_of(Some(MOCK_REMOTE), cx);
        let again = workspace.inbox_state_of(Some(MOCK_REMOTE), cx);
        let local = workspace.inbox_state_of(None, cx);
        (first, again, local)
    });
    let first = first.expect("the remote Inbox state").entity_id();
    assert_eq!(
        again.map(|state| state.entity_id()),
        Some(first),
        "a second use finds the same state, with what it holds"
    );
    assert_ne!(local.map(|state| state.entity_id()), Some(first));
}

#[gpui::test]
fn refused_cleanup_from_the_update_notice_keeps_the_activity_unread(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let faults = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    let item = snapshot_item(&mut flow, InboxKind::Issue);
    let linked = linked_work_item(&item).expect("a GitHub issue links");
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
    post_comment(&mut flow, &item, "From a teammate");
    flow.until("the linked session shows an update", {
        let session = session.clone();
        move |workspace, _| workspace.linked_update(&session).map(|_| ())
    });
    let row = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.summary_of(&session))
        .expect("the session row");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open(&row, window, cx)
    });
    flow.until("the notice reads the new comment", {
        let session = session.clone();
        move |workspace, _| {
            workspace
                .linked_card(&session)
                .filter(|card| card.status == CardStatus::Ready)
                .map(|_| ())
        }
    });
    let refusal = crate::support::mock_fault::wire_error("conflict", "synthetic refusal");
    for (action, method) in [
        (NoticeAction::Archive, "sessions.update"),
        (NoticeAction::Delete, "sessions.delete"),
    ] {
        faults.send(serde_json::json!({
            "action": "fail", "method": method, "error": refusal, "times": 1
        }));
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            workspace.linked_notice_action(&session, action, window, cx)
        });
        let started = Instant::now();
        while !flow.cx.has_pending_prompt() {
            assert!(started.elapsed() < WAIT, "the {action:?} refusal is told");
            flow.cx.run_until_parked();
            flow.cx.executor().advance_clock(POLL);
        }
        flow.cx.simulate_prompt_answer("OK");
        flow.cx.run_until_parked();
        assert!(
            flow.workspace.read_with(flow.cx, |workspace, _| workspace
                .linked_update(&session)
                .is_some()),
            "a refused {action:?} leaves the activity unread"
        );
    }
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.linked_notice_action(&session, NoticeAction::Archive, window, cx)
    });
    flow.until("an archive that succeeds marks the activity seen", {
        let session = session.clone();
        move |workspace, _| workspace.linked_update(&session).is_none().then_some(())
    });
}

use minicode_app_client::rules::inbox_start::{ask_key, linked_work_item, start_title};
use minicode_connection::minicode_protocol::inbox::{InboxItem, InboxKind};

use super::*;
use minicode_inbox::Inbox;
use minicode_inbox::detail::InboxDetail;

fn detail_of(flow: &mut Flow, kind: InboxKind) -> (Entity<Inbox>, Entity<InboxDetail>, InboxItem) {
    flow.first_idle();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_inbox(window, cx)
    });
    let inbox = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.inbox().cloned())
        .expect("the Inbox opens");
    let listed = inbox.clone();
    let item = flow.until("a GitHub item lists", move |_, cx| {
        let inbox = listed.read(cx);
        (!inbox.loading())
            .then(|| {
                inbox
                    .visible(cx)
                    .into_iter()
                    .find(|item| item.provider.as_str() == "github" && item.kind == kind)
            })
            .flatten()
    });
    inbox.update(flow.cx, |inbox, cx| inbox.select(&item, cx));
    flow.cx.update(|window, _| window.refresh());
    let reading = inbox.clone();
    let number = item.number;
    let detail = flow.until("the item's detail mounts", move |_, cx| {
        reading
            .read(cx)
            .detail()
            .filter(|detail| detail.read(cx).item().number == number)
            .cloned()
    });
    (inbox, detail, item)
}

#[gpui::test]
fn send_to_agent_starts_a_linked_session_whose_badge_opens_the_item_beside_it(
    cx: &mut TestAppContext,
) {
    use minicode_inbox::linked_panel::LinkedPanelEvent;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let (_, detail, item) = detail_of(&mut flow, InboxKind::Issue);
    detail.update(flow.cx, |detail, cx| detail.start(cx));
    flow.cx.run_until_parked();
    let draft = flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(
            workspace.inbox().is_none(),
            "the Inbox gives way to the draft"
        );
        workspace
            .new_session_draft()
            .cloned()
            .expect("Send to agent opens a draft")
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    let presentation = composer.read_with(flow.cx, |composer, _| composer.session_presentation());
    let linked = linked_work_item(&item).expect("a GitHub issue links");
    assert_eq!(
        presentation
            .as_ref()
            .and_then(|presentation| presentation.title.clone()),
        Some(start_title(&item))
    );
    assert_eq!(
        presentation.and_then(|presentation| presentation.linked_work_item),
        Some(linked.clone())
    );
    assert!(
        composer.read_with(flow.cx, |composer, _| composer
            .inbox_draft()
            .is_some_and(|draft| draft.card.is_some())),
        "the item rides above the input as a card"
    );
    flow.until("the new-chat defaults load", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send("Fix it", false, cx)
    });
    let title = start_title(&item);
    let session = flow.until("the linked session lists", move |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.title == title)
            .map(|row| (row.id.clone(), row.linked_work_item.clone()))
    });
    assert_eq!(session.1.as_ref(), Some(&linked));
    let other = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id != session.0)
            .cloned()
            .expect("another session")
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open(&other, window, cx);
        workspace.open_work_item(&linked, &session.0, window, cx)
    });
    let id = session.0.clone();
    let panel = flow.until("the linked panel shows the item", move |workspace, cx| {
        let panel = workspace.linked_panel(&id)?;
        panel.read(cx).detail().map(|_| panel.clone())
    });
    let shown = panel.read_with(flow.cx, |panel, cx| {
        panel.detail().map(|detail| detail.read(cx).item().number)
    });
    assert_eq!(shown, Some(item.number));
    assert_eq!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .decks
            .active_session()
            .map(str::to_owned)),
        Some(session.0.clone()),
        "the badge selects its session"
    );
    panel.update(flow.cx, |_, cx| cx.emit(LinkedPanelEvent::Close));
    flow.cx.run_until_parked();
    assert!(flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.linked_panel(&session.0).is_none()
    }));
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn the_link_dialog_links_and_unlinks_a_session(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::sessions::{LinkedWorkItem, WorkItemKind};
    use minicode_inbox::link_dialog::INVALID_URL;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_link_dialog(&session, window, cx)
    });
    let dialog = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.link_dialog().cloned())
        .expect("the dialog opens");
    let field = dialog.read_with(flow.cx, |dialog, _| dialog.url_field().clone());
    field.update(flow.cx, |field, cx| field.set_text("not a link", cx));
    dialog.update(flow.cx, |dialog, cx| dialog.submit(cx));
    assert_eq!(
        dialog.read_with(flow.cx, |dialog, _| dialog.error().map(str::to_owned)),
        Some(INVALID_URL.to_owned())
    );
    field.update(flow.cx, |field, cx| {
        field.set_text("https://github.com/acme/atlas/pull/42", cx)
    });
    dialog.update(flow.cx, |dialog, cx| dialog.submit(cx));
    let linked = flow.until("the session holds the link", {
        let session = session.clone();
        move |workspace, _| {
            workspace
                .sessions
                .rows()
                .find(|row| row.id == session)?
                .linked_work_item
                .clone()
        }
    });
    assert_eq!(
        linked,
        LinkedWorkItem {
            kind: WorkItemKind::Pr,
            repo: "acme/atlas".to_owned(),
            number: 42,
            url: "https://github.com/acme/atlas/pull/42".to_owned(),
        }
    );
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.link_dialog().is_none())
    );
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_linked_work_item(&session, None, cx)
    });
    flow.until("the link clears", move |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id == session)
            .filter(|row| row.linked_work_item.is_none())
            .map(|_| ())
    });
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn ask_discusses_the_selected_item_in_its_own_session_and_restarts_it(cx: &mut TestAppContext) {
    use minicode_inbox::discussion::DiscussionEvent;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let (inbox, detail, item) = detail_of(&mut flow, InboxKind::Pr);
    detail.update(flow.cx, |detail, cx| detail.discuss(cx));
    let reading = inbox.clone();
    let panel = flow.until("the discussion opens beside the item", move |_, cx| {
        reading.read(cx).discussion().cloned()
    });
    let draft = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .ask_draft(&item)
            .expect("a draft hosts the conversation")
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    let ask = composer
        .read_with(flow.cx, |composer, _| composer.session_presentation())
        .and_then(|presentation| presentation.inbox_ask)
        .expect("the draft is an Ask conversation");
    assert_eq!(ask.key, ask_key(&item));
    assert_eq!(ask.title, item.title);
    flow.until("the new-chat defaults load", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send("What does this change?", false, cx)
    });
    let asked = item.clone();
    let first = flow.until("the Ask session starts", move |workspace, _| {
        workspace.inbox_ask_session(&asked).map(str::to_owned)
    });
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .sessions
            .rows()
            .all(|row| !row.id.ends_with(&first))),
        "an Ask conversation lists nowhere"
    );
    panel.update(flow.cx, |panel, cx| {
        panel.set_busy(cx);
        cx.emit(DiscussionEvent::Restart)
    });
    let restarted = item.clone();
    flow.until("the restart offers a fresh draft", move |workspace, _| {
        (workspace.inbox_ask_session(&restarted).is_none()
            && workspace.ask_draft(&restarted).is_some())
        .then_some(())
    });
    assert!(panel.read_with(flow.cx, |panel, _| panel.error().is_none()));
    panel.update(flow.cx, |_, cx| cx.emit(DiscussionEvent::Close));
    flow.cx.run_until_parked();
    assert!(inbox.read_with(flow.cx, |inbox, _| inbox.discussion().is_none()));
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn open_integration_lands_on_the_inbox_settings_page(cx: &mut TestAppContext) {
    use minicode_app_client::rules::inbox::InboxSource;
    use minicode_inbox::InboxEvent;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let root = tempfile::tempdir().expect("isolated settings");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let mut flow = start(cx, runtime.handle().clone(), source);
    let (inbox, _, _) = detail_of(&mut flow, InboxKind::Issue);
    inbox.update(flow.cx, |_, cx| {
        cx.emit(InboxEvent::OpenIntegrations(InboxSource::Gitlab))
    });
    flow.cx.run_until_parked();
    let page = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .settings_view
            .as_ref()
            .map(|view| view.read(cx).page().to_owned())
    });
    assert_eq!(
        page.as_deref(),
        Some(crate::workspace::inbox_surface::INBOX_SETTINGS)
    );
}

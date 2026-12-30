use minicode_connection::minicode_protocol::inbox::InboxItem;

use super::*;

fn open_inbox(flow: &mut Flow) -> Entity<minicode_inbox::Inbox> {
    flow.first_idle();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_inbox(window, cx)
    });
    flow.workspace
        .read_with(flow.cx, |workspace, _| workspace.inbox().cloned())
        .expect("the Inbox opens")
}

#[gpui::test]
fn revisiting_an_inbox_item_keeps_its_description_thread_and_diff_while_refresh_is_held(
    cx: &mut TestAppContext,
) {
    use crate::support::mock_fault::FaultControl;
    use minicode_connection::minicode_protocol::inbox::InboxKind;
    use minicode_inbox::pr::PrTab;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let faults = FaultControl::open(runtime.handle(), &server);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let inbox = open_inbox(&mut flow);
    let items = shown(&mut flow, &inbox, "items list", |items| items.len() > 1);
    let first = items
        .iter()
        .find(|item| item.kind == InboxKind::Pr)
        .expect("a PR")
        .clone();
    let other = items
        .iter()
        .find(|item| item.number != first.number)
        .expect("another item")
        .clone();
    flow.workspace.update(flow.cx, |_, cx| {
        let mut gitlab = first.clone();
        gitlab.provider = minicode_connection::minicode_protocol::ForgeId::new("gitlab");
        let key = minicode_inbox::read_cache::key;
        let before = key("local", &gitlab, cx);
        let github = key("local", &first, cx);
        let remote = key("boreal", &gitlab, cx);
        minicode_inbox::read_cache::configured("local", cx);
        assert_ne!(
            key("local", &gitlab, cx),
            before,
            "a changed GitLab configuration cannot recall the previous account's data"
        );
        assert_eq!(key("local", &first, cx), github);
        assert_eq!(key("boreal", &gitlab, cx), remote);
    });
    inbox.update(flow.cx, |inbox, cx| inbox.select(&first, cx));
    let detail = flow.until("the PR detail mounts", |_, cx| {
        inbox.read(cx).detail().cloned()
    });
    detail.update(flow.cx, |detail, cx| detail.select_tab(PrTab::Code, cx));
    flow.until("the PR reads finish", |_, cx| {
        let detail = detail.read(cx);
        (detail.details().data.is_some()
            && detail.thread().data.is_some()
            && detail.pr()?.diff.data.is_some())
        .then_some(())
    });
    inbox.update(flow.cx, |inbox, cx| inbox.select(&other, cx));
    flow.cx.run_until_parked();
    for method in ["inbox.details", "inbox.thread", "inbox.diff"] {
        faults.send(serde_json::json!({"action":"hold", "method":method}));
    }
    inbox.update(flow.cx, |inbox, cx| inbox.select(&first, cx));
    flow.cx.run_until_parked();
    let revisited = inbox
        .read_with(flow.cx, |inbox, _| inbox.detail().cloned())
        .expect("the detail");
    revisited.update(flow.cx, |detail, cx| detail.select_tab(PrTab::Code, cx));
    revisited.read_with(flow.cx, |detail, _| {
        assert!(
            detail.details().data.is_some(),
            "a revisit keeps the saved description"
        );
        assert!(!detail.details().loading);
        assert!(
            detail.thread().data.is_some(),
            "a revisit keeps the saved thread"
        );
        assert!(!detail.thread().loading);
        assert!(
            detail.pr().expect("a PR").diff.data.is_some(),
            "a revisit keeps the saved diff"
        );
        assert!(!detail.pr().expect("a PR").diff.loading);
    });
    for method in ["inbox.details", "inbox.thread", "inbox.diff"] {
        faults.send(serde_json::json!({"action":"clear", "method":method}));
    }
}

fn shown(
    flow: &mut Flow,
    inbox: &Entity<minicode_inbox::Inbox>,
    label: &str,
    ready: impl Fn(&[InboxItem]) -> bool,
) -> Vec<InboxItem> {
    let inbox = inbox.clone();
    flow.until(label, move |_, cx| {
        let visible = inbox.read(cx).visible(cx);
        (!inbox.read(cx).loading() && ready(&visible)).then_some(visible)
    })
}

#[gpui::test]
fn the_inbox_lists_each_source_and_filters_searches_and_closes_like_react(cx: &mut TestAppContext) {
    use minicode_app_client::rules::inbox::InboxSource;
    use minicode_connection::minicode_protocol::inbox::InboxKind;
    use minicode_connection::minicode_protocol::sessions::WorkItemKind;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let inbox = open_inbox(&mut flow);
    let github = shown(&mut flow, &inbox, "GitHub items list", |items| {
        !items.is_empty()
    });
    assert!(github.iter().all(|item| item.provider.as_str() == "github"));
    assert!(github.iter().any(|item| item.kind == InboxKind::Pr));
    inbox.update(flow.cx, |inbox, cx| {
        inbox.set_source(InboxSource::Gitlab, cx)
    });
    let gitlab = shown(&mut flow, &inbox, "GitLab items list", |items| {
        !items.is_empty()
    });
    assert!(gitlab.iter().all(|item| item.provider.as_str() == "gitlab"));
    inbox.update(flow.cx, |inbox, cx| inbox.toggle_kind(WorkItemKind::Pr, cx));
    let issues = shown(&mut flow, &inbox, "pull requests hide", |_| true);
    assert!(!issues.is_empty());
    assert!(issues.iter().all(|item| item.kind == InboxKind::Issue));
    let search = inbox.read_with(flow.cx, |inbox, _| inbox.search().clone());
    search.update(flow.cx, |field, cx| field.set_text("no item says this", cx));
    let none = shown(&mut flow, &inbox, "search narrows", |_| true);
    assert!(none.is_empty());
    let saved = flow.workspace.read_with(flow.cx, |workspace, _| {
        (
            workspace
                .settings
                .get(minicode_inbox::FILTERS_KEY)
                .map(str::to_owned),
            workspace
                .settings
                .get(minicode_inbox::SOURCE_KEY)
                .map(str::to_owned),
        )
    });
    assert!(
        saved
            .0
            .is_some_and(|filters| filters.contains("\"hiddenKinds\":[\"pr\"]"))
    );
    assert_eq!(saved.1.as_deref(), Some("gitlab"));
    inbox.update_in(flow.cx, |inbox, window, cx| {
        window.focus(&gpui::Focusable::focus_handle(inbox, cx), cx)
    });
    flow.cx.simulate_keystrokes("escape");
    flow.cx.run_until_parked();
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.inbox().is_none())
    );
}

#[gpui::test]
fn a_banner_reveal_returns_to_github_and_puts_its_filtered_out_item_first(cx: &mut TestAppContext) {
    use minicode_app_client::rules::inbox::{InboxSource, item_key};
    use minicode_connection::minicode_protocol::inbox::InboxKind;
    use minicode_connection::minicode_protocol::sessions::WorkItemKind;
    use minicode_display::github::parse_github_work_item_url;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let inbox = open_inbox(&mut flow);
    let github = shown(&mut flow, &inbox, "GitHub items list", |items| {
        !items.is_empty()
    });
    let pr = github
        .iter()
        .find(|item| item.kind == InboxKind::Pr)
        .cloned()
        .expect("the demo lists a pull request");
    let target = parse_github_work_item_url(&pr.url).expect("its URL names the pull request");
    inbox.update(flow.cx, |inbox, cx| {
        inbox.toggle_kind(WorkItemKind::Pr, cx);
        inbox.set_source(InboxSource::Gitlab, cx);
    });
    let search = inbox.read_with(flow.cx, |inbox, _| inbox.search().clone());
    search.update(flow.cx, |field, cx| field.set_text("no item says this", cx));
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.reveal_in_inbox(Some(target), window, cx)
    });
    let key = item_key(&pr);
    let revealed = shown(
        &mut flow,
        &inbox,
        "the revealed pull request leads",
        |items| items.first().is_some_and(|item| item_key(item) == key),
    );
    assert!(
        revealed
            .iter()
            .skip(1)
            .all(|item| item.kind == InboxKind::Issue)
    );
    inbox.read_with(flow.cx, |inbox, cx| {
        assert_eq!(inbox.source(), InboxSource::Github);
        assert_eq!(inbox.search().read(cx).text(), "");
        assert_eq!(
            inbox.selected(&revealed).map(|item| item_key(&item)),
            Some(key)
        );
    });
    let saved = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .settings
            .get(minicode_inbox::SOURCE_KEY)
            .map(str::to_owned)
    });
    assert_eq!(saved.as_deref(), Some("gitlab"));
}

#[gpui::test]
fn the_inbox_detail_shows_the_description_media_and_thread_and_posts_a_comment(
    cx: &mut TestAppContext,
) {
    use minicode_inbox::detail::Rendered;
    use minicode_inbox::media::MediaLoad;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let inbox = open_inbox(&mut flow);
    shown(&mut flow, &inbox, "items list", |items| !items.is_empty());
    let reading = inbox.clone();
    let detail = flow.until("the first item's detail mounts", move |_, cx| {
        reading.read(cx).detail().cloned()
    });
    let loaded = detail.clone();
    flow.until("the description and thread load", move |_, cx| {
        let detail = loaded.read(cx);
        (detail.details().data.is_some() && detail.thread().data.is_some()).then_some(())
    });
    let media = detail.read_with(flow.cx, |detail, _| {
        detail
            .description_parts()
            .iter()
            .find_map(|part| match part {
                Rendered::Media { url, .. } => Some(url.clone()),
                Rendered::Markdown(_) => None,
            })
            .expect("the demo description holds an attachment")
    });
    let state = inbox.read_with(flow.cx, |inbox, _| inbox.state().clone());
    flow.until("the attachment decodes", move |_, cx| {
        matches!(
            state.read(cx).media_cache().get(&media),
            Some(MediaLoad::Image(_))
        )
        .then_some(())
    });
    let before = detail.read_with(flow.cx, |detail, _| {
        detail
            .thread()
            .data
            .as_ref()
            .map_or(0, |thread| thread.comments.len())
    });
    let field = detail.read_with(flow.cx, |detail, _| detail.comment_field().clone());
    field.update(flow.cx, |field, cx| field.set_text("Looks right to me", cx));
    detail.update(flow.cx, |detail, cx| detail.post(cx));
    let posted = detail.clone();
    flow.until("the posted comment joins the thread", move |_, cx| {
        let detail = posted.read(cx);
        let thread = detail.thread().data.as_ref()?;
        (thread.comments.len() == before + 1
            && thread
                .comments
                .iter()
                .any(|comment| comment.body == "Looks right to me"))
        .then_some(())
    });
    assert!(field.read_with(flow.cx, |field, _| field.text().is_empty()));
    assert!(detail.read_with(flow.cx, |detail, _| detail.post_error().is_none()));
}

#[gpui::test]
fn an_unread_github_thread_reads_on_select_and_load_more_pages_older_items(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("stress");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let inbox = open_inbox(&mut flow);
    let first = shown(&mut flow, &inbox, "the first page lists", |items| {
        !items.is_empty()
    });
    let unread = first
        .iter()
        .find(|item| item.unread == Some(true))
        .cloned()
        .expect("stress holds an unread GitHub thread");
    assert!(inbox.read_with(flow.cx, |inbox, cx| inbox.is_unseen(&unread, cx)));
    inbox.update(flow.cx, |inbox, cx| inbox.select(&unread, cx));
    let target = unread.clone();
    let inbox_read = inbox.clone();
    flow.until("the selected thread reads as read", move |_, cx| {
        let inbox = inbox_read.read(cx);
        let now = inbox
            .listed()
            .into_iter()
            .find(|item| item.number == target.number && item.repo == target.repo)?;
        (now.unread == Some(false) && !inbox.is_unseen(&now, cx)).then_some(())
    });
    let paged = inbox.clone();
    flow.until("a next page is offered", move |_, cx| {
        paged.read(cx).source_next().map(|_| ())
    });
    let before = inbox.read_with(flow.cx, |inbox, _| inbox.listed().len());
    inbox.update(flow.cx, |inbox, cx| inbox.load_more(cx));
    let more = inbox.clone();
    let after = flow.until("the next page joins the list", move |_, cx| {
        let inbox = more.read(cx);
        (!inbox.loading_more() && inbox.listed().len() > before).then(|| inbox.listed().len())
    });
    assert!(after > before);
}

#[gpui::test]
fn a_github_pull_request_shows_its_diff_and_checks_and_runs_an_action(cx: &mut TestAppContext) {
    use minicode_app_client::rules::inbox_checks::Overall;
    use minicode_connection::minicode_protocol::inbox::{InboxKind, PrAction};
    use minicode_inbox::actions::PrActions;
    use minicode_inbox::pr::PrTab;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let inbox = open_inbox(&mut flow);
    let items = shown(&mut flow, &inbox, "items list", |items| !items.is_empty());
    let pr = items
        .iter()
        .find(|item| item.provider.as_str() == "github" && item.kind == InboxKind::Pr)
        .cloned()
        .expect("the demo lists a GitHub pull request");
    inbox.update(flow.cx, |inbox, cx| inbox.select(&pr, cx));
    let reading = inbox.clone();
    let number = pr.number;
    let detail = flow.until("the pull request's detail mounts", move |_, cx| {
        reading
            .read(cx)
            .detail()
            .filter(|detail| detail.read(cx).item().number == number)
            .cloned()
    });
    let checks = detail
        .read_with(flow.cx, |detail, _| {
            detail.pr().and_then(|pr| pr.checks.clone())
        })
        .expect("a GitHub pull request has checks");
    flow.until("the checks load", {
        let checks = checks.clone();
        move |_, cx| (!checks.read(cx).is_loading()).then_some(())
    });
    assert_eq!(
        checks.read_with(flow.cx, |checks, _| checks.overall()),
        (Overall::Pass, "2 passed".to_owned())
    );
    detail.update(flow.cx, |detail, cx| detail.select_tab(PrTab::Code, cx));
    let view = detail.read_with(flow.cx, |detail, _| {
        detail.pr().map(|pr| pr.view.clone()).expect("the PR pane")
    });
    flow.until("the diff loads", {
        let detail = detail.clone();
        move |_, cx| {
            detail
                .read(cx)
                .pr()
                .and_then(|pr| pr.diff.data.as_ref())
                .map(|_| ())
        }
    });
    assert!(view.read_with(flow.cx, |view, _| view.is_open("src/main.ts")));
    assert_eq!(
        view.read_with(flow.cx, |view, _| view.file_layout()),
        minicode_source_control::diff_view::FileLayout::Cards
    );
    let actions: Entity<PrActions> = detail
        .read_with(flow.cx, |detail, _| {
            detail.pr().and_then(|pr| pr.actions.clone())
        })
        .expect("a GitHub pull request has actions");
    actions.update(flow.cx, |actions, cx| actions.ask(PrAction::Draft, cx));
    assert_eq!(
        actions.read_with(flow.cx, |actions, _| actions.confirming()),
        Some(PrAction::Draft)
    );
    actions.update(flow.cx, |actions, cx| actions.run(cx));
    let listed = inbox.clone();
    let key = minicode_app_client::rules::inbox::item_key(&pr);
    flow.until(
        "the list shows the pull request as a draft",
        move |_, cx| {
            listed
                .read(cx)
                .visible(cx)
                .iter()
                .find(|item| minicode_app_client::rules::inbox::item_key(item) == key)
                .filter(|item| item.draft)
                .map(|_| ())
        },
    );
    assert_eq!(
        actions.read_with(flow.cx, |actions, _| actions.confirming()),
        None
    );
    assert!(detail.read_with(flow.cx, |detail, _| detail.item().draft));
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn a_failing_check_opens_with_its_annotation_and_a_truncated_patch_says_so(
    cx: &mut TestAppContext,
) {
    use minicode_app_client::rules::inbox_checks::Overall;
    use minicode_connection::minicode_protocol::inbox::InboxKind;
    use minicode_inbox::pr::{PATCH_TOO_LARGE, PrTab};
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("stress");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let inbox = open_inbox(&mut flow);
    let items = shown(&mut flow, &inbox, "items list", |items| {
        items
            .iter()
            .any(|item| item.provider.as_str() == "github" && item.kind == InboxKind::Pr)
    });
    let pr = items
        .iter()
        .find(|item| item.provider.as_str() == "github" && item.kind == InboxKind::Pr)
        .cloned()
        .expect("a GitHub pull request");
    inbox.update(flow.cx, |inbox, cx| inbox.select(&pr, cx));
    let reading = inbox.clone();
    let number = pr.number;
    let detail = flow.until("the pull request's detail mounts", move |_, cx| {
        reading
            .read(cx)
            .detail()
            .filter(|detail| detail.read(cx).item().number == number)
            .cloned()
    });
    let checks = detail
        .read_with(flow.cx, |detail, _| {
            detail.pr().and_then(|pr| pr.checks.clone())
        })
        .expect("checks");
    let annotation = flow.until("the failing check opens with its details", {
        let checks = checks.clone();
        move |_, cx| {
            checks
                .read(cx)
                .expanded_details()
                .first()
                .and_then(|details| details.annotations.first())
                .map(|annotation| annotation.message.clone())
        }
    });
    assert_eq!(annotation, "Keyboard focus is missing");
    assert_eq!(
        checks.read_with(flow.cx, |checks, _| checks.overall().0),
        Overall::Fail(1)
    );
    detail.update(flow.cx, |detail, cx| detail.select_tab(PrTab::Checks, cx));
    flow.first_idle();
    detail.update(flow.cx, |detail, cx| detail.select_tab(PrTab::Code, cx));
    flow.until("the truncated diff loads", {
        let detail = detail.clone();
        move |_, cx| detail.read(cx).pr()?.diff.data.as_ref().map(|_| ())
    });
    let view = detail.read_with(flow.cx, |detail, _| {
        detail.pr().map(|pr| pr.view.clone()).expect("the PR pane")
    });
    let items = view.read_with(flow.cx, |view, _| view.items().to_vec());
    assert!(items.contains(&minicode_source_control::diff_view::DiffItem::Message(0)));
    let truncated = detail.read_with(flow.cx, |detail, _| {
        detail
            .pr()
            .and_then(|pr| pr.diff.data.as_ref())
            .map(|diff| minicode_inbox::pr::diff_models(diff, false))
            .unwrap_or_default()
            .into_iter()
            .map(|model| model.empty_message)
            .collect::<Vec<_>>()
    });
    assert_eq!(truncated, vec![Some(PATCH_TOO_LARGE.to_owned())]);
    assert_eq!(flow.problems(), Vec::<String>::new());
}

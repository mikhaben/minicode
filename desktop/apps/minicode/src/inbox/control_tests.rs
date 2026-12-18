use super::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::view::control_tests::{click, click_role};
use gpui::{Modifiers, TestAppContext, VisualTestContext, px, size};

pub(crate) fn tab_activate(cx: &mut VisualTestContext, role: &str, name: &str, key: &str) {
    keyboard_activate(cx, Some(role), name, key, "tab");
}

pub(crate) fn shift_tab_activate(cx: &mut VisualTestContext, role: &str, name: &str, key: &str) {
    keyboard_activate(cx, Some(role), name, key, "shift-tab");
}

fn keyboard_activate(
    cx: &mut VisualTestContext,
    role: Option<&str>,
    name: &str,
    key: &str,
    step: &str,
) {
    minicode_launch::testing::render_frame(cx);
    let controls = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("reader")
            .controls()
    });
    let role = controls
        .iter()
        .find(|control| control.name == name && role.is_none_or(|role| control.role == role))
        .unwrap_or_else(|| panic!("{role:?} {name} must be drawn: {controls:?}"))
        .role
        .as_str();
    let limit = controls.len() * 2 + 1;
    let mut visited = std::collections::BTreeSet::new();
    cx.update(|window, cx| {
        if !window.focus_is_drawn() {
            window.focus_next(cx);
        }
    });
    for _ in 0..limit {
        let focused = cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("reader")
                .focused()
        });
        if let Some(control) = &focused {
            visited.insert(format!("{} {}", control.role, control.name));
        }
        if focused.is_some_and(|control| control.name == name && control.role == role) {
            cx.simulate_keystrokes(key);
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse(key).expect("activation key"),
            });
            cx.run_until_parked();
            return;
        }
        cx.simulate_keystrokes(step);
    }
    panic!("{step} must reach {role} {name}; visited {visited:?}");
}

pub(crate) fn mount_shell(
    cx: &mut TestAppContext,
) -> (Entity<Inbox>, &mut VisualTestContext, Fixture) {
    mount_shell_scenario(cx, "demo")
}

fn mount_shell_scenario<'a>(
    cx: &'a mut TestAppContext,
    scenario: &str,
) -> (Entity<Inbox>, &'a mut VisualTestContext, Fixture) {
    let (workspace, cx, fixture) =
        crate::workspace::linked_panels::tests::shell_scenario(cx, scenario);
    workspace.update_in(cx, |workspace, window, cx| workspace.open_inbox(window, cx));
    let inbox = workspace.read_with(cx, |workspace, _| workspace.inbox().expect("Inbox").clone());
    cx.simulate_resize(size(px(1440.), px(900.)));
    cx.simulate_a11y_activation();
    until(cx, "inbox loaded", |cx| {
        !inbox.read(cx).loading && !inbox.read(cx).items.is_empty()
    });
    (inbox, cx, fixture)
}

fn mount(cx: &mut TestAppContext) -> (Entity<Inbox>, &mut VisualTestContext, Fixture) {
    mount_scenario(cx, "demo")
}

struct KeyboardInbox(Entity<Inbox>);

impl gpui::Render for KeyboardInbox {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
            .size_full()
            .on_key_down(minicode_ui::focus::traverse)
            .child(self.0.clone())
    }
}

fn mount_keyboard(cx: &mut TestAppContext) -> (Entity<Inbox>, &mut VisualTestContext, Fixture) {
    let (inbox, cx, fixture) = mount(cx);
    cx.update(|window, cx| {
        window.replace_root(cx, |_, _| KeyboardInbox(inbox.clone()));
    });
    (inbox, cx, fixture)
}

fn mount_scenario<'a>(
    cx: &'a mut TestAppContext,
    scenario: &str,
) -> (Entity<Inbox>, &'a mut VisualTestContext, Fixture) {
    let fixture = Fixture::with_scenario(cx, scenario);
    cx.update(minicode_ui::field::bind_keys);
    let state = cx.new(|cx| state::InboxState::new(fixture.machine.clone(), cx));
    let (inbox, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Inbox::new(
            state,
            [
                ("minicode", "code"),
                ("atlas-api", "code"),
                ("field-notes", "writing"),
            ]
            .map(|(name, directory)| {
                let path = format!("/Users/demo/{directory}/{name}");
                InboxProjectRow {
                    mark: crate::project_picker::plain_mark(&path),
                    path,
                    name: name.into(),
                }
            })
            .to_vec(),
            "/Users/demo/code/minicode".into(),
            Saved {
                filters: default_filters(),
                source: InboxSource::Github,
                connections: SourceConnections {
                    github: Some(true),
                    gitlab: Some(true),
                },
            },
            cx,
        )
    });
    cx.simulate_resize(size(px(1440.), px(900.)));
    cx.simulate_a11y_activation();
    until(cx, "inbox loaded", |cx| {
        !inbox.read(cx).loading && !inbox.read(cx).items.is_empty()
    });
    (inbox, cx, fixture)
}

#[gpui::test]
fn inbox_visible_sources_filter_refresh_rows_tabs_and_actions_reach_their_targets(
    cx: &mut TestAppContext,
) {
    let (inbox, cx, fixture) = mount(cx);
    sources_and_rows(&inbox, cx, &fixture, false);
    pr_tabs_and_actions(&inbox, cx, false);
    links_and_start(&inbox, cx, false);
}

#[gpui::test]
fn tab_activates_sources_filters_and_rows(cx: &mut TestAppContext) {
    let (inbox, cx, fixture) = mount_keyboard(cx);
    sources_and_rows(&inbox, cx, &fixture, true);
}

#[gpui::test]
fn tab_activates_pr_tabs_and_confirmation_actions(cx: &mut TestAppContext) {
    let (inbox, cx, _fixture) = mount_keyboard(cx);
    pr_tabs_and_actions(&inbox, cx, true);
}

#[gpui::test]
fn tab_activates_links_ask_and_send_to_agent(cx: &mut TestAppContext) {
    let (inbox, cx, _fixture) = mount_keyboard(cx);
    links_and_start(&inbox, cx, true);
}

fn sources_and_rows(
    inbox: &Entity<Inbox>,
    cx: &mut VisualTestContext,
    fixture: &Fixture,
    keyboard: bool,
) {
    let click: fn(&mut VisualTestContext, &str) = if keyboard { tab_click } else { click };
    let click_role_back: fn(&mut VisualTestContext, &str, &str) = if keyboard {
        |cx, role, name| shift_tab_activate(cx, role, name, "space")
    } else {
        click_role
    };
    click(cx, "GitLab");
    until(cx, "gitlab loaded", |cx| {
        !inbox.read(cx).loading
            && inbox
                .read(cx)
                .visible(cx)
                .iter()
                .all(|item| item.provider.as_str() == "gitlab")
    });
    click_role_back(cx, "Tab", "GitHub");
    until(cx, "github loaded", |cx| {
        !inbox.read(cx).loading
            && inbox
                .read(cx)
                .visible(cx)
                .iter()
                .all(|item| item.provider.as_str() == "github")
    });
    let before = fixture.calls("inbox.list").len();
    click(cx, "Refresh");
    until(cx, "refresh sent", |_| {
        fixture.calls("inbox.list").len() > before
    });
    click_role_back(cx, "TextInput", "Filter inbox");
    cx.simulate_input("no such inbox title");
    assert!(inbox.read_with(cx, |inbox, cx| inbox.visible(cx).is_empty()));
    cx.simulate_keystrokes("cmd-a backspace");
    minicode_launch::testing::render_frame(cx);
    let controls = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("reader")
            .measurements()
    });
    let filter = controls
        .iter()
        .find(|row| row.control.name == "Filter inbox" && row.control.role == "Button")
        .expect("filter menu trigger")
        .bounds
        .map(|value| value as f32);
    cx.simulate_click(
        gpui::point(
            px(filter[0] + filter[2] / 2.),
            px(filter[1] + filter[3] / 2.),
        ),
        Modifiers::none(),
    );
    assert_eq!(
        inbox.read_with(cx, |inbox, _| inbox.menu),
        Some(Menu::Filter)
    );
    cx.simulate_keystrokes("escape");
    let items = inbox.read_with(cx, |inbox, cx| inbox.visible(cx));
    assert_eq!(items.len(), 6);
    for item in items.iter().take(6) {
        minicode_launch::testing::render_frame(cx);
        let name = cx
            .update(|window, _| {
                minicode_ui::a11y::Tree::read(window)
                    .expect("reader")
                    .controls()
            })
            .into_iter()
            .find(|control| control.role == "Button" && control.name.contains(&item.title))
            .expect("inbox row")
            .name;
        click(cx, &name);
        assert_eq!(
            inbox.read_with(cx, |inbox, cx| inbox
                .selected(&inbox.visible(cx))
                .expect("selected")
                .number),
            item.number
        );
    }
}

fn select_pr(inbox: &Entity<Inbox>, cx: &mut VisualTestContext) -> Entity<detail::InboxDetail> {
    let items = inbox.read_with(cx, |inbox, cx| inbox.visible(cx));
    let pr = items
        .iter()
        .find(|item| item.kind == InboxKind::Pr)
        .expect("a PR")
        .clone();
    inbox.update(cx, |inbox, cx| inbox.select(&pr, cx));
    minicode_launch::testing::render_frame(cx);
    let detail = inbox.read_with(cx, |inbox, _| inbox.detail().expect("detail").clone());
    until(cx, "PR detail loaded", |cx| {
        detail.read(cx).details().data.is_some()
    });
    detail
}

fn pr_tabs_and_actions(inbox: &Entity<Inbox>, cx: &mut VisualTestContext, keyboard: bool) {
    let click: fn(&mut VisualTestContext, &str) = if keyboard { tab_click } else { click };
    let click_role: fn(&mut VisualTestContext, &str, &str) = if keyboard {
        |cx, role, name| tab_activate(cx, role, name, "space")
    } else {
        click_role
    };
    let click_role_back: fn(&mut VisualTestContext, &str, &str) = if keyboard {
        |cx, role, name| shift_tab_activate(cx, role, name, "space")
    } else {
        click_role
    };
    let detail = select_pr(inbox, cx);
    for (label, tab, activate) in [
        ("Code", pr::PrTab::Code, click_role),
        ("Checks", pr::PrTab::Checks, click_role),
        ("Summary", pr::PrTab::Summary, click_role_back),
    ] {
        activate(cx, "Tab", label);
        assert_eq!(
            detail.read_with(cx, |detail, _| detail.pr().expect("PR").tab),
            tab
        );
    }
    click_role_back(cx, "Button", "Convert to draft");
    let actions = detail.read_with(cx, |detail, _| {
        detail.pr().expect("PR").actions.clone().expect("actions")
    });
    assert_eq!(
        actions.read_with(cx, |actions, _| actions.confirming()),
        Some(minicode_connection::minicode_protocol::inbox::PrAction::Draft)
    );
    click(cx, "Cancel");
    assert_eq!(
        actions.read_with(cx, |actions, _| actions.confirming()),
        None
    );
    click(cx, "Merge options");
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.update(|window, _| minicode_ui::a11y::Tree::read(window)
            .expect("reader")
            .controls())
            .iter()
            .any(|control| control.name == "Squash and merge")
    );
    click(cx, "Squash and merge");
    click_role(cx, "Button", "Squash and merge");
    assert_eq!(
        actions.read_with(cx, |actions, _| actions.confirming()),
        Some(minicode_connection::minicode_protocol::inbox::PrAction::Squash)
    );
    click(cx, "Cancel");
    click_role_back(cx, "Button", "Close pull request");
    assert_eq!(
        actions.read_with(cx, |actions, _| actions.confirming()),
        Some(minicode_connection::minicode_protocol::inbox::PrAction::Close)
    );
    click(cx, "Cancel");
}

fn links_and_start(inbox: &Entity<Inbox>, cx: &mut VisualTestContext, keyboard: bool) {
    let click: fn(&mut VisualTestContext, &str) = if keyboard { tab_click } else { click };
    let click_role_back: fn(&mut VisualTestContext, &str, &str) = if keyboard {
        |cx, role, name| shift_tab_activate(cx, role, name, "space")
    } else {
        click_role
    };
    let detail = select_pr(inbox, cx);
    let pr = detail.read_with(cx, |detail, _| detail.item().clone());
    let items = inbox.read_with(cx, |inbox, cx| inbox.visible(cx));
    click(cx, "Copy branch name");
    assert_eq!(
        cx.read(|cx| cx.read_from_clipboard().expect("test clipboard").text()),
        Some("ui/sidebar-polish".into())
    );
    if !keyboard {
        click(cx, "Open Sidebar reference");
        assert_eq!(
            cx.cx.opened_url().as_deref(),
            Some("https://github.com/user-attachments/assets/inbox-demo.png")
        );
    }
    let url = detail.read_with(cx, |detail, _| detail.item().url.clone());
    click(cx, "Review on GitHub");
    assert_eq!(cx.cx.opened_url(), Some(url));
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = events.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(inbox, move |_, event: &InboxEvent, _| {
            output.borrow_mut().push(event.clone())
        })
    });
    click_role_back(cx, "Button", "Ask");
    cx.run_until_parked();
    assert!(
        events
            .borrow()
            .iter()
            .any(|event| matches!(event, InboxEvent::Ask(item) if item.number == pr.number))
    );
    let issue = items
        .iter()
        .find(|item| item.kind == InboxKind::Issue)
        .expect("issue");
    inbox.update(cx, |inbox, cx| inbox.select(issue, cx));
    minicode_launch::testing::render_frame(cx);
    click_role_back(cx, "Button", "Open on GitHub");
    assert_eq!(cx.cx.opened_url(), Some(issue.url.clone()));
    click_role_back(cx, "Button", "Send to agent");
    assert!(
        events
            .borrow()
            .iter()
            .any(|event| matches!(event, InboxEvent::Start(item) if item.number == issue.number))
    );
}

fn tab_click(cx: &mut VisualTestContext, name: &str) {
    keyboard_activate(cx, None, name, "enter", "tab");
}

#[gpui::test]
fn the_visible_inbox_comment_button_posts_the_typed_comment(cx: &mut TestAppContext) {
    let (inbox, cx, fixture) = mount(cx);
    minicode_launch::testing::render_frame(cx);
    let detail = inbox.read_with(cx, |inbox, _| inbox.detail().expect("detail").clone());
    until(cx, "comment thread loaded", |cx| {
        detail.read(cx).thread().data.is_some()
    });
    click_role(cx, "MultilineTextInput", "Comment");
    cx.simulate_input("A synthetic control audit comment");
    click_role(cx, "Button", "Comment");
    until(cx, "comment posted", |_| {
        !fixture.calls("inbox.comment").is_empty()
    });
    assert_eq!(
        fixture.calls("inbox.comment")[0]["params"]["body"],
        "A synthetic control audit comment"
    );
}

#[gpui::test]
fn the_comment_field_holds_still_while_its_comment_posts(cx: &mut TestAppContext) {
    let (inbox, cx, fixture) = mount(cx);
    minicode_launch::testing::render_frame(cx);
    let detail = inbox.read_with(cx, |inbox, _| inbox.detail().expect("detail").clone());
    until(cx, "comment thread loaded", |cx| {
        detail.read(cx).thread().data.is_some()
    });
    let faults = fixture.faults();
    faults.send(serde_json::json!({ "action": "hold", "method": "inbox.comment" }));
    click_role(cx, "MultilineTextInput", "Comment");
    cx.simulate_input("First comment");
    click_role(cx, "Button", "Comment");
    until(cx, "comment sent", |_| {
        !fixture.calls("inbox.comment").is_empty()
    });
    cx.simulate_input(" and a second thought");
    let field = detail.read_with(cx, |detail, _| detail.comment.clone());
    assert_eq!(
        field.read_with(cx, |field, _| field.text().to_owned()),
        "First comment",
        "the field takes no new text while its comment posts"
    );
    assert!(field.read_with(cx, |field, _| field.is_disabled()));
    faults.send(serde_json::json!({ "action": "release", "method": "inbox.comment" }));
    until(cx, "comment finished", |cx| !detail.read(cx).posting);
    assert_eq!(field.read_with(cx, |field, _| field.text().to_owned()), "");
    assert!(!field.read_with(cx, |field, _| field.is_disabled()));
}

#[gpui::test]
fn stress_inbox_mark_all_and_load_more_call_the_daemon_and_update_the_visible_list(
    cx: &mut TestAppContext,
) {
    let (inbox, cx, fixture) = mount_scenario(cx, "stress");
    until(cx, "unread stress items served", |cx| {
        inbox.read(cx).source_has_unseen(cx)
    });
    let before = fixture.calls("inbox.markRead").len();
    click(cx, "Mark all as read");
    until(cx, "all read sent", |_| {
        fixture.calls("inbox.markRead").len() > before
    });
    until(cx, "all unread cleared", |cx| {
        !inbox.read(cx).source_has_unseen(cx)
    });
    let before = inbox.read_with(cx, |inbox, cx| inbox.visible(cx).len());
    assert!(inbox.read_with(cx, |inbox, _| inbox.source_next().is_some()));
    inbox.update(cx, |inbox, cx| {
        inbox.list.state().scroll_to_end();
        cx.notify();
    });
    click(cx, list::LOAD_MORE);
    until(cx, "older items shown", |cx| {
        inbox.read_with(cx, |inbox, cx| inbox.visible(cx).len() > before)
    });
    assert!(
        fixture
            .calls("inbox.list")
            .iter()
            .any(|call| call["params"]["cursors"]["github"].is_string())
    );
}

#[gpui::test]
fn an_inbox_card_counts_the_threads_linked_to_its_item(cx: &mut TestAppContext) {
    let (inbox, cx, _fixture) = mount(cx);
    let item = inbox.read_with(cx, |inbox, cx| {
        inbox
            .visible(cx)
            .into_iter()
            .find(|item| item.provider.as_str() == "github")
            .expect("a GitHub item")
    });
    let linked = minicode_app_client::rules::inbox_start::linked_work_item(&item)
        .expect("a GitHub item links");
    inbox.update(cx, |inbox, cx| {
        inbox.set_linked_sessions(
            ["first", "second"]
                .into_iter()
                .map(|id| links::LinkedSession {
                    id: id.into(),
                    title: id.into(),
                    archived: false,
                    updated_at: 1,
                    linked: linked.clone(),
                })
                .collect(),
            cx,
        )
    });
    minicode_launch::testing::render_frame(cx);
    let controls = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("reader")
            .controls()
    });
    assert!(
        controls.iter().any(|control| control.role == "Button"
            && control.name.contains(&item.title)
            && control.name.contains("2 related threads")),
        "{controls:?}"
    );
}

#[gpui::test]
fn reopening_the_code_tab_retries_a_failed_diff_read(cx: &mut TestAppContext) {
    let (inbox, cx, fixture) = mount(cx);
    let pr = inbox.read_with(cx, |inbox, cx| {
        inbox
            .visible(cx)
            .into_iter()
            .find(|item| item.kind == InboxKind::Pr)
            .expect("a PR")
    });
    inbox.update(cx, |inbox, cx| inbox.select(&pr, cx));
    minicode_launch::testing::render_frame(cx);
    let detail = inbox.read_with(cx, |inbox, _| inbox.detail().expect("detail").clone());
    fixture.faults().send(serde_json::json!({
        "action": "fail", "method": "inbox.diff", "times": 1,
        "error": crate::support::mock_fault::wire_error("unavailable", "synthetic diff failure")
    }));
    click(cx, "Code");
    until(cx, "the diff read fails", |cx| {
        detail
            .read(cx)
            .pr()
            .is_some_and(|pr| pr.diff.error.is_some())
    });
    let failed = fixture.calls("inbox.diff").len();
    click(cx, "Summary");
    click(cx, "Code");
    until(cx, "the diff loads on the second visit", |cx| {
        detail
            .read(cx)
            .pr()
            .is_some_and(|pr| pr.diff.data.is_some())
    });
    assert_eq!(fixture.calls("inbox.diff").len(), failed + 1);
}

#[gpui::test]
fn tab_reaches_inbox_refresh_and_enter_refreshes(cx: &mut TestAppContext) {
    let (_inbox, cx, fixture) = mount_shell(cx);
    let before = fixture.calls("inbox.list").len();
    tab_activate(cx, "Button", "Refresh", "enter");
    until(cx, "Enter refreshes the inbox", |_| {
        fixture.calls("inbox.list").len() > before
    });
}

#[gpui::test]
fn tab_switches_sources_marks_read_and_requests_the_next_page(cx: &mut TestAppContext) {
    let (inbox, cx, fixture) = mount_shell_scenario(cx, "stress");
    for (name, source) in [
        ("GitLab", InboxSource::Gitlab),
        ("GitHub", InboxSource::Github),
    ] {
        tab_activate(cx, "Tab", name, "space");
        assert_eq!(inbox.read_with(cx, |inbox, _| inbox.source), source);
        until(cx, "source loaded", |cx| !inbox.read(cx).loading);
    }
    tab_activate(cx, "Button", "Mark all as read", "enter");
    until(cx, "read marking sent", |_| {
        !fixture.calls("inbox.markRead").is_empty()
    });
    until(cx, "read marking settled", |cx| !inbox.read(cx).marking_all);
    let before = fixture.calls("inbox.list").len();
    inbox.update(cx, |inbox, cx| {
        inbox.later = Some(LaterPages {
            key: inbox.list_key(),
            next: BTreeMap::from([("github".into(), "synthetic-next".into())]),
            ..LaterPages::default()
        });
        inbox.list.state().scroll_to(gpui::ListOffset {
            item_ix: inbox.visible(cx).len(),
            offset_in_item: px(0.),
        });
        cx.notify();
    });
    cx.update(|window, cx| window.focus(&inbox.read(cx).focus_handle(cx), cx));
    tab_activate(cx, "Button", "Load more", "space");
    until(cx, "next page requested", |_| {
        fixture.calls("inbox.list").len() > before
    });
    assert!(
        fixture
            .calls("inbox.list")
            .iter()
            .skip(before)
            .any(|frame| frame["params"]["cursors"]["github"] == "synthetic-next")
    );
}

#[gpui::test]
fn tab_opens_connect_and_each_provider_emits_its_settings_target(cx: &mut TestAppContext) {
    let (inbox, cx, fixture) = mount_shell(cx);
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = events.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&inbox, move |_, event: &InboxEvent, _| {
            output.borrow_mut().push(event.clone())
        })
    });
    inbox.update(cx, |inbox, cx| {
        inbox.connections = SourceConnections {
            github: Some(false),
            gitlab: Some(false),
        };
        cx.notify();
    });
    for source in [InboxSource::Github, InboxSource::Gitlab] {
        tab_activate(cx, "Button", list::CONNECT_LABEL, "enter");
        assert_eq!(
            inbox.read_with(cx, |inbox, _| inbox.menu),
            Some(Menu::Connect)
        );
        tab_activate(cx, "MenuItem", &menus::connect_text(source), "space");
        assert!(
            events
                .borrow()
                .contains(&InboxEvent::OpenIntegrations(source))
        );
        assert_eq!(inbox.read_with(cx, |inbox, _| inbox.menu), None);
        fixture
            .workspace()
            .update_in(cx, |workspace, window, cx| workspace.open_inbox(window, cx));
    }
}

#[gpui::test]
fn tab_restarts_and_closes_the_ask_conversation(cx: &mut TestAppContext) {
    let (inbox, cx, fixture) = mount_shell(cx);
    let item = inbox.read_with(cx, |inbox, cx| {
        inbox.detail().expect("detail").read(cx).item().clone()
    });
    tab_activate(cx, "Button", "Ask", "enter");
    until(cx, "Ask draft ready", |cx| {
        fixture.workspace().read(cx).ask_draft(&item).is_some()
    });
    let before = fixture.workspace().read_with(cx, |workspace, _| {
        workspace.ask_draft(&item).expect("Ask draft").entity_id()
    });
    shift_tab_activate(cx, "Button", discussion::RESTART, "space");
    until(cx, "Ask draft replaced", |cx| {
        fixture
            .workspace()
            .read(cx)
            .ask_draft(&item)
            .is_some_and(|draft| draft.entity_id() != before)
    });
    shift_tab_activate(cx, "Button", discussion::CLOSE, "enter");
    assert!(inbox.read_with(cx, |inbox, _| inbox.discussion().is_none()));
}

#[gpui::test]
fn tab_sends_an_issue_to_an_agent_and_opens_and_removes_its_card(cx: &mut TestAppContext) {
    let (inbox, cx, fixture) = mount_shell(cx);
    let item = inbox.read_with(cx, |inbox, _| {
        inbox
            .items
            .iter()
            .find(|item| item.kind == InboxKind::Issue)
            .expect("issue")
            .clone()
    });
    inbox.update(cx, |inbox, cx| inbox.select(&item, cx));
    tab_activate(cx, "Button", "Send to agent", "enter");
    let draft = fixture.workspace().read_with(cx, |workspace, _| {
        workspace.new_session_draft().expect("agent draft").clone()
    });
    let composer = draft.read_with(cx, |draft, _| draft.composer().clone());
    fixture.workspace().update(cx, |workspace, cx| {
        workspace
            .terminals()
            .update(cx, |terminals, cx| terminals.hide(cx))
    });
    cx.update(|window, cx| window.focus(&composer.read(cx).focus_handle(cx), cx));
    let card = composer.read_with(cx, |composer, _| {
        composer
            .inbox_draft()
            .expect("Inbox draft")
            .card
            .clone()
            .expect("card")
    });
    assert_eq!(card.url, item.url);
    tab_activate(cx, "Button", &card.open_label(), "space");
    assert_eq!(cx.cx.opened_url(), Some(item.url));
    tab_activate(cx, "Button", &card.remove_label(), "enter");
    assert!(composer.read_with(cx, |composer, _| {
        composer.inbox_draft().expect("draft").card.is_none()
    }));
}

mod traversal {
    use super::{shift_tab_activate, tab_activate};
    use gpui::{
        Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role,
        StatefulInteractiveElement, Styled, TestAppContext, Window, div,
    };
    use minicode_ui::a11y::Named;
    use minicode_ui::focus::ButtonStop;

    #[derive(Default)]
    struct Buttons {
        tabs: usize,
        activated: Vec<&'static str>,
    }

    impl Render for Buttons {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .on_key_down(cx.listener(|buttons, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "tab" {
                        buttons.tabs += 1;
                    }
                    minicode_ui::focus::traverse(event, window, cx);
                }))
                .children(["First", "Second", "Third"].map(|name| {
                    div()
                        .id(name)
                        .named(Role::Button, name)
                        .button_stop()
                        .on_click(cx.listener(move |buttons, _, _, _| {
                            buttons.activated.push(name);
                        }))
                        .child(name)
                }))
        }
    }

    #[gpui::test]
    fn activating_successive_buttons_does_not_skip_the_next_tab_stop(cx: &mut TestAppContext) {
        let (buttons, cx) = cx.add_window_view(|window, _| {
            window.activate_window();
            Buttons::default()
        });
        cx.simulate_a11y_activation();
        minicode_launch::testing::render_frame(cx);
        cx.update(|window, cx| window.focus_next(cx));
        tab_activate(cx, "Button", "Second", "enter");
        tab_activate(cx, "Button", "Third", "space");
        assert_eq!(buttons.read_with(cx, |buttons, _| buttons.tabs), 2);
        assert_eq!(
            buttons.read_with(cx, |buttons, _| buttons.activated.clone()),
            ["Second", "Third"]
        );
        tab_activate(cx, "Button", "Second", "enter");
        assert_eq!(buttons.read_with(cx, |buttons, _| buttons.tabs), 4);
        assert_eq!(
            buttons.read_with(cx, |buttons, _| buttons.activated.clone()),
            ["Second", "Third", "Second"]
        );
        shift_tab_activate(cx, "Button", "First", "space");
        assert_eq!(buttons.read_with(cx, |buttons, _| buttons.tabs), 5);
        assert_eq!(
            buttons.read_with(cx, |buttons, _| buttons.activated.clone()),
            ["Second", "Third", "Second", "First"]
        );
    }
}

#[gpui::test]
fn the_selected_card_and_the_hovered_card_below_it_keep_their_fills_inset_and_apart(
    cx: &mut TestAppContext,
) {
    let (inbox, cx, _fixture) = mount(cx);
    let (first, second) = inbox.read_with(cx, |inbox, cx| {
        let visible = inbox.visible(cx);
        (visible[0].clone(), visible[1].clone())
    });
    inbox.update(cx, |inbox, cx| inbox.select(&first, cx));
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let card = |cx: &mut VisualTestContext, item: &InboxItem| {
        let id = format!("inbox-card-{}", item_key(item));
        cx.update(|window, cx| {
            let frame = minicode_ui::locator::fresh_frame(window, cx);
            minicode_ui::locator::find(&frame, &minicode_ui::locator::Find::Id(id.clone()), None)
                .unwrap_or_else(|| panic!("{id} is drawn"))
                .bounds
        })
    };
    let lower = card(cx, &second);
    cx.simulate_mouse_move(lower.center(), None, Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let upper = card(cx, &first);
    let lower = card(cx, &second);
    let theme = cx.read(|cx| *minicode_ui::theme(cx));
    let fill_in =
        |cx: &mut VisualTestContext, fill: gpui::Hsla, row: gpui::Bounds<gpui::Pixels>| {
            cx.update(|window, _| {
                let scale = window.scale_factor();
                window
                    .painted_quads()
                    .iter()
                    .filter(|quad| quad.background.as_solid() == Some(fill))
                    .map(|quad| {
                        (
                            px(quad.bounds.origin.y.0 / scale),
                            px((quad.bounds.origin.y.0 + quad.bounds.size.height.0) / scale),
                        )
                    })
                    .find(|(top, bottom)| *top < row.bottom() && *bottom > row.top())
                    .unwrap_or_else(|| panic!("a fill over {row:?}"))
            })
        };
    let inset = minicode_ui::row_fill::ROW_FILL_INSET;
    let selected = fill_in(cx, theme.fill_selected, upper);
    let hovered = fill_in(cx, theme.fill_subtle, lower);
    assert_eq!(selected, (upper.top() + inset, upper.bottom() - inset));
    assert_eq!(hovered, (lower.top() + inset, lower.bottom() - inset));
    assert!(
        hovered.0 - selected.1 >= px(2.),
        "the fills keep at least 2 pt apart: {selected:?} then {hovered:?}"
    );
}

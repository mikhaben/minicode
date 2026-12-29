use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Entity, TestAppContext, VisualTestContext, size};
use minicode_app_client::rules::time::{format_clock, format_day_time};
use minicode_connection::minicode_protocol::git::GitHistory;
use minicode_ui::a11y::{Control, Tree};
use serde_json::json;

use super::column_tests::{fixed_now, utc_clock};
use super::*;
use minicode_app_core::testing::controls::click;
use minicode_app_core::testing::{MachineFixture as Fixture, until};

const DEMO_CWD: &str = "/Users/demo/code/minicode";
const DEMO_EMAIL: &str = "demo@example.com";
const RILEY_EMAIL: &str = "riley@example.com";
const DEMO_CHANGES: &str = "Changed 2 files +2 −2";

fn wire_error(code: &str) -> serde_json::Value {
    json!({ "code": code, "message": "synthetic failure", "retryable": false, "uncertain": false })
}

fn opened<'a>(
    fixture: &Fixture,
    cx: &'a mut TestAppContext,
) -> (Entity<HistoryGraph>, &'a mut VisualTestContext) {
    cx.update(minicode_ui::locator::start_locating);
    let machine = fixture.machine.clone();
    let (graph, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        HistoryGraph::new(machine, DEMO_CWD.into(), fixed_now, utc_clock(), cx)
    });
    cx.simulate_resize(size(px(520.), px(400.)));
    cx.simulate_a11y_activation();
    until(cx, "history loaded", |cx| {
        graph.read(cx).loaded() && graph.read(cx).rows().len() == 4
    });
    (graph, cx)
}

fn asked_emails(fixture: &Fixture) -> Vec<Vec<String>> {
    fixture
        .calls("git.commitAuthors")
        .iter()
        .map(|call| {
            serde_json::from_value(call["params"]["emails"].clone()).expect("an email list")
        })
        .collect()
}

fn controls(cx: &mut VisualTestContext) -> Vec<Control> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| {
        Tree::read(window)
            .expect("the accessibility tree")
            .controls()
    })
}

fn has(cx: &mut VisualTestContext, role: &str, name: &str) -> bool {
    controls(cx).contains(&Control::new(role, name))
}

fn fact(cx: &mut VisualTestContext, label: &str) -> Option<String> {
    controls(cx)
        .into_iter()
        .find(|control| control.role == "Group" && control.name.starts_with(&format!("{label} ")))
        .map(|control| control.name)
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> Option<gpui::Bounds<gpui::Pixels>> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector)
}

fn inside(inner: gpui::Bounds<gpui::Pixels>, outer: gpui::Bounds<gpui::Pixels>) -> bool {
    outer.contains(&inner.center())
}

fn author_bounds(cx: &mut VisualTestContext, index: usize) -> gpui::Bounds<gpui::Pixels> {
    let selector: &'static str = format!("history-author-{index}").leak();
    cx.debug_bounds(selector).expect("an author button")
}

fn click_author(cx: &mut VisualTestContext, index: usize) {
    let author = author_bounds(cx, index);
    cx.simulate_click(author.center(), gpui::Modifiers::none());
}

fn resolved(graph: &Entity<HistoryGraph>, cx: &gpui::App) -> bool {
    let graph = graph.read(cx);
    graph.known_author(&graph.rows()[0].commit).is_some()
}

fn popup_open(cx: &mut VisualTestContext) -> bool {
    drawn(cx, "history-author-popup").is_some()
}

fn show(graph: &Entity<HistoryGraph>, commits: Vec<GitCommit>, cx: &mut VisualTestContext) {
    let snapshot = super::super::resource::Snapshot {
        data: Some(GitHistory {
            head: None,
            commits,
            next: None,
        }),
        error: None,
        settled: true,
    };
    graph.update(cx, |graph, cx| graph.apply_history(&snapshot, cx));
}

fn listed(graph: &Entity<HistoryGraph>, cx: &mut VisualTestContext) -> Vec<GitCommit> {
    graph.read_with(cx, |graph, _| {
        graph.rows().iter().map(|row| row.commit.clone()).collect()
    })
}

#[gpui::test]
fn one_authors_request_per_email_set_draws_the_resolved_avatar_and_initials_for_the_rest(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened(&fixture, cx);
    until(cx, "the authors request", |_| {
        !fixture.calls("git.commitAuthors").is_empty()
    });
    assert_eq!(asked_emails(&fixture), [[DEMO_EMAIL, RILEY_EMAIL]]);
    until(cx, "the demo author resolves", |cx| resolved(&graph, cx));

    let commits = listed(&graph, cx);
    show(&graph, vec![commits[0].clone(), commits[2].clone()], cx);
    let image = (0..100)
        .find_map(|_| drawn(cx, "inbox-avatar-image"))
        .expect("the resolved author's avatar image");
    let initial = drawn(cx, "inbox-avatar-initial").expect("the unresolved author's initials");
    assert!(
        inside(image, author_bounds(cx, 0)),
        "the demo author draws the image: {image:?}"
    );
    assert!(
        inside(initial, author_bounds(cx, 1)),
        "Riley is unresolved and keeps initials: {initial:?}"
    );
    assert_eq!(
        asked_emails(&fixture).len(),
        1,
        "a changed history with the same email set asks nothing"
    );

    let reads = fixture.calls("git.history").len();
    cx.update(|_, cx| super::super::resource::index_changed(&fixture.machine, DEMO_CWD, cx));
    until(cx, "an index change re-reads the history", |_| {
        fixture.calls("git.history").len() > reads
    });
    cx.run_until_parked();
    assert_eq!(
        asked_emails(&fixture).len(),
        1,
        "an index change with an unchanged email set asks nothing"
    );

    let reads = fixture.calls("git.history").len();
    click(cx, "Refresh history");
    until(cx, "Refresh asks again", |_| {
        asked_emails(&fixture).len() == 2 && fixture.calls("git.history").len() > reads
    });
    cx.run_until_parked();
    assert_eq!(asked_emails(&fixture).len(), 2, "Refresh asks exactly once");

    let mut commits = listed(&graph, cx);
    commits[1].author_email = "sam@example.com".into();
    show(&graph, commits, cx);
    until(cx, "a changed email set asks once", |_| {
        asked_emails(&fixture).len() == 3
    });
    assert_eq!(asked_emails(&fixture)[2], [DEMO_EMAIL, "sam@example.com"]);
}

#[gpui::test]
fn a_failed_authors_request_leaves_initials_and_draws_no_error(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened(&fixture, cx);
    until(cx, "the demo author resolves", |cx| resolved(&graph, cx));
    fixture.faults().send(json!({
        "action": "fail",
        "method": "git.commitAuthors",
        "error": wire_error("not_found"),
    }));
    let demo = listed(&graph, cx)[0].clone();
    show(&graph, vec![demo], cx);
    until(cx, "the failed answer", |cx| !resolved(&graph, cx));
    assert_eq!(
        asked_emails(&fixture),
        [vec![DEMO_EMAIL, RILEY_EMAIL], vec![DEMO_EMAIL]]
    );
    assert!(drawn(cx, "inbox-avatar-image").is_none());
    let initial = drawn(cx, "inbox-avatar-initial").expect("the demo author's initials");
    assert!(inside(initial, author_bounds(cx, 0)));
    assert!(graph.read_with(cx, |graph, _| graph.error().is_none()));
    let alerts: Vec<Control> = controls(cx)
        .into_iter()
        .filter(|control| control.role == "Alert")
        .collect();
    assert!(alerts.is_empty(), "{alerts:?}");
}

#[gpui::test]
fn the_author_popup_opens_no_commit_counts_each_commit_and_escape_returns_focus(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened(&fixture, cx);
    graph.update(cx, |graph, cx| graph.set_branch(Some("main".into()), cx));
    let events = Rc::new(RefCell::new(Vec::new()));
    let output = events.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&graph, move |_, event: &HistoryEvent, _| {
            output.borrow_mut().push(event.clone())
        })
    });
    let commits: Vec<GitCommit> = graph.read_with(cx, |graph, _| {
        graph.rows().iter().map(|row| row.commit.clone()).collect()
    });
    let faults = fixture.faults();

    faults.send(json!({ "action": "hold", "method": "git.commitFiles" }));
    click_author(cx, 0);
    assert!(popup_open(cx), "a click on the author opens the popup");
    assert!(events.borrow().is_empty(), "{:?}", events.borrow());
    assert!(has(cx, "Dialog", "Demo Developer"));
    assert_eq!(fact(cx, "Changed").as_deref(), Some("Changed …"));
    assert_eq!(fact(cx, "Commit").as_deref(), Some("Commit aaaaaaa"));
    assert_eq!(fact(cx, "Branch").as_deref(), Some("Branch main"));
    let clock = utc_clock();
    let moment = format_day_time(
        commits[0].timestamp * 1000,
        fixed_now(),
        clock.format,
        &clock.tz,
        clock.text.as_ref(),
    );
    assert!(
        moment.contains(&format_clock(
            commits[0].timestamp * 1000,
            clock.format,
            &clock.tz,
            clock.text.as_ref()
        )),
        "the Committed row names the commit's clock time: {moment}"
    );
    assert_eq!(fact(cx, "Committed"), Some(format!("Committed {moment}")));
    assert!(drawn(cx, "history-author-login").is_some());
    faults.send(json!({ "action": "release", "method": "git.commitFiles" }));
    until(cx, "the first commit's numbers", |cx| {
        graph
            .read(cx)
            .changed(&commits[0].sha)
            .is_some_and(|changed| matches!(changed, author_popup::Changed::Counted { .. }))
    });
    assert_eq!(fact(cx, "Changed").as_deref(), Some(DEMO_CHANGES));

    cx.simulate_keystrokes("escape");
    assert!(!popup_open(cx), "Escape closes the popup");
    let focused = cx.update(|window, _| Tree::read(window).and_then(|tree| tree.focused()));
    assert_eq!(
        focused,
        Some(Control::new("Button", "Demo Developer, commit author"))
    );

    faults.send(json!({
        "action": "hold",
        "method": "git.commitFiles",
        "match": { "sha": commits[2].sha },
    }));
    click_author(cx, 2);
    assert!(has(cx, "Dialog", "Riley Reviewer"));
    assert_eq!(
        fact(cx, "Changed").as_deref(),
        Some("Changed …"),
        "the second commit never shows the first commit's numbers"
    );
    assert!(
        drawn(cx, "history-author-login").is_none(),
        "an unresolved author has no login line"
    );
    faults.send(json!({ "action": "release", "method": "git.commitFiles" }));
    until(cx, "the second commit's numbers", |cx| {
        graph
            .read(cx)
            .changed(&commits[2].sha)
            .is_some_and(|changed| matches!(changed, author_popup::Changed::Counted { .. }))
    });
    assert_eq!(fact(cx, "Changed").as_deref(), Some(DEMO_CHANGES));
    cx.simulate_keystrokes("escape");

    faults.send(json!({
        "action": "fail",
        "method": "git.commitFiles",
        "match": { "sha": commits[3].sha },
        "error": wire_error("unavailable"),
    }));
    click_author(cx, 3);
    until(cx, "the failed count", |cx| {
        graph.read(cx).changed(&commits[3].sha) == Some(author_popup::Changed::Unavailable)
    });
    assert_eq!(fact(cx, "Changed").as_deref(), Some("Changed Unavailable"));
    graph.update(cx, |graph, cx| graph.set_branch(None, cx));
    assert!(popup_open(cx));
    assert_eq!(
        fact(cx, "Branch"),
        None,
        "a detached HEAD has no Branch row"
    );
    assert!(events.borrow().is_empty(), "{:?}", events.borrow());
}

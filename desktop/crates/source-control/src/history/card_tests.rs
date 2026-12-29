use gpui::{Entity, TestAppContext, VisualTestContext, size};
use minicode_connection::minicode_protocol::git::{GitCommitDetails, GitCommitter};
use minicode_ui::a11y::Tree;
use serde_json::json;

use super::column_tests::{fixed_now, utc_clock};
use super::commit_card::Details;
use super::*;
use minicode_app_core::testing::controls::click;
use minicode_app_core::testing::{MachineFixture as Fixture, until};

const DEMO_CWD: &str = "/Users/demo/code/minicode";
const MERGE_ROW: usize = 0;
const DOCUMENTED_ROW: usize = 2;
const DEMO_BODY_END: &str = "Co-authored-by: Demo Developer <demo@example.com>";
const ABOUT_MAX: f32 = 260.;
const SHORT_WINDOW: f32 = 260.;
const TALL_WINDOW: f32 = 720.;
const SHORT_PANE: f32 = 320.;
const WINDOW_WIDTH: f32 = 520.;
const PANEL_WIDTH: f32 = 288.;
const LONG_TITLE_CHARS: usize = 600;
const FACTS: [&str; 5] = ["Commit", "Changed", "Committed", "Committed by", "Branch"];

fn opened<'a>(
    fixture: &Fixture,
    height: f32,
    cx: &'a mut TestAppContext,
) -> (Entity<HistoryGraph>, &'a mut VisualTestContext) {
    opened_in(fixture, WINDOW_WIDTH, height, cx)
}

fn opened_in<'a>(
    fixture: &Fixture,
    width: f32,
    height: f32,
    cx: &'a mut TestAppContext,
) -> (Entity<HistoryGraph>, &'a mut VisualTestContext) {
    cx.update(minicode_ui::locator::start_locating);
    let machine = fixture.machine.clone();
    let (graph, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        HistoryGraph::new(machine, DEMO_CWD.into(), fixed_now, utc_clock(), cx)
    });
    cx.simulate_resize(size(px(width), px(height)));
    cx.simulate_a11y_activation();
    until(cx, "history loaded", |cx| {
        graph.read(cx).loaded() && graph.read(cx).rows().len() == 4
    });
    graph.update(cx, |graph, cx| graph.set_branch(Some("main".into()), cx));
    (graph, cx)
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> Option<gpui::Bounds<gpui::Pixels>> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector)
}

fn open_card(graph: &Entity<HistoryGraph>, row: usize, cx: &mut VisualTestContext) -> String {
    let sha = graph.read_with(cx, |graph, _| graph.rows()[row].commit.sha.clone());
    let selector: &'static str = format!("history-author-{row}").leak();
    let author = drawn(cx, selector).expect("the author button");
    cx.simulate_click(author.center(), gpui::Modifiers::none());
    until(cx, "the card's details", |cx| {
        !matches!(graph.read(cx).details(&sha), None | Some(Details::Reading))
    });
    sha
}

fn facts(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| {
        Tree::read(window)
            .expect("the accessibility tree")
            .controls()
            .into_iter()
            .filter(|control| control.role == "Group")
            .map(|control| control.name)
            .collect()
    })
}

fn has_control(cx: &mut VisualTestContext, role: &str, name: &str) -> bool {
    cx.update(|window, _| {
        Tree::read(window)
            .expect("the accessibility tree")
            .controls()
            .contains(&minicode_ui::a11y::Control::new(role, name))
    })
}

#[gpui::test]
fn the_card_shows_the_body_labels_email_and_another_committer(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened(&fixture, TALL_WINDOW, cx);
    let sha = open_card(&graph, DOCUMENTED_ROW, cx);
    let Some(Details::Read(details)) = graph.read_with(cx, |graph, _| graph.details(&sha).cloned())
    else {
        panic!("the demo commit's details did not arrive");
    };
    assert!(details.body.ends_with(DEMO_BODY_END), "{details:?}");
    assert!(
        drawn(cx, "history-author-title").is_some(),
        "the full title is missing"
    );
    let body = drawn(cx, "history-author-body").expect("the body");
    assert!(
        body.size.height > px(30.),
        "the body's lines collapsed into one: {body:?}"
    );
    assert!(
        drawn(cx, "history-author-email").is_some(),
        "the author's email is missing"
    );
    for slot in 0..3 {
        let selector: &'static str = format!("history-author-label-{slot}").leak();
        assert!(
            drawn(cx, selector).is_some(),
            "label {slot} is missing from the card"
        );
    }
    assert!(has_control(cx, "Image", "Tag v0.2.0"));
    assert!(has_control(cx, "Image", "Remote branch origin/review"));
    let facts = facts(cx);
    assert!(
        facts.contains(&"Committed by Demo Developer".to_owned()),
        "no Committed by row for a commit another person committed: {facts:?}"
    );
    assert_eq!(
        fixture.calls("git.commitDetails").len(),
        1,
        "the card asked for its details more than once"
    );
    graph.update(cx, |graph, cx| graph.close_author(cx));
    open_card(&graph, DOCUMENTED_ROW, cx);
    assert_eq!(
        fixture.calls("git.commitDetails").len(),
        1,
        "reopening the card read the details again"
    );
}

#[gpui::test]
fn a_title_only_commit_by_its_author_shows_no_body_and_no_committed_by(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened(&fixture, 400., cx);
    open_card(&graph, MERGE_ROW, cx);
    assert!(drawn(cx, "history-author-title").is_some());
    assert!(
        drawn(cx, "history-author-body").is_none(),
        "an empty body drew a placeholder"
    );
    let facts = facts(cx);
    assert!(
        !facts.iter().any(|fact| fact.starts_with("Committed by")),
        "the author who committed their own commit is named twice: {facts:?}"
    );
}

fn fail_details(fixture: &Fixture, code: &str, reason: Option<&str>, message: &str) {
    let mut error =
        json!({ "code": code, "message": message, "retryable": false, "uncertain": false });
    if let Some(reason) = reason {
        error["reason"] = json!(reason);
    }
    fixture.faults().send(json!({
        "action": "fail",
        "method": "git.commitDetails",
        "error": error,
    }));
}

fn card_after_failure(
    graph: &Entity<HistoryGraph>,
    row: usize,
    cx: &mut VisualTestContext,
) -> (Option<Details>, bool, Vec<String>) {
    graph.update(cx, |graph, cx| graph.close_author(cx));
    let sha = open_card(graph, row, cx);
    assert!(
        drawn(cx, "history-author-title").is_some(),
        "the row's title left the card"
    );
    assert!(drawn(cx, "history-author-body").is_none());
    let details = graph.read_with(cx, |graph, _| graph.details(&sha).cloned());
    let quiet = drawn(cx, "history-author-unavailable").is_some();
    (details, quiet, facts(cx))
}

#[gpui::test]
fn a_daemon_without_the_method_leaves_the_card_without_body_or_error(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened(&fixture, 400., cx);
    for (row, reason) in [(DOCUMENTED_ROW, None), (MERGE_ROW, Some("unknown_method"))] {
        fail_details(
            &fixture,
            "not_found",
            reason,
            "Unknown method git.commitDetails",
        );
        let (details, quiet, facts) = card_after_failure(&graph, row, cx);
        assert_eq!(details, Some(Details::Unsupported), "{reason:?}");
        assert!(!quiet, "{reason:?}: an old daemon's card said Unavailable");
        assert!(
            !facts.iter().any(|fact| fact.starts_with("Committed by")),
            "{facts:?}"
        );
        assert!(
            facts.iter().any(|fact| fact.starts_with("Changed")),
            "the old daemon's card lost its counts: {facts:?}"
        );
        assert!(
            !facts.iter().any(|fact| fact.contains("Unknown method")),
            "the card showed the old daemon's error: {facts:?}"
        );
    }
}

#[gpui::test]
fn an_unknown_commit_or_a_failed_read_shows_one_quiet_unavailable_line(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened(&fixture, TALL_WINDOW, cx);
    for (row, code, reason, message) in [
        (
            DOCUMENTED_ROW,
            "not_found",
            Some("commit_not_found"),
            "Unknown commit",
        ),
        (
            MERGE_ROW,
            "internal",
            None,
            "fatal: synthetic object read failure",
        ),
    ] {
        fail_details(&fixture, code, reason, message);
        let (details, quiet, facts) = card_after_failure(&graph, row, cx);
        assert_eq!(details, Some(Details::Unavailable), "{code} {reason:?}");
        assert!(quiet, "{code} {reason:?}: the failed read was not told");
        assert!(
            !facts.iter().any(|fact| fact.contains(message)),
            "the card showed the daemon's message: {facts:?}"
        );
    }
}

#[gpui::test]
fn copy_puts_the_full_commit_id_on_the_clipboard_and_says_copied(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened(&fixture, 400., cx);
    let sha = open_card(&graph, DOCUMENTED_ROW, cx);
    click(cx, "Copy commit id");
    assert_eq!(
        cx.read(|cx| cx.read_from_clipboard().expect("test clipboard").text()),
        Some(sha),
        "the copy control did not copy the full commit id"
    );
    assert!(has_control(cx, "Button", "Copied"), "no copied feedback");
    cx.executor()
        .advance_clock(minicode_app_core::controls::COPIED_FOR);
    cx.run_until_parked();
    assert!(
        drawn(cx, "history-author-popup").is_some(),
        "copying closed the card"
    );
    assert!(
        has_control(cx, "Button", "Copy commit id"),
        "the feedback never ended"
    );
}

#[gpui::test]
fn a_cut_body_says_so_and_a_long_body_scrolls_inside_a_card_no_taller_than_the_pane(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened(&fixture, SHORT_WINDOW, cx);
    let sha = graph.read_with(cx, |graph, _| {
        graph.rows()[DOCUMENTED_ROW].commit.sha.clone()
    });
    let body = (1..=60)
        .map(|line| format!("Line {line} of a long message."))
        .collect::<Vec<_>>()
        .join("\n");
    graph.update(cx, |graph, _| {
        graph.popup.details.insert(
            sha.clone(),
            Details::Read(GitCommitDetails {
                body,
                truncated: true,
                committer: GitCommitter {
                    name: "Riley Reviewer".into(),
                    email: "riley@example.com".into(),
                    timestamp: 0,
                },
            }),
        );
    });
    open_card(&graph, DOCUMENTED_ROW, cx);
    assert!(
        drawn(cx, "history-author-body-cut").is_some(),
        "a cut body did not say so"
    );
    let about = drawn(cx, "history-author-about").expect("the scrolling area");
    assert!(
        about.size.height <= px(ABOUT_MAX + 0.5),
        "the scrolling area grew past its bound: {about:?}"
    );
    let card = drawn(cx, "history-author-popup").expect("the card");
    assert!(
        card.size.height <= px(SHORT_WINDOW),
        "the card is taller than the pane: {card:?}"
    );
    assert!(
        drawn(cx, "history-author-title").is_some(),
        "the title gave way to the body"
    );
}

pub(super) fn long_title() -> String {
    let sentence =
        "Rework how the reader pages through history so a long squash keeps every detail ";
    sentence
        .repeat(LONG_TITLE_CHARS / sentence.len() + 1)
        .chars()
        .take(LONG_TITLE_CHARS)
        .collect()
}

fn card_with_long_title(width: f32, height: f32, cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened_in(&fixture, width, height, cx);
    graph.update(cx, |graph, cx| {
        graph.rows[DOCUMENTED_ROW].commit.subject = long_title();
        cx.notify();
    });
    open_card(&graph, DOCUMENTED_ROW, cx);
    let card = drawn(cx, "history-author-popup").expect("the card");
    let margin = minicode_ui::popover::DEFAULT_VIEWPORT_MARGIN;
    assert!(
        card.top() >= margin - px(0.5) && card.bottom() <= px(height) - margin + px(0.5),
        "{width}x{height}: the card left the pane's margins: {card:?}"
    );
    let inside = |part: gpui::Bounds<gpui::Pixels>| {
        part.top() >= card.top() - px(0.5) && part.bottom() <= card.bottom() + px(0.5)
    };
    for label in FACTS {
        let selector: &'static str = format!("history-author-fact-{label}").leak();
        let fact = drawn(cx, selector).unwrap_or_else(|| panic!("the {label} row"));
        assert!(
            inside(fact),
            "{width}x{height}: the {label} row left the card: {fact:?} in {card:?}"
        );
    }
    let copy = drawn(cx, "history-author-copy").expect("the copy control");
    assert!(
        inside(copy),
        "{width}x{height}: the copy control left the card: {copy:?} in {card:?}"
    );
    let title = drawn(cx, "history-author-title").expect("the title");
    let about = drawn(cx, "history-author-about").expect("the scrolling area");
    assert!(
        title.size.height > about.size.height,
        "{width}x{height}: the long title did not scroll inside its area: {title:?} in {about:?}"
    );
}

#[gpui::test]
fn a_long_title_scrolls_and_keeps_every_fact_in_the_panel(cx: &mut TestAppContext) {
    card_with_long_title(PANEL_WIDTH, TALL_WINDOW, cx);
}

#[gpui::test]
fn a_long_title_keeps_every_fact_in_a_short_pane(cx: &mut TestAppContext) {
    card_with_long_title(PANEL_WIDTH, SHORT_PANE, cx);
}

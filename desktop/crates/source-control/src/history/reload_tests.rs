use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Entity, Subscription, TestAppContext, VisualTestContext, point, size};
use minicode_connection::minicode_protocol::git::{
    GitBranchParams, GitCommitMessageParams, GitCommitMethod, GitCreateBranchMethod, GitFileParams,
    GitHistory, GitHistoryCursor, GitHistoryMethod, GitHistoryParams, GitStageFileMethod,
};
use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
use serde_json::json;

use super::column_tests::{commit, fixed_now, utc_clock};
use super::*;
use minicode_app_core::testing::controls::click;
use minicode_app_core::testing::support::mock_fault::FaultControl;
use minicode_app_core::testing::{MachineFixture as Fixture, until};

const DEMO_CWD: &str = "/Users/demo/code/minicode";
const DEMO_WORKTREE: &str = "/Users/demo/code/minicode-worktrees/sidebar-polish";
const FIRST_PAGE: u32 = 2;
const WHOLE: u32 = 500;
const READER_HEIGHT: f32 = 92.;
const READER_OFFSET: f32 = 50.;
const TOP_ROW: usize = 1;

fn history(faults: &FaultControl, limit: u32) -> GitHistory {
    faults.call::<GitHistoryMethod>(GitHistoryParams {
        cwd: DEMO_CWD.into(),
        limit: Some(limit),
        after: None,
    })
}

fn listed(faults: &FaultControl) -> usize {
    history(faults, WHOLE).commits.len()
}

fn land(faults: &FaultControl, tag: &str) -> String {
    let relative = format!("landed-{tag}.txt");
    faults.call::<FilesWriteText>(WriteTextParams {
        path: format!("{DEMO_CWD}/{relative}"),
        content: format!("{tag}\n"),
        expected: None,
    });
    faults.call::<GitStageFileMethod>(GitFileParams {
        cwd: DEMO_CWD.into(),
        relative,
    });
    faults.call::<GitCommitMethod>(GitCommitMessageParams {
        cwd: DEMO_CWD.into(),
        message: format!("Landed {tag}"),
        amend: false,
    });
    history(faults, 1).head.expect("the new HEAD")
}

fn land_many(faults: &FaultControl, prefix: &str, count: usize) {
    for index in 0..count {
        land(faults, &format!("{prefix}-{index}"));
    }
}

fn show(graph: &Entity<HistoryGraph>, history: GitHistory, cx: &mut VisualTestContext) {
    let snapshot = super::super::resource::Snapshot {
        data: Some(history),
        error: None,
        settled: true,
    };
    graph.update(cx, |graph, cx| graph.apply_history(&snapshot, cx));
}

fn shas(graph: &Entity<HistoryGraph>, cx: &mut VisualTestContext) -> Vec<String> {
    graph.read_with(cx, |graph, _| {
        graph
            .rows()
            .iter()
            .map(|row| row.commit.sha.clone())
            .collect()
    })
}

fn title_top(
    graph: &Entity<HistoryGraph>,
    sha: &str,
    cx: &mut VisualTestContext,
) -> Option<gpui::Pixels> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let index = shas(graph, cx).iter().position(|listed| listed == sha)?;
    let selector: &'static str = format!("history-title-{index}").leak();
    cx.debug_bounds(selector).map(|bounds| bounds.top())
}

fn offset(graph: &Entity<HistoryGraph>, cx: &mut VisualTestContext) -> gpui::Pixels {
    graph.read_with(cx, |graph, _| {
        graph.scroll.0.borrow().base_handle.offset().y
    })
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector).is_some()
}

fn row_counts(
    graph: &Entity<HistoryGraph>,
    cx: &mut VisualTestContext,
) -> (Rc<RefCell<Vec<usize>>>, Subscription) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let out = seen.clone();
    let subscription = cx.update(|_, cx| {
        cx.observe(graph, move |graph, cx| {
            let count = graph.read(cx).rows().len();
            let mut seen = out.borrow_mut();
            if seen.last() != Some(&count) {
                seen.push(count);
            }
        })
    });
    (seen, subscription)
}

fn opened<'a>(
    fixture: &Fixture,
    faults: &FaultControl,
    cx: &'a mut TestAppContext,
) -> (Entity<HistoryGraph>, &'a mut VisualTestContext) {
    let machine = fixture.machine.clone();
    let commits = listed(faults);
    let (graph, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        HistoryGraph::new(machine, DEMO_CWD.into(), fixed_now, utc_clock(), cx)
    });
    cx.simulate_resize(size(px(520.), px(400.)));
    cx.simulate_a11y_activation();
    until(cx, "history loaded", |cx| {
        graph.read(cx).loaded() && graph.read(cx).rows().len() == commits
    });
    graph.update(cx, |graph, _| graph._loading = None);
    (graph, cx)
}

fn scroll_to(graph: &Entity<HistoryGraph>, offset: f32, cx: &mut VisualTestContext) {
    cx.simulate_resize(size(px(520.), px(READER_HEIGHT)));
    graph.update(cx, |graph, cx| {
        graph
            .scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(-offset)));
        cx.notify();
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn read_every_page(
    graph: &Entity<HistoryGraph>,
    faults: &FaultControl,
    first_page: u32,
    cx: &mut VisualTestContext,
) {
    let commits = listed(faults);
    show(graph, history(faults, first_page), cx);
    until(cx, "every page held", |cx| {
        let graph = graph.read(cx);
        graph.rows().len() == commits && !graph.pages.loading() && graph.pages.next.is_none()
    });
}

fn deep_reader<'a>(
    fixture: &Fixture,
    faults: &FaultControl,
    at: f32,
    cx: &'a mut TestAppContext,
) -> (Entity<HistoryGraph>, &'a mut VisualTestContext) {
    let (graph, cx) = opened(fixture, faults, cx);
    read_every_page(&graph, faults, FIRST_PAGE, cx);
    scroll_to(&graph, at, cx);
    (graph, cx)
}

#[gpui::test]
fn a_deep_reader_keeps_their_top_commit_in_place_when_a_commit_lands(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    let (graph, cx) = deep_reader(&fixture, &faults, READER_OFFSET, cx);
    let before = shas(&graph, cx);
    let anchor = before[TOP_ROW].clone();
    let top = title_top(&graph, &anchor, cx);
    let landed = land(&faults, "while-reading");
    let newer = history(&faults, FIRST_PAGE);
    faults.send(json!({ "action": "hold", "method": "git.history" }));
    show(&graph, newer, cx);
    cx.run_until_parked();
    assert_eq!(
        shas(&graph, cx),
        before,
        "the rows changed before the deeper pages arrived"
    );
    faults.send(json!({ "action": "release", "method": "git.history" }));
    until(cx, "the reloaded depth", |cx| {
        graph.read(cx).rows().len() == before.len() + 1
    });
    let after = shas(&graph, cx);
    assert_eq!(after[0], landed);
    assert_eq!(after[1..], before[..]);
    assert_eq!(
        title_top(&graph, &anchor, cx),
        top,
        "the commit at the top of the reader's view moved on screen"
    );
}

#[gpui::test]
fn a_reader_at_the_top_sees_a_landed_commit_at_once(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    let (graph, cx) = deep_reader(&fixture, &faults, 0., cx);
    let landed = land(&faults, "at-the-top");
    let newer = history(&faults, FIRST_PAGE);
    faults.send(json!({ "action": "hold", "method": "git.history" }));
    show(&graph, newer, cx);
    cx.run_until_parked();
    assert_eq!(
        shas(&graph, cx).first(),
        Some(&landed),
        "a reader at the top waited for the held pages before seeing the new commit"
    );
    assert_eq!(
        offset(&graph, cx),
        px(0.),
        "a reader at the top was kept on the old top commit"
    );
    assert!(drawn(cx, "history-title-0"));
}

#[gpui::test]
fn a_bulk_arrival_keeps_a_deep_reader_on_their_commit(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    land_many(&faults, "before", 4);
    let (graph, cx) = deep_reader(&fixture, &faults, READER_OFFSET, cx);
    let before = shas(&graph, cx);
    let anchor = before[TOP_ROW].clone();
    let top = title_top(&graph, &anchor, cx);
    assert!(top.is_some());
    land_many(&faults, "bulk", before.len());
    show(&graph, history(&faults, FIRST_PAGE), cx);
    until(cx, "the reloaded list", |cx| {
        graph.read(cx).rows().len() == 2 * before.len()
    });
    assert_eq!(
        title_top(&graph, &anchor, cx),
        top,
        "an arrival larger than the reader's distance to the end moved them onto other commits"
    );
}

#[gpui::test]
fn a_reload_that_never_finds_its_anchor_stops_at_twice_the_held_depth(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    land_many(&faults, "deep", 14);
    let (graph, cx) = opened(&fixture, &faults, cx);
    let held: Vec<GitCommit> = (0..8)
        .map(|index| {
            let parents = [format!("s{:07}", index + 1)];
            let parents: Vec<&str> = parents.iter().map(String::as_str).collect();
            commit(
                &format!("s{index:07}"),
                &parents,
                "Maya Chen",
                60,
                "Rewritten away",
                &[],
            )
        })
        .collect();
    graph.update(cx, |graph, _| {
        graph.pages = pages::Pages::starting_at(&GitHistory {
            head: None,
            commits: held[..2].to_vec(),
            next: Some(GitHistoryCursor {
                tips: vec!["s0000000".into()],
                skip: 2,
            }),
        });
        graph.pages.next = None;
        graph.set_commits(held.clone());
    });
    scroll_to(&graph, READER_OFFSET, cx);
    let (counts, _observing) = row_counts(&graph, cx);
    show(&graph, history(&faults, FIRST_PAGE), cx);
    until(cx, "the swap", |cx| {
        graph.read(cx).rows().len() != held.len()
    });
    assert_eq!(
        counts.borrow().iter().find(|count| **count != held.len()),
        Some(&(2 * held.len())),
        "the reload stopped elsewhere than twice the {} rows held: {:?}",
        held.len(),
        counts.borrow()
    );
    assert!(
        drawn(cx, "history-row-1"),
        "the clamped list draws its rows"
    );
}

#[gpui::test]
fn refresh_reads_the_held_pages_again(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    let (graph, cx) = opened(&fixture, &faults, cx);
    read_every_page(&graph, &faults, 1, cx);
    faults.call::<GitCreateBranchMethod>(GitBranchParams {
        cwd: DEMO_WORKTREE.into(),
        name: "refresh-proof".into(),
    });
    let has_ref = |graph: &HistoryGraph| {
        graph.rows()[1]
            .commit
            .refs
            .iter()
            .any(|graph_ref| graph_ref.name == "refresh-proof")
    };
    assert!(!graph.read_with(cx, |graph, _| has_ref(graph)));
    click(cx, "Refresh history");
    until(cx, "the held page read again", |cx| has_ref(graph.read(cx)));
}

#[gpui::test]
fn a_reload_superseded_by_a_newer_first_page_never_swaps_in(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    let (graph, cx) = deep_reader(&fixture, &faults, READER_OFFSET, cx);
    let before = shas(&graph, cx);
    let first = land(&faults, "first");
    let older = history(&faults, FIRST_PAGE);
    let second = land(&faults, "second");
    let newer = history(&faults, WHOLE);
    assert!(newer.next.is_none());
    faults.send(json!({ "action": "hold", "method": "git.history" }));
    show(&graph, older, cx);
    cx.run_until_parked();
    assert_eq!(
        shas(&graph, cx),
        before,
        "the older reload swapped in early"
    );
    show(&graph, newer, cx);
    until(cx, "the newer first page", |cx| {
        graph.read(cx).rows().len() == before.len() + 2
    });
    faults.send(json!({ "action": "release", "method": "git.history" }));
    cx.run_until_parked();
    let after = shas(&graph, cx);
    assert_eq!(after[..2], [second, first]);
    assert_eq!(
        after.len(),
        before.len() + 2,
        "the superseded reload swapped in over the newer one: {after:?}"
    );
}

#[gpui::test]
fn a_failed_reload_keeps_the_rows_and_retry_reloads_once(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    let (graph, cx) = deep_reader(&fixture, &faults, READER_OFFSET, cx);
    let before = shas(&graph, cx);
    let landed = land(&faults, "while-reading");
    let newer = history(&faults, FIRST_PAGE);
    faults.send(json!({
        "action": "fail",
        "method": "git.history",
        "error": { "code": "unavailable", "message": "synthetic reload failure", "retryable": true, "uncertain": false },
    }));
    show(&graph, newer, cx);
    until(cx, "the failed reload", |cx| {
        graph.read(cx).pages.error.is_some()
    });
    assert_eq!(shas(&graph, cx), before, "a failed reload dropped the rows");
    let asked = fixture.calls("git.history").len();
    cx.run_until_parked();
    assert_eq!(
        fixture.calls("git.history").len(),
        asked,
        "a failed reload asks again without Retry"
    );
    graph.update(cx, |graph, cx| {
        graph
            .scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(-1000.)));
        cx.notify();
    });
    assert!(drawn(cx, "history-page-error"));
    click(cx, "Retry");
    until(cx, "the retried reload", |cx| {
        graph.read(cx).rows().len() == before.len() + 1
    });
    assert_eq!(shas(&graph, cx)[0], landed);
    assert!(!drawn(cx, "history-page-error"));
}

#[gpui::test]
fn a_rewritten_history_without_the_anchor_commit_clamps_the_reader(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    let (graph, cx) = deep_reader(&fixture, &faults, READER_OFFSET, cx);
    let mut rewritten = commit("f0000000", &[], "Maya Chen", 60, "Rewritten root", &[]);
    rewritten.head = true;
    show(
        &graph,
        GitHistory {
            head: Some(rewritten.sha.clone()),
            commits: vec![rewritten.clone()],
            next: None,
        },
        cx,
    );
    until(cx, "the rewritten history", |cx| {
        graph.read(cx).rows().len() == 1
    });
    assert_eq!(shas(&graph, cx), [rewritten.sha]);
    assert!(drawn(cx, "history-row-0"), "the clamped list draws its row");
}

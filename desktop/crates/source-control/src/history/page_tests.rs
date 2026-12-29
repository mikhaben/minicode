use gpui::{Entity, TestAppContext, VisualTestContext, size};
use minicode_connection::minicode_protocol::git::{GitHistory, GitHistoryCursor};
use serde_json::json;

use super::column_tests::{commit, fixed_now, utc_clock};
use super::*;
use minicode_app_core::testing::controls::click;
use minicode_app_core::testing::{MachineFixture as Fixture, until};

const DEMO_CWD: &str = "/Users/demo/code/minicode";
const SHOWN_FIRST: usize = 2;

fn opened<'a>(
    fixture: &Fixture,
    cx: &'a mut TestAppContext,
) -> (Entity<HistoryGraph>, &'a mut VisualTestContext) {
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

fn shas(graph: &Entity<HistoryGraph>, cx: &mut VisualTestContext) -> Vec<String> {
    graph.read_with(cx, |graph, _| {
        graph
            .rows()
            .iter()
            .map(|row| row.commit.sha.clone())
            .collect()
    })
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector).is_some()
}

fn cursor(demo: &[String]) -> GitHistoryCursor {
    GitHistoryCursor {
        tips: vec![demo[0].clone()],
        skip: SHOWN_FIRST as u32,
    }
}

fn show_first_page(graph: &Entity<HistoryGraph>, demo: &[String], cx: &mut VisualTestContext) {
    let commits = graph.read_with(cx, |graph, _| {
        graph.rows()[..SHOWN_FIRST]
            .iter()
            .map(|row| row.commit.clone())
            .collect()
    });
    let snapshot = super::super::resource::Snapshot {
        data: Some(GitHistory {
            head: Some(demo[0].clone()),
            commits,
            next: Some(cursor(demo)),
        }),
        error: None,
        settled: true,
    };
    graph.update(cx, |graph, cx| {
        graph._loading = None;
        graph.apply_history(&snapshot, cx);
    });
}

fn page_requests(fixture: &Fixture) -> Vec<serde_json::Value> {
    fixture
        .calls("git.history")
        .into_iter()
        .map(|call| call["params"].clone())
        .filter(|params| params.get("after").is_some())
        .collect()
}

#[gpui::test]
fn nearing_the_end_loads_the_next_page_below_the_rows_it_holds_and_keeps_selection_and_card(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened(&fixture, cx);
    let demo = shas(&graph, cx);
    let faults = fixture.faults();
    faults.send(json!({ "action": "hold", "method": "git.history" }));
    show_first_page(&graph, &demo, cx);
    graph.update(cx, |graph, cx| {
        graph.set_selected(Some(demo[1].clone()), cx);
        graph.toggle_author(&demo[0], cx);
    });
    until(cx, "the page request", |_| {
        !page_requests(&fixture).is_empty()
    });
    assert!(
        drawn(cx, "history-page-loading"),
        "a quiet loading row ends the list while the page is on its way"
    );
    assert_eq!(shas(&graph, cx), demo[..SHOWN_FIRST]);
    faults.send(json!({ "action": "release", "method": "git.history" }));
    until(cx, "the appended page", |cx| {
        graph.read(cx).rows().len() == 4
    });
    assert_eq!(
        shas(&graph, cx),
        demo,
        "the page repeats, skips or reorders commits"
    );
    assert_eq!(
        page_requests(&fixture),
        [
            json!({ "cwd": DEMO_CWD, "limit": SHOWN_FIRST, "after": { "tips": [demo[0]], "skip": SHOWN_FIRST } })
        ]
    );
    assert!(
        !drawn(cx, "history-page-loading"),
        "the ended history still shows a loading row"
    );
    graph.read_with(cx, |graph, _| {
        assert_eq!(graph.selected.as_deref(), Some(demo[1].as_str()));
        assert!(
            graph.author_popup_open(&demo[0]),
            "the append closed the author card"
        );
    });
}

#[gpui::test]
fn a_failed_page_keeps_the_rows_and_retry_loads_it(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened(&fixture, cx);
    let demo = shas(&graph, cx);
    fixture.faults().send(json!({
        "action": "fail",
        "method": "git.history",
        "error": { "code": "unavailable", "message": "synthetic page failure", "retryable": true, "uncertain": false },
    }));
    show_first_page(&graph, &demo, cx);
    until(cx, "the failed page", |cx| {
        graph.read(cx).pages.error.is_some()
    });
    assert_eq!(shas(&graph, cx), demo[..SHOWN_FIRST]);
    assert!(drawn(cx, "history-page-error"));
    assert!(!drawn(cx, "history-page-loading"));
    let requests = page_requests(&fixture).len();
    cx.run_until_parked();
    assert_eq!(
        page_requests(&fixture).len(),
        requests,
        "a failed page is asked for again without the owner's Retry"
    );
    click(cx, "Retry");
    until(cx, "the retried page", |cx| {
        graph.read(cx).rows().len() == 4
    });
    assert_eq!(shas(&graph, cx), demo);
    assert!(!drawn(cx, "history-page-error"));
}

#[gpui::test]
fn a_daemon_that_ignores_the_cursor_ends_the_list_quietly_without_duplicates(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened(&fixture, cx);
    let demo = shas(&graph, cx);
    assert!(
        page_requests(&fixture).is_empty(),
        "a first answer without `next` still asks for a page"
    );
    assert!(!drawn(cx, "history-page-loading"));
    let first = graph.read_with(cx, |graph, _| {
        graph
            .rows()
            .iter()
            .map(|row| row.commit.clone())
            .collect::<Vec<_>>()
    });
    graph.update(cx, |graph, cx| {
        graph.pages.next = Some(cursor(&demo));
        graph.append(
            GitHistory {
                head: Some(demo[0].clone()),
                commits: first,
                next: None,
            },
            cx,
        );
    });
    assert_eq!(
        shas(&graph, cx),
        demo,
        "the repeated first page was appended"
    );
    assert!(graph.read_with(cx, |graph, _| graph.pages.next.is_none()));
    assert!(
        !drawn(cx, "history-page-loading"),
        "an answer with nothing new leaves an endless loading row"
    );
}

#[gpui::test]
fn lanes_crossing_a_page_boundary_match_the_whole_range_read_at_once(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = opened(&fixture, cx);
    let mut head = commit(
        "h0000000",
        &["h1000000", "x0000000"],
        "Maya Chen",
        60,
        "Merge",
        &[],
    );
    head.head = true;
    let whole = vec![
        head,
        commit("h1000000", &["h2000000"], "Maya Chen", 120, "Main", &[]),
        commit("x0000000", &["x1000000"], "Jonas Weber", 180, "Side", &[]),
        commit("h2000000", &["h3000000"], "Maya Chen", 240, "Main", &[]),
        commit("x1000000", &["h3000000"], "Jonas Weber", 300, "Side", &[]),
        commit("h3000000", &[], "Maya Chen", 360, "Root", &[]),
    ];
    let boundary = 3;
    graph.update(cx, |graph, cx| {
        graph._loading = None;
        graph.set_commits(whole[..boundary].to_vec());
        graph.pages.next = Some(GitHistoryCursor {
            tips: vec!["h0000000".into()],
            skip: boundary as u32,
        });
        graph.append(
            GitHistory {
                head: None,
                commits: whole[boundary..].to_vec(),
                next: None,
            },
            cx,
        );
    });
    let at_once = history_rows(whole);
    graph.read_with(cx, |graph, _| {
        assert_eq!(graph.rows().len(), at_once.len());
        for (index, (paged, whole)) in graph.rows().iter().zip(&at_once).enumerate() {
            assert_eq!(paged.item, whole.item, "row {index}'s lanes");
            assert_eq!(paged.graph, whole.graph, "row {index}'s drawing");
        }
    });
}

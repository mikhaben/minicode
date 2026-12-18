#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext, TestAppContext};
use minicode_app_client::rules::git_rules::commit_labels::commit_labels;
use minicode_app_client::rules::git_rules::graph::{GRAPH_ROW_PX, LaneColor, NodeKind};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::git::{GitCommit, GitRef, GitRefKind};
use minicode_native::listing::Clock;
use minicode_native::machine::Machine;
use minicode_native::source_control::history::{
    HistoryEvent, HistoryGraph, history_rows, row_title,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

fn commit(sha: &str, parents: &[&str], head: bool, refs: &[(&str, GitRefKind)]) -> GitCommit {
    GitCommit {
        sha: sha.into(),
        short_sha: sha[..3].into(),
        parents: parents.iter().map(|parent| (*parent).into()).collect(),
        author: "Ada".into(),
        author_email: "ada@example.com".into(),
        timestamp: 0,
        subject: format!("subject {sha}"),
        refs: refs
            .iter()
            .map(|(name, kind)| GitRef {
                name: (*name).into(),
                kind: *kind,
            })
            .collect(),
        head,
    }
}

#[test]
fn the_head_branch_and_its_upstream_take_the_current_colours() {
    let rows = history_rows(vec![
        commit(
            "aaa1",
            &["bbb2"],
            true,
            &[
                ("v1", GitRefKind::Tag),
                ("main", GitRefKind::Local),
                ("origin/main", GitRefKind::Remote),
            ],
        ),
        commit("bbb2", &[], false, &[("old", GitRefKind::Local)]),
    ]);
    assert_eq!(rows[0].item.kind, NodeKind::Head);
    let labels = commit_labels(&rows[0].item.refs, Some("main"));
    assert_eq!(
        (labels[0].name.as_str(), labels[0].color),
        ("main", Some(LaneColor::Current))
    );
    let upstream = rows[0]
        .item
        .refs
        .iter()
        .find(|graph_ref| graph_ref.name == "origin/main")
        .expect("the upstream ref");
    assert_eq!(upstream.color, Some(LaneColor::Upstream));
    assert_eq!(row_title(&rows[0].commit), "aaa subject aaa1 — Ada");
}

#[gpui::test]
fn the_graph_loads_the_daemons_history_and_opens_a_commit(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let machine = cx.update(|cx| {
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), support::options()));
        Machine::local(machines, source, cx)
    });
    let (graph, cx) = cx.add_window_view(|_, cx| {
        HistoryGraph::new(
            machine,
            "/Users/demo/code/minicode".into(),
            || jiff::Timestamp::now().as_millisecond(),
            Rc::new(Clock::system()),
            cx,
        )
    });
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = opened.clone();
    cx.update(|_, cx| {
        cx.subscribe(&graph, move |_, event: &HistoryEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach()
    });
    let started = Instant::now();
    while !graph.read_with(cx, |graph, _| graph.loaded()) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the history did not load"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    let (head, error) = graph.read_with(cx, |graph, _| {
        let head = graph
            .rows()
            .iter()
            .position(|row| row.item.kind == NodeKind::Head);
        (head, graph.error().map(str::to_owned))
    });
    assert_eq!(error, None);
    let head = head.expect("the daemon's history marks HEAD");
    cx.simulate_click(
        graph.read_with(cx, |_, _| {
            let row = GRAPH_ROW_PX;
            gpui::point(gpui::px(40.), gpui::px(36. + row * head as f32 + row / 2.))
        }),
        gpui::Modifiers::default(),
    );
    let sha = graph.read_with(cx, |graph, _| graph.rows()[head].commit.sha.clone());
    assert!(
        matches!(opened.borrow().as_slice(), [HistoryEvent::OpenCommit { commit, pin: false }] if commit.sha == sha),
        "{:?}",
        opened.borrow()
    );
}

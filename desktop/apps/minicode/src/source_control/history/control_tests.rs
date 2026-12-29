use super::*;
use gpui::{TestAppContext, size};
use minicode_app_core::testing::controls::click;
use minicode_app_core::testing::{MachineFixture as Fixture, until};

#[gpui::test]
fn the_header_refreshes_and_each_visible_commit_opens_the_selected_commit(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (graph, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        HistoryGraph::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            super::column_tests::fixed_now,
            super::column_tests::utc_clock(),
            cx,
        )
    });
    cx.simulate_resize(size(px(280.), px(280.)));
    cx.simulate_a11y_activation();
    until(cx, "history loaded", |cx| graph.read(cx).loaded());
    let before = fixture.calls("git.history").len();
    click(cx, "Refresh history");
    until(cx, "a click on Refresh asks for the history again", |_| {
        fixture.calls("git.history").len() > before
    });
    let commits = graph.read_with(cx, |graph, _| {
        graph
            .rows()
            .iter()
            .map(|row| row.commit.clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(commits.len(), 4);
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = opened.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&graph, move |_, event: &HistoryEvent, _| {
            let HistoryEvent::OpenCommit { commit, .. } = event;
            output.borrow_mut().push(commit.sha.clone());
        })
    });
    for commit in commits {
        let row = minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Label(row_title(&commit)),
            Some(minicode_ui::locator::Target::Surface),
        )
        .expect("visible history row");
        cx.simulate_click(row.bounds.center(), gpui::Modifiers::none());
        assert_eq!(opened.borrow().last(), Some(&commit.sha));
    }
}

#[gpui::test]
fn the_refresh_button_and_commit_rows_work_from_the_keyboard(cx: &mut TestAppContext) {
    use minicode_app_core::testing::keyboard::press;
    let fixture = Fixture::new(cx);
    let (graph, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        HistoryGraph::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            super::column_tests::fixed_now,
            super::column_tests::utc_clock(),
            cx,
        )
    });
    cx.simulate_resize(size(px(280.), px(280.)));
    cx.simulate_a11y_activation();
    until(cx, "history loaded", |cx| graph.read(cx).loaded());
    let before = fixture.calls("git.history").len();
    press(cx, "Button", "Refresh history");
    until(cx, "Enter on Refresh asks for the history again", |_| {
        fixture.calls("git.history").len() > before
    });
    let (commit, name) = graph.read_with(cx, |graph, _| {
        let row = &graph.rows()[1];
        let labels = minicode_app_client::rules::git_rules::commit_labels::commit_labels(
            &row.item.refs,
            graph.branch(),
        );
        (
            row.commit.clone(),
            super::row::row_name(&row.commit, &labels),
        )
    });
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = opened.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&graph, move |_, event: &HistoryEvent, _| {
            let HistoryEvent::OpenCommit { commit, pin } = event;
            output.borrow_mut().push((commit.sha.clone(), *pin));
        })
    });
    press(cx, "Button", &name);
    assert_eq!(opened.borrow().as_slice(), [(commit.sha, false)]);
}

#[gpui::test]
fn a_long_graph_pages_down_from_its_scrollbar(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (graph, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        HistoryGraph::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            super::column_tests::fixed_now,
            super::column_tests::utc_clock(),
            cx,
        )
    });
    cx.simulate_resize(size(px(280.), px(90.)));
    until(cx, "history loaded", |cx| graph.read(cx).loaded());
    minicode_app_core::testing::scrolling::page_down_at_the_windows_right_edge(cx);
    assert!(
        graph.read_with(cx, |graph, _| graph
            .scroll
            .0
            .borrow()
            .base_handle
            .offset()
            .y
            < px(0.)),
        "a press below the thumb scrolls a page, as React's overflow-y-auto graph does"
    );
}

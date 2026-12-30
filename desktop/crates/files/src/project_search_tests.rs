use super::*;
use gpui::AppContext;
use minicode_app_core::testing::{MachineFixture as Fixture, until};

#[gpui::test]
fn project_search_cancels_inflight_work_on_query_root_hide_and_release(
    cx: &mut gpui::TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    faults.send(serde_json::json!({ "action": "hold", "method": "search.project" }));
    for transition in ["query", "root", "hide", "release"] {
        let query = format!("n13-{transition}");
        let search = cx.new(|cx| {
            ProjectSearch::new(fixture.machine.clone(), "/synthetic/n13-first".into(), cx)
        });
        search.update(cx, |search, cx| {
            search
                .query
                .update(cx, |field, cx| field.set_text(query.clone(), cx));
            search
                .query
                .update(cx, |_, cx| cx.emit(FieldEvent::Changed));
        });
        cx.run_until_parked();
        cx.executor().advance_clock(DEBOUNCE);
        until(cx, "the project search reaches the wire", |_| {
            fixture
                .calls("search.project")
                .iter()
                .any(|call| call["params"]["query"] == query)
        });
        let request = fixture
            .calls("search.project")
            .into_iter()
            .find(|call| call["params"]["query"] == query)
            .expect("the held search request");
        match transition {
            "query" => search.update(cx, |search, cx| {
                search
                    .query
                    .update(cx, |field, cx| field.set_text("replacement", cx));
                search
                    .query
                    .update(cx, |_, cx| cx.emit(FieldEvent::Changed));
            }),
            "root" => search.update(cx, |search, cx| {
                search.set_root("/synthetic/n13-second".into(), cx);
            }),
            "hide" => search.update(cx, |search, cx| search.set_active(false, cx)),
            _ => {}
        }
        if transition == "release" {
            drop(search);
            cx.update(|_| {});
        }
        until(cx, "the search cancellation reaches the wire", |_| {
            fixture
                .sent
                .frames
                .lock()
                .expect("observed frames")
                .iter()
                .any(|frame| {
                    let frame: serde_json::Value = serde_json::from_str(frame).expect("wire JSON");
                    frame["t"] == "cancel" && frame["id"] == request["id"]
                })
        });
    }
}

#[gpui::test]
fn visible_project_search_fields_options_results_and_back_work(cx: &mut gpui::TestAppContext) {
    use minicode_app_core::testing::controls::click;
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let (search, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        ProjectSearch::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            cx,
        )
    });
    cx.simulate_resize(gpui::size(px(340.), px(860.)));
    cx.simulate_a11y_activation();
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = opened.clone();
    let closed = std::rc::Rc::new(std::cell::Cell::new(false));
    let close = closed.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&search, move |_, event: &SearchEvent, _| match event {
            SearchEvent::Open { matched, .. } => output
                .borrow_mut()
                .push((matched.path.clone(), matched.line)),
            SearchEvent::Close => close.set(true),
        })
    });
    click(cx, "Search");
    cx.simulate_input("greet");
    cx.executor().advance_clock(DEBOUNCE);
    until(cx, "search results loaded", |cx| {
        !search.read(cx).groups.is_empty()
    });
    let results = search.read_with(cx, |search, _| {
        search
            .groups
            .iter()
            .flat_map(|group| group.matches.iter())
            .cloned()
            .collect::<Vec<_>>()
    });
    for matched in &results {
        click(
            cx,
            &format!("{}:{}:{}", matched.relative, matched.line, matched.column),
        );
        assert_eq!(
            opened.borrow().last(),
            Some(&(matched.path.clone(), matched.line))
        );
    }
    for label in ["Match case", "Match whole word", "Use regular expression"] {
        let before = search.read_with(cx, |search, _| {
            serde_json::to_value(&search.options).expect("search options")
        });
        click(cx, label);
        let after = search.read_with(cx, |search, _| {
            serde_json::to_value(&search.options).expect("search options")
        });
        assert_ne!(before, after, "{label} changes its option");
    }
    for (label, value) in [
        ("files to include", "*.ts"),
        ("files to exclude", "generated/**"),
    ] {
        click(cx, label);
        cx.simulate_input(value);
    }
    search.read_with(cx, |search, cx| {
        assert_eq!(search.include.read(cx).text(), "*.ts");
        assert_eq!(search.exclude.read(cx).text(), "generated/**");
    });
    click(cx, "Back to files");
    assert!(closed.get());
}

fn synthetic_matches(
    files: usize,
    per_file: u64,
) -> Vec<minicode_connection::minicode_protocol::search::SearchMatch> {
    (0..files)
        .flat_map(|file| {
            let relative = format!("src/part_{file}.rs");
            (1..=per_file).map(move |line| {
                minicode_connection::minicode_protocol::search::SearchMatch {
                    path: format!("/synthetic/project/{relative}"),
                    relative: relative.clone(),
                    line,
                    column: 5,
                    preview: format!("    let greet_{line} = greet(&people[{line}]);"),
                }
            })
        })
        .collect()
}

struct TabHost(Entity<ProjectSearch>);

impl Render for TabHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(minicode_ui::focus::traverse)
            .child(self.0.clone())
    }
}

#[gpui::test]
fn many_results_are_short_rows_and_tab_reveals_the_focused_result(cx: &mut gpui::TestAppContext) {
    use minicode_app_core::testing::controls::click;
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let (host, cx) =
        cx.add_window_view(|window, cx| {
            window.activate_window();
            TabHost(cx.new(|cx| {
                ProjectSearch::new(fixture.machine.clone(), "/synthetic/project".into(), cx)
            }))
        });
    let search = host.read_with(cx, |host, _| host.0.clone());
    cx.simulate_resize(gpui::size(px(340.), px(600.)));
    let matches = synthetic_matches(20, 25);
    search.update(cx, |search, cx| search.show_matches("greet", matches, cx));
    cx.run_until_parked();
    let rows = search.read_with(cx, |search, _| search.results.state().item_count());
    assert_eq!(rows, 520, "a header row per file and a row per match");
    for item_ix in (0..rows).step_by(37) {
        search.update(cx, |search, _| {
            search.results.state().scroll_to(gpui::ListOffset {
                item_ix,
                offset_in_item: px(0.),
            })
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let tall = search.read_with(cx, |search, _| search.results.record_tall_rows());
        assert_eq!(tall, 0, "a result row from {item_ix} outgrew the results");
    }
    search.update(cx, |search, _| {
        search.results.state().scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        })
    });
    click(cx, "files to exclude");
    for _ in 0..40 {
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    search.read_with(cx, |search, _| {
        let focused = search
            .results
            .focused_row()
            .expect("Tab reached a result row");
        assert!(focused > 30, "Tab walked down the results to row {focused}");
        let state = search.results.state();
        let shown = state
            .bounds_for_item(focused)
            .expect("the focused result is drawn");
        let viewport = state.viewport_bounds();
        assert!(
            shown.top() >= viewport.top() && shown.bottom() <= viewport.bottom(),
            "the focused result {focused} is revealed: {shown:?} in {viewport:?}"
        );
    });
}

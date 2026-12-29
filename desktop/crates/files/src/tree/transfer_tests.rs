use super::*;
use gpui::{FileDropEvent, TestAppContext};
use minicode_app_core::testing::{MachineFixture as Fixture, until};
use minicode_connection::minicode_protocol::workspace::FilesCreate;

#[gpui::test]
fn scrolling_the_explorer_dismisses_its_captured_path_menu(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let root = "/synthetic/menu-scroll";
    let (tree, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut tree = FileTree::new(fixture.machine.clone(), true, window, cx);
        tree.cwd = root.into();
        tree.expanded.insert(root.into());
        tree.dirs.insert(
            root.into(),
            Ok((0..100)
                .map(|i| DirEntry {
                    name: format!("file-{i:03}.ts"),
                    path: format!("{root}/file-{i:03}.ts"),
                    is_dir: false,
                    ignored: false,
                })
                .collect()),
        );
        tree.rebuild(cx);
        tree
    });
    cx.simulate_resize(gpui::size(px(480.), px(400.)));
    minicode_launch::testing::render_frame(cx);
    let row = cx
        .debug_bounds("file-row-/synthetic/menu-scroll/file-000.ts")
        .expect("first row");
    cx.simulate_mouse_down(row.center(), MouseButton::Right, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(tree.read_with(cx, |tree, _| tree.menu.is_some()));
    let before = tree.read_with(cx, |tree, _| tree.rows.state().logical_scroll_top());
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(px(8.), px(350.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-240.))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    cx.run_until_parked();
    assert_ne!(
        tree.read_with(cx, |tree, _| {
            let after = tree.rows.state().logical_scroll_top();
            (after.item_ix, after.offset_in_item)
        }),
        (before.item_ix, before.offset_in_item),
        "the gesture actually scrolls the list"
    );
    assert!(
        tree.read_with(cx, |tree, _| tree.menu.is_none()),
        "a captured file path menu closes when its Explorer scrolls"
    );
}

#[gpui::test]
fn an_external_file_drop_stops_at_the_first_refusal_and_keeps_successful_copies_selected(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(crate::watch::shared::install);
    let root = "/Users/demo/code/minicode";
    let (tree, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut tree = FileTree::new(fixture.machine.clone(), true, window, cx);
        tree.set_enabled(true, cx);
        tree.set_root(root, None, cx);
        tree
    });
    until(cx, "Explorer loaded", |cx| {
        tree.read(cx)
            .lines
            .iter()
            .any(|line| matches!(line, Line::Entry { entry, .. } if entry.name == "assets"))
    });
    let faults = fixture.faults();
    for prefix_succeeds in [false, true] {
        tree.update(cx, |tree, cx| {
            tree.op_error = None;
            cx.notify();
        });
        let failing = if prefix_succeeds {
            format!("{root}/package.json")
        } else {
            format!("{root}/README.md")
        };
        faults.send(serde_json::json!({"action":"fail", "method":"files.copy", "match":{"from":failing}, "times":1, "error": minicode_app_core::testing::support::mock_fault::wire_error("unavailable", "synthetic copy refusal")}));
        minicode_launch::testing::render_frame(cx);
        let destination = cx
            .debug_bounds("file-row-/Users/demo/code/minicode/assets")
            .expect("assets folder")
            .center();
        let before = fixture.calls("files.copy").len();
        cx.simulate_event(FileDropEvent::Entered {
            position: destination,
            paths: ExternalPaths(
                vec![
                    format!("{root}/README.md").into(),
                    format!("{root}/package.json").into(),
                    format!("{root}/src/main.ts").into(),
                ]
                .into(),
            ),
        });
        cx.simulate_event(FileDropEvent::Submit {
            position: destination,
        });
        until(cx, "copy refusal rendered", |cx| {
            tree.read(cx)
                .op_error
                .as_ref()
                .is_some_and(|error| error.contains("synthetic copy refusal"))
        });
        let copied = fixture.calls("files.copy");
        assert_eq!(
            copied.len() - before,
            if prefix_succeeds { 2 } else { 1 },
            "later paths must not be copied after the first refusal: {copied:?}"
        );
        assert_eq!(
            copied[before]["params"]["destParent"],
            format!("{root}/assets")
        );
        if prefix_succeeds {
            assert_eq!(
                tree.read_with(cx, |tree, _| tree.selected.clone()),
                Some(format!("{root}/assets/README.md"))
            );
            assert!(tree.read_with(cx, |tree, _| {
                tree.expanded.contains(&format!("{root}/assets"))
            }));
        }
    }
}

#[gpui::test]
fn explorer_name_inputs_do_not_accept_edits_while_their_create_or_rename_is_pending(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(crate::watch::shared::install);
    let root = "/Users/demo/code/minicode";
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        bind_keys(cx);
    });
    let (tree, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut tree = FileTree::new(fixture.machine.clone(), true, window, cx);
        tree.set_enabled(true, cx);
        tree.set_root(root, None, cx);
        tree
    });
    until(cx, "Explorer loaded", |cx| {
        tree.read(cx).dirs.get(root).is_some_and(Result::is_ok)
    });
    let faults = fixture.faults();
    for (creating, method, input) in [
        (true, "files.create", "created-choice.txt"),
        (false, "files.rename", "renamed-choice"),
    ] {
        minicode_launch::testing::render_frame(cx);
        let bounds = cx
            .debug_bounds(if creating {
                "file-tree-new-file"
            } else {
                "file-row-/Users/demo/code/minicode/README.md"
            })
            .expect("naming trigger");
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        if !creating {
            cx.simulate_keystrokes("f2");
        }
        cx.simulate_input(input);
        let expected = tree.read_with(cx, |tree, cx| tree.name.read(cx).text().to_owned());
        let before = fixture.calls(method).len();
        faults.send(serde_json::json!({"action":"hold", "method":method}));
        cx.simulate_keystrokes("enter");
        until(cx, "name request sent", |_| {
            fixture.calls(method).len() > before
        });
        assert!(tree.read_with(cx, |tree, _| tree.name_busy));
        cx.simulate_input("must not land");
        assert_eq!(
            tree.read_with(cx, |tree, cx| tree.name.read(cx).text().to_owned()),
            expected,
            "{method} disables its pending name input"
        );
        faults.send(serde_json::json!({"action":"release", "method":method}));
        until(cx, "name request completed", |cx| {
            tree.read(cx).naming.is_none()
        });
    }
    minicode_launch::testing::render_frame(cx);
    let create = cx.debug_bounds("file-tree-new-file").expect("New File");
    cx.simulate_click(create.center(), gpui::Modifiers::none());
    cx.simulate_input("refused.txt");
    faults.send(serde_json::json!({"action":"fail", "method":"files.create", "times":1, "error":minicode_app_core::testing::support::mock_fault::wire_error("unavailable", "synthetic name refusal")}));
    cx.simulate_keystrokes("enter");
    until(cx, "name refusal is shown", |cx| {
        tree.read(cx).name_error.is_some()
    });
    assert!(!tree.read_with(cx, |tree, cx| tree.name.read(cx).is_disabled()));
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("retry.txt");
    cx.simulate_keystrokes("enter");
    until(cx, "retry creates its corrected name", |cx| {
        tree.read(cx).naming.is_none()
    });
    assert_eq!(
        fixture.calls("files.create").last().expect("retry")["params"]["name"],
        "retry.txt"
    );
}

#[gpui::test]
fn renaming_a_non_ascii_file_selects_its_stem_without_eating_the_extension(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(crate::watch::shared::install);
    let root = "/Users/demo/code/minicode";
    for name in ["café.ts", "🦀.rs"] {
        fixture.faults().call::<FilesCreate>(CreateParams {
            parent: root.into(),
            name: name.into(),
            is_dir: false,
        });
    }
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        bind_keys(cx);
    });
    let (tree, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut tree = FileTree::new(fixture.machine.clone(), true, window, cx);
        tree.set_enabled(true, cx);
        tree.set_root(root, None, cx);
        tree
    });
    until(cx, "non-ASCII files loaded", |cx| {
        tree.read(cx).dirs.get(root).is_some_and(Result::is_ok)
    });
    for (name, expected) in [("café.ts", "renamed.ts"), ("🦀.rs", "renamed.rs")] {
        minicode_launch::testing::render_frame(cx);
        let selector: &'static str = format!("file-row-{root}/{name}").leak();
        let row = cx.debug_bounds(selector).expect("file row");
        cx.simulate_click(row.center(), gpui::Modifiers::none());
        cx.simulate_keystrokes("f2");
        cx.run_until_parked();
        assert!(tree.read_with(cx, |tree, _| tree.naming.is_some()));
        cx.simulate_input("renamed");
        cx.simulate_keystrokes("enter");
        until(cx, "rename answered", |cx| tree.read(cx).naming.is_none());
        let renamed = fixture.calls("files.rename");
        assert_eq!(
            renamed.last().expect("rename request")["params"]["name"],
            expected,
            "typing replaces only the stem of {name}"
        );
    }
}

#[gpui::test]
fn a_rebuild_keeps_the_explorer_where_it_was_scrolled(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let root = "/synthetic/rebuild-scroll";
    let (tree, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut tree = FileTree::new(fixture.machine.clone(), true, window, cx);
        tree.cwd = root.into();
        tree.expanded.insert(root.into());
        tree.dirs.insert(
            root.into(),
            Ok((0..100)
                .map(|i| DirEntry {
                    name: format!("file-{i:03}.ts"),
                    path: format!("{root}/file-{i:03}.ts"),
                    is_dir: false,
                    ignored: false,
                })
                .collect()),
        );
        tree.rebuild(cx);
        tree
    });
    cx.simulate_resize(gpui::size(px(480.), px(400.)));
    minicode_launch::testing::render_frame(cx);
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(px(8.), px(350.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-600.))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    cx.run_until_parked();
    let scrolled = tree.read_with(cx, |tree, _| tree.rows.state().logical_scroll_top());
    assert!(scrolled.item_ix > 0, "the wheel scrolled the Explorer");
    tree.update(cx, |tree, cx| tree.rebuild(cx));
    minicode_launch::testing::render_frame(cx);
    let after = tree.read_with(cx, |tree, _| tree.rows.state().logical_scroll_top());
    assert_eq!(
        (after.item_ix, after.offset_in_item),
        (scrolled.item_ix, scrolled.offset_in_item),
        "an unchanged rebuild leaves the Explorer where it was"
    );
}

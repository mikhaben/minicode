use futures::StreamExt;
use gpui::{TestAppContext, VisualTestContext};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::field::FieldColors;

use super::*;

const ROOT: &str = "/work/p";

fn tree(cx: &mut TestAppContext) -> (Entity<FileTree>, &mut VisualTestContext) {
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(FieldColors::minicode(&theme));
        cx.set_global(theme);
        minicode_ui::field::bind_keys(cx);
        bind_keys(cx);
        crate::watch::shared::install(cx);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let (tree, cx) = cx.add_window_view(|window, cx| {
        let machines = cx.new(|_| {
            Machines::new(
                runtime.handle().clone(),
                minicode_app_core::client_options::client_options(),
            )
        });
        let machine = Machine {
            machines,
            id: MachineId::local(),
        };
        FileTree::new(machine, true, window, cx)
    });
    tree.update(cx, |tree, cx| {
        tree.cwd = ROOT.into();
        tree.expanded = HashSet::from([ROOT.to_owned()]);
        tree.reading.insert(ROOT.into(), 0);
        tree.enabled = true;
        tree.rebuild(cx);
    });
    (tree, cx)
}

fn entry(name: &str, is_dir: bool) -> DirEntry {
    DirEntry {
        name: name.into(),
        path: format!("{ROOT}/{name}"),
        is_dir,
        ignored: false,
    }
}

#[gpui::test]
fn explorer_visible_rows_and_header_actions_open_create_collapse_and_search(
    cx: &mut TestAppContext,
) {
    let (tree, cx, _server) = served(cx);
    let press_debug = |cx: &mut VisualTestContext, id: &'static str| press_settled(&tree, cx, id);
    cx.update(|_, cx| {
        minicode_ui::field::bind_keys(cx);
        bind_keys(cx);
    });
    cx.simulate_resize(gpui::size(px(340.), px(860.)));
    tree.update(cx, |tree, cx| {
        tree.set_enabled(true, cx);
        tree.set_root("/Users/demo/code/minicode", None, cx);
    });
    until(&tree, cx, "root entries loaded", |tree| {
        shown(tree, "/Users/demo/code/minicode/src").then_some(())
    });
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = events.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&tree, move |_, event: &TreeEvent, _| {
            output.borrow_mut().push(event.clone())
        })
    });
    for (row, path) in [
        (
            "file-row-/Users/demo/code/minicode/assets",
            "/Users/demo/code/minicode/assets",
        ),
        (
            "file-row-/Users/demo/code/minicode/src",
            "/Users/demo/code/minicode/src",
        ),
    ] {
        press_debug(cx, row);
        assert!(tree.read_with(cx, |tree, _| tree.expanded.contains(path)));
    }
    for (row, path) in [
        (
            "file-row-/Users/demo/code/minicode/README.md",
            "/Users/demo/code/minicode/README.md",
        ),
        (
            "file-row-/Users/demo/code/minicode/package.json",
            "/Users/demo/code/minicode/package.json",
        ),
    ] {
        press_debug(cx, row);
        assert_eq!(
            events.borrow().last(),
            Some(&TreeEvent::Open {
                path: path.into(),
                pin: false
            })
        );
    }
    press_debug(cx, "file-tree-collapse");
    assert!(tree.read_with(cx, |tree, _| tree.expanded.len() <= 1));
    for (button, folder) in [
        ("file-tree-new-file", false),
        ("file-tree-new-folder", true),
    ] {
        press_debug(cx, button);
        assert!(tree.read_with(cx, |tree, _| tree.naming.is_some()));
        tree.read_with(cx, |tree, _| assert!(matches!(tree.naming.as_ref(), Some(Naming::Create { is_dir, .. }) if *is_dir == folder)));
        minicode_launch::testing::render_frame(cx);
        cx.simulate_keystrokes("escape");
        assert!(tree.read_with(cx, |tree, _| tree.naming.is_none()));
    }
    press_debug(cx, "file-tree-search");
    assert_eq!(events.borrow().last(), Some(&TreeEvent::Search));
}

fn press_settled(tree: &Entity<FileTree>, cx: &mut VisualTestContext, id: &'static str) {
    until(tree, cx, "every open folder is listed", |tree| {
        tree.reading.is_empty().then_some(())
    });
    minicode_launch::testing::render_frame(cx);
    let found = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("drawn control {id}"));
    cx.simulate_click(found.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

fn list(tree: &Entity<FileTree>, entries: Vec<DirEntry>, cx: &mut VisualTestContext) {
    tree.update(cx, |tree, cx| {
        tree.dirs.insert(ROOT.into(), Ok(entries));
        tree.rebuild(cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_name_starting_with_a_slash_shows_its_issue_and_sends_nothing(cx: &mut TestAppContext) {
    let (tree, cx) = tree(cx);
    list(&tree, vec![entry("src", true)], cx);
    tree.update_in(cx, |tree, window, cx| {
        tree.start_create(false, None, window, cx);
        tree.set_name("/a", cx);
        tree.finish_name(true, window, cx);
    });
    cx.run_until_parked();
    tree.read_with(cx, |tree, _| {
        assert!(
            tree.lines.iter().any(|line| matches!(
                line,
                Line::Issue { text, error: true, .. } if text == &[(SLASH_NAME.to_owned(), false)]
            )),
            "{:?}",
            tree.lines
        );
        assert!(tree.naming.is_some(), "the name row stays for a correction");
        assert!(!tree.name_busy, "nothing was sent");
        assert_eq!(tree.name_error, None, "no request came back with an error");
    });
}

struct DropHarness {
    tree: Entity<FileTree>,
    dropped: std::rc::Rc<std::cell::RefCell<Vec<DraggedFile>>>,
}

impl gpui::Render for DropHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let dropped = self.dropped.clone();
        div()
            .size_full()
            .flex()
            .child(div().w(px(300.)).h_full().child(self.tree.clone()))
            .child(
                div()
                    .id("drop-target")
                    .debug_selector(|| "drop-target".into())
                    .flex_1()
                    .h_full()
                    .on_drop(move |file: &DraggedFile, _, _| {
                        dropped.borrow_mut().push(file.clone())
                    }),
            )
    }
}

#[gpui::test]
fn a_file_row_drags_its_path_into_another_surface_and_a_folder_row_does_not(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let dropped = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = dropped.clone();
    let (harness, cx) = cx.add_window_view(move |window, cx| {
        let machines = cx.new(|_| {
            Machines::new(
                runtime.handle().clone(),
                minicode_app_core::client_options::client_options(),
            )
        });
        let machine = Machine {
            machines,
            id: MachineId::local(),
        };
        let tree = cx.new(|cx| FileTree::new(machine, true, window, cx));
        DropHarness {
            tree,
            dropped: seen,
        }
    });
    let tree = harness.read_with(cx, |harness, _| harness.tree.clone());
    tree.update(cx, |tree, cx| {
        tree.cwd = ROOT.into();
        tree.expanded = HashSet::from([ROOT.to_owned()]);
        tree.reading.insert(ROOT.into(), 0);
        tree.enabled = true;
        tree.dirs.insert(
            ROOT.into(),
            Ok(vec![entry("src", true), entry("a.txt", false)]),
        );
        tree.rebuild(cx);
    });
    cx.run_until_parked();
    let target = cx.debug_bounds("drop-target").expect("the target").center();
    let drag = |id: &'static str, cx: &mut VisualTestContext| {
        let at = cx.debug_bounds(id).expect("the row").center();
        let none = gpui::Modifiers::none();
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        cx.simulate_mouse_move(
            at + gpui::point(px(20.), px(0.)),
            Some(MouseButton::Left),
            none,
        );
        cx.simulate_mouse_move(target, Some(MouseButton::Left), none);
        cx.simulate_mouse_up(target, MouseButton::Left, none);
        cx.run_until_parked();
    };
    drag("file-row-/work/p/src", cx);
    assert!(dropped.borrow().is_empty(), "a folder row does not drag");
    let row = cx
        .debug_bounds("file-row-/work/p/a.txt")
        .expect("the file row");
    let none = gpui::Modifiers::none();
    cx.simulate_mouse_down(row.center(), MouseButton::Left, none);
    cx.simulate_mouse_move(
        row.center() + gpui::point(px(20.), px(0.)),
        Some(MouseButton::Left),
        none,
    );
    cx.simulate_mouse_move(target, Some(MouseButton::Left), none);
    cx.run_until_parked();
    let fills = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let theme = *minicode_ui::theme(cx);
            let scale = window.scale_factor();
            let inset = f32::from(minicode_ui::row_fill::ROW_FILL_INSET);
            let quads = window.painted_quads();
            let row_alpha = quads
                .iter()
                .find(|quad| {
                    (quad.bounds.origin.y.0 / scale - f32::from(row.top()) - inset).abs() < 0.5
                        && (quad.bounds.size.height.0 / scale - f32::from(row.size.height)
                            + 2. * inset)
                            .abs()
                            < 0.5
                })
                .and_then(|quad| quad.background.as_solid())
                .map(|fill| fill.a / theme.fill_selected.a);
            let pill = quads.iter().any(|quad| {
                quad.background.as_solid().is_some_and(|fill| {
                    fill.h == theme.surface_sheet.h
                        && fill.s == theme.surface_sheet.s
                        && fill.l == theme.surface_sheet.l
                })
            });
            (row_alpha, pill)
        })
    };
    let (row_alpha, pill) = fills(cx);
    assert!(
        row_alpha.is_some_and(|alpha| (alpha - 0.5).abs() < 0.01),
        "the dragged row dims to half, as React's opacity-50: {row_alpha:?}"
    );
    assert!(pill, "the file pill follows the pointer");
    cx.simulate_mouse_up(target, MouseButton::Left, none);
    cx.run_until_parked();
    let (row_alpha, pill) = fills(cx);
    assert!(
        row_alpha.is_some_and(|alpha| (alpha - 1.).abs() < 0.01),
        "the row comes back after the drop: {row_alpha:?}"
    );
    assert!(!pill, "the pill leaves with the drop");
    let file = format!("{ROOT}/a.txt");
    assert_eq!(
        dropped.borrow().as_slice(),
        [DraggedFile {
            path: file.clone(),
            name: "a.txt".into(),
            machine: tree.read_with(cx, |tree, _| tree.machine.clone()),
        }]
    );
    assert_eq!(
        tree.read_with(cx, |tree, _| tree.selected().map(str::to_owned)),
        Some(file)
    );
}

#[gpui::test]
fn paste_without_a_copied_row_copies_files_from_the_pasteboard_in_a_local_tree(
    cx: &mut TestAppContext,
) {
    let finder = ClipboardItem {
        entries: vec![gpui::ClipboardEntry::ExternalPaths(ExternalPaths(
            vec![std::path::PathBuf::from("/Users/me/notes.txt")].into(),
        ))],
    };
    assert_eq!(clipboard_file_paths(&finder), ["/Users/me/notes.txt"]);
    assert!(clipboard_file_paths(&ClipboardItem::new_string("text".into())).is_empty());
    let attempted = |local: bool, item: ClipboardItem, cx: &mut TestAppContext| {
        let (tree, cx) = tree(cx);
        tree.update(cx, |tree, _| tree.local = local);
        list(&tree, vec![entry("src", true)], cx);
        cx.update(|_, cx| cx.write_to_clipboard(item));
        tree.update_in(cx, |tree, window, cx| tree.paste(ROOT.into(), window, cx));
        cx.run_until_parked();
        tree.read_with(cx, |tree, _| tree.op_error().is_some())
    };
    assert!(attempted(true, finder.clone(), cx), "the copy was sent");
    assert!(!attempted(
        true,
        ClipboardItem::new_string("text".into()),
        cx
    ));
    assert!(
        !attempted(false, finder, cx),
        "a remote tree cannot copy this Mac's files"
    );
}

#[gpui::test]
fn a_ten_thousand_entry_folder_draws_only_the_rows_in_view(cx: &mut TestAppContext) {
    let (tree, cx) = tree(cx);
    let entries = (0..10_000)
        .map(|index| entry(&format!("f{index:05}.ts"), false))
        .collect();
    list(&tree, entries, cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(tree.read_with(cx, |tree, _| tree.lines.len()), 10_000);
    let drawn = |index: usize, cx: &mut VisualTestContext| {
        let selector: &'static str =
            Box::leak(format!("file-row-{ROOT}/f{index:05}.ts").into_boxed_str());
        cx.debug_bounds(selector).is_some()
    };
    assert!(drawn(0, cx), "the first row is drawn");
    assert!(!drawn(9_999, cx), "the last row is not");
    let drawn = (0..200).filter(|index| drawn(*index, cx)).count();
    assert!(drawn < 100, "drew {drawn} of the first 200 rows");
}

fn served(
    cx: &mut TestAppContext,
) -> (
    Entity<FileTree>,
    &mut VisualTestContext,
    (
        minicode_app_core::testing::support::MockServer,
        tokio::runtime::Runtime,
    ),
) {
    served_as(cx, true)
}

#[gpui::test]
fn a_superseded_listing_cannot_erase_the_created_file_or_finish_the_newer_read(
    cx: &mut TestAppContext,
) {
    let (tree, cx) = tree(cx);
    for old_first in [false, true] {
        for old in [Ok(Vec::new()), Err("an obsolete read failed".into())] {
            tree.update(cx, |tree, cx| {
                tree.reread(ROOT.into(), cx);
                let before_create = tree.reading[ROOT];
                tree.reread(ROOT.into(), cx);
                let after_create = tree.reading[ROOT];
                let created = Ok(vec![entry("created.ts", false)]);
                if old_first {
                    tree.finish_read(ROOT.into(), before_create, old, cx);
                    assert_eq!(tree.reading.get(ROOT), Some(&after_create));
                    tree.finish_read(ROOT.into(), after_create, created, cx);
                } else {
                    tree.finish_read(ROOT.into(), after_create, created, cx);
                    tree.finish_read(ROOT.into(), before_create, old, cx);
                }
                assert!(shown(tree, &format!("{ROOT}/created.ts")));
                assert!(!tree.reading.contains_key(ROOT));
            });
        }
    }
    cx.run_until_parked();
    assert!(tree.read_with(cx, |tree, _| shown(tree, &format!("{ROOT}/created.ts"))));
}

fn served_as(
    cx: &mut TestAppContext,
    local: bool,
) -> (
    Entity<FileTree>,
    &mut VisualTestContext,
    (
        minicode_app_core::testing::support::MockServer,
        tokio::runtime::Runtime,
    ),
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(FieldColors::minicode(&theme));
        cx.set_global(theme);
        crate::watch::shared::install(cx);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = minicode_app_core::testing::support::serve("demo");
    let source = std::sync::Arc::new(minicode_connection::link::ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let (tree, cx) = cx.add_window_view(|window, cx| {
        let machines = cx.new(|_| {
            Machines::new(
                runtime.handle().clone(),
                minicode_app_core::client_options::client_options(),
            )
        });
        let machine = Machine::local(machines, source, cx);
        FileTree::new(machine, local, window, cx)
    });
    cx.update(|window, _| window.activate_window());
    (tree, cx, (server, runtime))
}

fn until<T>(
    tree: &Entity<FileTree>,
    cx: &mut VisualTestContext,
    label: &str,
    mut probe: impl FnMut(&FileTree) -> Option<T>,
) -> T {
    let mut changed = cx.notifications(tree);
    cx.foreground_executor().clone().block_test(async {
        loop {
            if let Some(found) = tree.read_with(cx, |tree, _| probe(tree)) {
                return found;
            }
            changed.next().await.expect(label);
        }
    })
}

fn write_outside(tree: &Entity<FileTree>, cx: &mut VisualTestContext, path: &str) {
    let request = tree.read_with(cx, |tree, cx| {
        tree.machine.request::<FilesWriteText>(
            WriteTextParams {
                path: path.into(),
                content: "outside\n".into(),
                expected: None,
            },
            cx,
        )
    });
    cx.foreground_executor()
        .block_test(request)
        .expect("the outside write lands");
}

fn a_file_written_outside_appears_after(
    cx: &mut TestAppContext,
    local: bool,
    nudge: impl FnOnce(&mut VisualTestContext),
) -> bool {
    const DEMO: &str = "/Users/demo/code/minicode";
    let (tree, cx, _server) = served_as(cx, local);
    tree.update(cx, |tree, cx| {
        tree.set_enabled(true, cx);
        tree.set_root(DEMO, None, cx);
    });
    let src = format!("{DEMO}/src");
    until(&tree, cx, "the project lists src", |tree| {
        shown(tree, &src).then_some(())
    });
    let outside = format!("{DEMO}/outside.txt");
    write_outside(&tree, cx, &outside);
    cx.run_until_parked();
    assert!(
        !tree.read_with(cx, |tree, _| shown(tree, &outside)),
        "nothing re-lists the folder by itself"
    );
    nudge(cx);
    until(&tree, cx, "the external file shows", |tree| {
        shown(tree, &outside).then_some(())
    });
    true
}

#[gpui::test]
fn the_tree_relists_its_open_folders_when_the_window_comes_back(cx: &mut TestAppContext) {
    assert!(a_file_written_outside_appears_after(cx, true, |cx| {
        cx.deactivate_window();
        cx.update(|window, _| window.activate_window());
    }));
}

#[gpui::test]
fn a_remote_tree_relists_its_open_folders_every_five_seconds(cx: &mut TestAppContext) {
    assert!(a_file_written_outside_appears_after(cx, false, |cx| {
        cx.executor().advance_clock(POLL_INTERVAL)
    }));
}

#[gpui::test]
fn a_local_tree_relists_external_changes_without_a_focus_change(cx: &mut TestAppContext) {
    assert!(a_file_written_outside_appears_after(cx, true, |cx| {
        cx.executor().advance_clock(POLL_INTERVAL)
    }));
}

fn shown(tree: &FileTree, path: &str) -> bool {
    tree.lines
        .iter()
        .any(|line| matches!(line, Line::Entry { entry, .. } if entry.path == path))
}

#[gpui::test]
fn creating_a_nested_file_makes_its_folder_and_shows_both_under_their_refreshed_parents(
    cx: &mut TestAppContext,
) {
    const DEMO: &str = "/Users/demo/code/minicode";
    let (tree, cx, _server) = served(cx);
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = opened.clone();
    cx.update(|_, cx| {
        cx.subscribe(&tree, move |_, event: &TreeEvent, _| {
            seen.borrow_mut().push(event.clone());
        })
        .detach();
    });
    tree.update(cx, |tree, cx| {
        tree.set_enabled(true, cx);
        tree.set_root(DEMO, None, cx);
    });
    let src = format!("{DEMO}/src");
    until(&tree, cx, "the project lists src", |tree| {
        shown(tree, &src).then_some(())
    });
    tree.update_in(cx, |tree, window, cx| {
        tree.start_create(false, Some(src.clone()), window, cx);
        tree.set_name("a/b.ts", cx);
        tree.finish_name(true, window, cx);
    });
    let folder = format!("{src}/a");
    let file = format!("{folder}/b.ts");
    until(&tree, cx, "the new folder and file show", |tree| {
        (shown(tree, &folder) && shown(tree, &file)).then_some(())
    });
    tree.read_with(cx, |tree, _| {
        assert!(tree.expanded.contains(&src) && tree.expanded.contains(&folder));
        assert_eq!(tree.selected(), Some(file.as_str()));
        assert!(tree.naming.is_none());
    });
    assert_eq!(
        opened.borrow().as_slice(),
        [TreeEvent::Open {
            path: file,
            pin: false
        }]
    );
}

fn open_in_terminal(
    tree: &Entity<FileTree>,
    cx: &mut VisualTestContext,
    root: &str,
) -> (bool, Vec<TreeEvent>) {
    use minicode_ui::locator::{Find, Target as Locate};
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = events.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(tree, move |_, event: &TreeEvent, _| {
            output.borrow_mut().push(event.clone())
        })
    });
    tree.update(cx, |tree, cx| {
        let target = Target {
            path: root.into(),
            is_dir: true,
            root: true,
        };
        tree.open_menu(target, gpui::point(px(40.), px(40.)), cx)
    });
    let label = Find::Label("Open in Terminal".into());
    let enabled = minicode_launch::testing::locate(cx, &label, Some(Locate::Press)).is_some();
    let item = minicode_launch::testing::locate(cx, &label, None)
        .expect("the menu shows Open in Terminal");
    cx.simulate_click(item.bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let seen = events.borrow().clone();
    (enabled, seen)
}

#[gpui::test]
fn open_in_terminal_is_disabled_while_the_trees_machine_is_not_connected(cx: &mut TestAppContext) {
    let (tree, cx) = tree(cx);
    cx.simulate_resize(gpui::size(px(340.), px(600.)));
    assert_eq!(
        open_in_terminal(&tree, cx, ROOT),
        (false, Vec::new()),
        "React disables the item when terminalMachineConnected is false, so a click does nothing"
    );
}

#[gpui::test]
fn open_in_terminal_opens_the_folder_when_the_machine_is_connected(cx: &mut TestAppContext) {
    let (tree, cx, _server) = served(cx);
    cx.simulate_resize(gpui::size(px(340.), px(600.)));
    tree.update(cx, |tree, cx| {
        tree.set_enabled(true, cx);
        tree.set_root("/Users/demo/code/minicode", None, cx);
    });
    until(&tree, cx, "root entries loaded", |tree| {
        shown(tree, "/Users/demo/code/minicode/src").then_some(())
    });
    assert_eq!(
        open_in_terminal(&tree, cx, "/Users/demo/code/minicode"),
        (
            true,
            vec![TreeEvent::OpenTerminal("/Users/demo/code/minicode".into())]
        )
    );
}

#[gpui::test]
fn explorer_context_menu_offers_open_in_default_browser_only_for_local_html_files(
    cx: &mut TestAppContext,
) {
    use minicode_ui::locator::{Find, Target as Locate};
    use std::sync::{Arc, Mutex};

    let dir = tempfile::tempdir().expect("temp html dir");
    let html = dir.path().join("my report.html");
    std::fs::write(&html, "<h1>Report</h1>").expect("write html");
    let html_str = html.to_string_lossy().into_owned();
    let opened = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = opened.clone();
    cx.update(|cx| {
        cx.set_global(crate::file_actions::DefaultBrowserOverride(Arc::new(
            move |url| {
                sink.lock().expect("opened").push(url.to_owned());
                Ok(())
            },
        )));
    });

    let (tree, cx) = tree(cx);
    cx.simulate_resize(gpui::size(px(340.), px(600.)));
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    let label = Find::Label(crate::file_actions::OPEN_IN_BROWSER_LABEL.into());

    tree.update(cx, |tree, cx| {
        tree.open_menu(
            Target {
                path: format!("{ROOT}/src/main.rs"),
                is_dir: false,
                root: false,
            },
            gpui::point(px(40.), px(40.)),
            cx,
        )
    });
    assert!(
        minicode_launch::testing::locate(cx, &label, Some(Locate::Press)).is_none(),
        "non-HTML files do not offer Open in Default Browser"
    );

    tree.update(cx, |tree, cx| {
        tree.open_menu(
            Target {
                path: html_str.clone(),
                is_dir: false,
                root: false,
            },
            gpui::point(px(40.), px(40.)),
            cx,
        )
    });
    let item = minicode_launch::testing::locate(cx, &label, Some(Locate::Press))
        .expect("local HTML files offer Open in Default Browser");
    cx.simulate_click(item.bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        opened.lock().expect("opened").as_slice(),
        [minicode_app_client::rules::file_preview::local_file_url(&html).expect("encoded url")]
    );

    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let failed = events.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&tree, move |_, event: &TreeEvent, _| {
            failed.borrow_mut().push(event.clone());
        })
    });
    let missing = dir.path().join("gone.html").to_string_lossy().into_owned();
    tree.update(cx, |tree, cx| {
        tree.open_menu(
            Target {
                path: missing,
                is_dir: false,
                root: false,
            },
            gpui::point(px(40.), px(40.)),
            cx,
        )
    });
    let item = minicode_launch::testing::locate(cx, &label, Some(Locate::Press))
        .expect("missing local HTML offers Open in Default Browser");
    cx.simulate_click(item.bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(
        matches!(
            events.borrow().as_slice(),
            [TreeEvent::FileActionFailed(failure)] if failure.reason == "Not found" && failure.offers_copy_path
        ),
        "missing local HTML reports failure with Copy path: {:?}",
        events.borrow()
    );

    tree.update(cx, |tree, cx| {
        tree.local = false;
        tree.open_menu(
            Target {
                path: html_str,
                is_dir: false,
                root: false,
            },
            gpui::point(px(40.), px(40.)),
            cx,
        )
    });
    assert!(
        minicode_launch::testing::locate(cx, &label, Some(Locate::Press)).is_none(),
        "remote Explorer trees never offer Open in Default Browser"
    );
}

#[gpui::test]
fn the_explorer_header_root_and_rows_work_from_the_keyboard(cx: &mut TestAppContext) {
    use minicode_app_core::testing::keyboard::{key, press, tab_to};
    let (tree, cx, _server) = served(cx);
    cx.update(|_, cx| {
        minicode_ui::field::bind_keys(cx);
        bind_keys(cx);
    });
    cx.simulate_resize(gpui::size(px(340.), px(860.)));
    cx.simulate_a11y_activation();
    tree.update(cx, |tree, cx| {
        tree.set_enabled(true, cx);
        tree.set_root("/Users/demo/code/minicode", None, cx);
    });
    until(&tree, cx, "root entries loaded", |tree| {
        shown(tree, "/Users/demo/code/minicode/src").then_some(())
    });
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = events.clone();
    let _events = cx.update(|_, cx| {
        cx.subscribe(&tree, move |_, event: &TreeEvent, _| {
            output.borrow_mut().push(event.clone())
        })
    });
    for (button, folder) in [("New File", false), ("New Folder", true)] {
        press(cx, "Button", button);
        tree.read_with(cx, |tree, _| {
            assert!(
                matches!(tree.naming.as_ref(), Some(Naming::Create { is_dir, .. }) if *is_dir == folder),
                "{button} starts naming"
            )
        });
        minicode_launch::testing::render_frame(cx);
        cx.simulate_keystrokes("escape");
        assert!(tree.read_with(cx, |tree, _| tree.naming.is_none()));
    }
    press(cx, "Button", "Search in files");
    assert_eq!(events.borrow().last(), Some(&TreeEvent::Search));
    tab_to(cx, "TreeItem", "src");
    key(cx, "space");
    assert!(tree.read_with(cx, |tree, _| {
        tree.expanded.contains("/Users/demo/code/minicode/src")
    }));
    until(&tree, cx, "src is listed", |tree| {
        tree.reading.is_empty().then_some(())
    });
    press(cx, "Button", "Collapse All");
    assert!(tree.read_with(cx, |tree, _| tree.expanded.len() <= 1));
    press(cx, "TreeItem", "README.md");
    assert_eq!(
        events.borrow().last(),
        Some(&TreeEvent::Open {
            path: "/Users/demo/code/minicode/README.md".into(),
            pin: false
        })
    );
    press(cx, "Button", "MINICODE");
    assert!(
        !tree.read_with(cx, |tree, _| tree
            .expanded
            .contains("/Users/demo/code/minicode")),
        "the root button collapses the tree"
    );
}

#[gpui::test]
fn a_long_explorer_pages_down_from_its_scrollbar(cx: &mut TestAppContext) {
    let (tree, cx) = tree(cx);
    cx.simulate_resize(gpui::size(px(340.), px(300.)));
    cx.simulate_a11y_activation();
    let entries = (0..80)
        .map(|at| entry(&format!("file-{at:02}.txt"), false))
        .collect();
    list(&tree, entries, cx);
    minicode_app_core::testing::scrolling::page_down_at_the_windows_right_edge(cx);
    assert!(
        tree.read_with(cx, |tree, _| tree.rows.state().logical_scroll_top().item_ix
            > 0),
        "a press below the thumb scrolls a page, as React's overflow-y-auto scrollbar does"
    );
}

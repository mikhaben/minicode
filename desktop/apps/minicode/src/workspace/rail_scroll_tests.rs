use gpui::{Bounds, Modifiers, Pixels, TestAppContext, VisualTestContext, point, px, size};
use minicode_app_client::rules::navigator::SessionSort;

use super::side_panel_tests::{drawn, two_long_projects};
use crate::settings::appearance::{SESSIONS_IN_EXPLORER, lay_out_sessions_in};
use crate::workspace::narrow::tests::open;

fn located(cx: &mut VisualTestContext, id: &str) -> Option<Bounds<Pixels>> {
    cx.update(|window, cx| {
        minicode_ui::locator::start_locating(cx);
        minicode_ui::locator::fresh_frame(window, cx)
            .into_iter()
            .find(|entry| entry.id.as_deref() == Some(id))
            .map(|entry| entry.bounds)
    })
}

fn wheel(cx: &mut VisualTestContext, distance: f32) {
    let list = drawn(cx, "rail-session-list").expect("the session list");
    cx.simulate_mouse_move(list.center(), None, Modifiers::none());
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: list.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-distance))),
        ..Default::default()
    });
    cx.run_until_parked();
}

fn crowded(
    cx: &mut TestAppContext,
) -> (
    gpui::Entity<super::Workspace>,
    &mut VisualTestContext,
    tempfile::TempDir,
) {
    let (workspace, cx, data) = open(cx);
    cx.simulate_resize(size(px(1200.), px(560.)));
    two_long_projects(&workspace, cx);
    cx.run_until_parked();
    (workspace, cx, data)
}

#[gpui::test]
fn the_priority_pinned_heading_sticks_only_within_the_pinned_group(cx: &mut TestAppContext) {
    use minicode_connection::minicode_client::Step;
    use minicode_connection::minicode_protocol::organization::PinsView;

    let (workspace, cx, _data) = crowded(cx);
    workspace.update(cx, |workspace, cx| {
        for (project, id) in [("p", "long-0"), ("q", "long-20")] {
            workspace.apply(
                crate::sessions::Feed::Pins {
                    project_id: project.into(),
                    step: Ok(Step::Snapshot {
                        data: PinsView {
                            project_id: project.into(),
                            session_ids: vec![id.into()],
                        },
                        cursor: "1".into(),
                    }),
                },
                cx,
            );
        }
        workspace.set_session_sort(SessionSort::Priority, cx);
    });
    cx.run_until_parked();

    let list = drawn(cx, "rail-session-list").expect("the session list");
    let heading = drawn(cx, "rail-header-pinned").expect("the in-flow pinned header");
    let first_unpinned = workspace.read_with(cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .position(|row| matches!(&row.item, crate::rail::Item::Session(card) if !card.pinned))
            .expect("the first unpinned session")
    });
    let boundary = workspace.read_with(cx, |workspace, _| {
        workspace
            .rail
            .state()
            .bounds_for_item(first_unpinned)
            .expect("the first unpinned row is in view")
            .top()
    });
    assert!(drawn(cx, "rail-session-pinned-long-0").is_some());
    assert!(drawn(cx, "rail-session-pinned-long-20").is_some());
    assert!(drawn(cx, "sticky-rail-header-pinned").is_none());

    let inside = heading.bottom() - list.top();
    let through = boundary - heading.bottom();
    wheel(cx, inside.as_f32());
    let sticky = drawn(cx, "sticky-rail-header-pinned").expect("the pinned heading sticks");
    assert_eq!(sticky.top(), list.top());

    wheel(cx, (through - px(8.)).as_f32());
    let leaving = drawn(cx, "sticky-rail-header-pinned").expect("the pinned heading slides out");
    assert_eq!(leaving.bottom(), list.top() + px(8.));
    wheel(cx, 9.);
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace
            .rail
            .state()
            .logical_scroll_top()
            .item_ix),
        first_unpinned,
        "the first unpinned session reached the top of the rail"
    );
    assert_eq!(
        drawn(cx, "sticky-rail-header-pinned"),
        None,
        "the pinned heading has scrolled off the rail"
    );

    wheel(cx, -9.);
    assert_eq!(drawn(cx, "sticky-rail-header-pinned"), Some(leaving));
    wheel(cx, -(through - px(8.)).as_f32());
    assert_eq!(drawn(cx, "sticky-rail-header-pinned"), Some(sticky));
    cx.simulate_click(sticky.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(drawn(cx, "sticky-rail-header-pinned").is_none());
    assert!(drawn(cx, "rail-header-pinned").is_some());
    assert!(drawn(cx, "rail-session-pinned-long-0").is_none());
    assert!(drawn(cx, "rail-session-pinned-long-20").is_none());
}

#[gpui::test]
fn the_expanded_rail_scrolls_its_actions_and_projects_header_with_the_sessions(
    cx: &mut TestAppContext,
) {
    let (_workspace, cx, _data) = crowded(cx);
    let list = drawn(cx, "rail-session-list").expect("the session list");
    let new = located(cx, "rail-new").expect("New");
    let header = drawn(cx, "rail-sessions-header").expect("the Projects header");
    let settings = located(cx, "rail-settings").expect("Settings");
    assert!(
        list.contains(&new.center()) && list.contains(&header.center()),
        "New and the Projects header sit inside the scroll area: {new:?} {header:?} {list:?}"
    );
    assert!(!list.contains(&settings.center()), "Settings sits below it");
    assert_eq!(
        header.size.width, list.size.width,
        "the Projects header spans the rail, so Filter and Sort sit at its right edge"
    );
    wheel(cx, 20.);
    assert_eq!(
        located(cx, "rail-new").map(|bounds| bounds.bottom()),
        Some(new.bottom() - px(20.)),
        "New scrolls with the list"
    );
    assert_eq!(
        drawn(cx, "rail-sessions-header").map(|bounds| bounds.top()),
        Some(header.top() - px(20.)),
        "the Projects header scrolls away with it"
    );
    assert_eq!(
        located(cx, "rail-settings"),
        Some(settings),
        "Settings stays put"
    );
    assert!(
        drawn(cx, "sticky-session-heading").is_none(),
        "no sticky heading while the first project's own header is in view"
    );
    wheel(cx, 400.);
    assert!(
        located(cx, "rail-new").is_none_or(|bounds| bounds.bottom() <= list.top()),
        "New has scrolled out of view"
    );
    let sticky = drawn(cx, "sticky-session-heading").expect("the project heading sticks");
    assert_eq!(
        sticky.top(),
        list.top(),
        "the heading sticks to the scroll area's top edge"
    );
    assert_eq!(
        located(cx, "rail-settings"),
        Some(settings),
        "Settings stays put"
    );
}

#[gpui::test]
fn the_collapsed_column_and_explorer_mode_keep_their_headers_above_the_list(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = crowded(cx);
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    cx.run_until_parked();
    let header = drawn(cx, "rail-sessions-header").expect("the docked column's header");
    let list = drawn(cx, "rail-session-list").expect("the docked list");
    assert!(header.bottom() <= list.top());
    wheel(cx, 120.);
    assert_eq!(
        drawn(cx, "rail-sessions-header"),
        Some(header),
        "the docked column's header stays still"
    );
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    cx.update(|_, cx| lay_out_sessions_in(SESSIONS_IN_EXPLORER, cx));
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    cx.run_until_parked();
    let new = located(cx, "rail-new").expect("Explorer mode's New");
    wheel(cx, 120.);
    assert_eq!(
        located(cx, "rail-new"),
        Some(new),
        "Explorer mode's rail actions stay still while its session list scrolls"
    );
}

#[gpui::test]
fn turning_notes_off_keeps_the_first_rail_rows_measured_height_true(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = crowded(cx);
    let rows = |cx: &mut VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        workspace.read_with(cx, |workspace, _| {
            let state = workspace.rail.state();
            (
                state.bounds_for_item(0).expect("the first row"),
                state.bounds_for_item(1).expect("the second row"),
                workspace.rail_chrome_height.get(),
            )
        })
    };
    let (first, second, chrome_before) = rows(cx);
    let header = drawn(cx, "rail-header-project:/work/p").expect("the first project header");
    assert_eq!(
        second.top() - first.top(),
        chrome_before + header.size.height
    );
    let notes = located(cx, "rail-notes").expect("Notes");
    cx.update(|_, cx| {
        cx.set_global(crate::settings::remaining::local::Local {
            notes: false,
            sounds: true,
            suppress_async_ask_notices: false,
            quick_composer: true,
            diff_viewer: "editor".into(),
            follow_up: "steer".into(),
            undo_send: true,
            reveal_unsupported_files: false,
        });
    });
    workspace.update(cx, |_, cx| cx.notify());
    let (first, second, chrome) = rows(cx);
    assert!(located(cx, "rail-notes").is_none(), "Notes left the rail");
    let header = drawn(cx, "rail-header-project:/work/p").expect("the first project header");
    assert_eq!(
        second.top() - first.top(),
        chrome + header.size.height,
        "the first row's measured height follows the chrome it draws"
    );
    assert!(
        chrome <= chrome_before - notes.size.height,
        "the chrome shrank by the Notes row: {chrome_before:?} to {chrome:?}, Notes {:?}",
        notes.size.height
    );
}

fn heading_top(cx: &mut VisualTestContext, project: &str) -> Pixels {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let (sticky, in_flow) = match project {
        "p" => (
            "sticky-rail-header-project:/work/p",
            "rail-header-project:/work/p",
        ),
        "q" => (
            "sticky-rail-header-project:/work/q",
            "rail-header-project:/work/q",
        ),
        _ => unreachable!("two_long_projects lists p and q"),
    };
    cx.debug_bounds(sticky)
        .or_else(|| cx.debug_bounds(in_flow))
        .unwrap_or_else(|| panic!("the {project} heading is drawn"))
        .top()
}

fn largest_step(
    workspace: &gpui::Entity<super::Workspace>,
    cx: &mut VisualTestContext,
    project: &str,
    from: gpui::ListOffset,
    steps: usize,
) -> (f32, Vec<f32>) {
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.rail.state().scroll_to(from);
        window.refresh();
        cx.notify();
    });
    cx.run_until_parked();
    let mut tops = vec![f32::from(heading_top(cx, project))];
    for _ in 0..steps {
        wheel(cx, 1.);
        tops.push(f32::from(heading_top(cx, project)));
    }
    let largest = tops
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0_f32, f32::max);
    (largest, tops)
}

const FLOAT_ROUNDING: Pixels = px(0.001);

fn headings_hand_off_without_a_jump(
    workspace: &gpui::Entity<super::Workspace>,
    cx: &mut VisualTestContext,
    layout: &str,
) {
    let (headers, lead, chrome) = workspace.read_with(cx, |workspace, cx| {
        let headers = workspace
            .rail_items
            .iter()
            .enumerate()
            .filter(|(_, item)| matches!(item.key, crate::rail::RailKey::Header(_)))
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        let chrome = workspace.chrome_in_rail_list(cx);
        let lead = if chrome {
            workspace.rail_chrome_height.get()
        } else {
            px(0.)
        };
        (headers, lead, chrome)
    });
    assert!(
        headers.len() >= 2,
        "{layout}: two project groups: {headers:?}"
    );
    let scroll_to = |cx: &mut VisualTestContext, offset: gpui::ListOffset| {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.rail.state().scroll_to(offset);
            window.refresh();
            cx.notify();
        });
        cx.run_until_parked();
    };
    scroll_to(
        cx,
        gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.),
        },
    );
    let rest = heading_top(cx, "p");
    let (largest, tops) = largest_step(
        workspace,
        cx,
        "p",
        gpui::ListOffset {
            item_ix: 0,
            offset_in_item: (lead - px(4.)).max(px(0.)),
        },
        12,
    );
    assert!(
        largest <= 1.5,
        "{layout}: the first heading jumps {largest} px when it starts sticking: {tops:?}"
    );
    let held = heading_top(cx, "p");
    if !chrome {
        assert!(
            (held - rest).abs() < FLOAT_ROUNDING,
            "{layout}: the heading sticks at {held}, off the {rest} where it rested"
        );
    }
    let before = headers[1] - 1;
    scroll_to(
        cx,
        gpui::ListOffset {
            item_ix: before,
            offset_in_item: px(0.),
        },
    );
    let height = workspace
        .read_with(cx, |workspace, _| {
            workspace.rail.state().bounds_for_item(before)
        })
        .expect("the row above the second group")
        .size
        .height;
    let (largest, tops) = largest_step(
        workspace,
        cx,
        "q",
        gpui::ListOffset {
            item_ix: before,
            offset_in_item: height - px(40.),
        },
        52,
    );
    assert!(
        largest <= 1.5,
        "{layout}: the second heading jumps {largest} px while it pushes the first up and takes over: {tops:?}"
    );
    assert_eq!(
        heading_top(cx, "q"),
        held,
        "{layout}: the second heading sticks where the first did"
    );
}

#[gpui::test]
fn project_headings_hand_off_to_their_sticky_copies_without_a_jump(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = crowded(cx);
    for zoom in [1.0, 1.1] {
        cx.update(|window, cx| window.set_content_zoom(zoom, cx));
        cx.run_until_parked();
        cx.update(|_, cx| lay_out_sessions_in(crate::settings::appearance::SESSIONS_IN_RAIL, cx));
        workspace.update(cx, |workspace, cx| {
            if !workspace.layout.rail_open {
                workspace.toggle_project_rail(cx);
            }
            workspace.set_session_sort(SessionSort::Project, cx)
        });
        cx.run_until_parked();
        headings_hand_off_without_a_jump(&workspace, cx, &format!("rail at {zoom}"));
        workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
        cx.run_until_parked();
        headings_hand_off_without_a_jump(&workspace, cx, &format!("docked column at {zoom}"));
        workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
        cx.update(|_, cx| lay_out_sessions_in(SESSIONS_IN_EXPLORER, cx));
        workspace.update(cx, |workspace, cx| {
            workspace.set_session_sort(SessionSort::Project, cx)
        });
        cx.run_until_parked();
        headings_hand_off_without_a_jump(&workspace, cx, &format!("explorer at {zoom}"));
    }
}

#[gpui::test]
fn a_two_finger_tap_after_a_tab_close_keeps_its_session_menu_until_the_list_really_scrolls(
    cx: &mut TestAppContext,
) {
    use gpui::{MouseButton, ScrollDelta, ScrollWheelEvent};
    use minicode_app_client::rules::workspace_tabs::{new_editor_workspace_tab, new_file_tab};
    let (workspace, cx, _data) = open(cx);
    cx.update(|window, cx| {
        window.activate_window();
        cx.set_reduce_motion(true);
    });
    let tab = |id: &str| {
        new_editor_workspace_tab(
            id.into(),
            format!("pane-{id}"),
            new_file_tab(
                format!("file-{id}"),
                &format!("/work/p/{id}.rs"),
                "/work/p",
                false,
                None,
                None,
            ),
        )
    };
    workspace.update(cx, |workspace, cx| {
        workspace.decks =
            super::decks::Decks::restored(vec![tab("a"), tab("b"), tab("c")], Some("a".into()));
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    let none = Modifiers::none();
    let close = cx
        .debug_bounds("title-tabs-tab-1-close")
        .expect("b's close button")
        .center();
    cx.simulate_mouse_move(close, None, none);
    cx.simulate_click(close, none);
    cx.run_until_parked();
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace
            .decks
            .tabs()
            .iter()
            .map(|tab| tab.id.clone())
            .collect::<Vec<_>>()),
        ["a", "c"]
    );
    let row = workspace.read_with(cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .find_map(|item| match &item.item {
                crate::rail::Item::Session(card) if card.id == "Weekly sync" => {
                    Some(crate::rail::selector(&item.key))
                }
                _ => None,
            })
            .expect("the Weekly sync row")
    });
    let row: &'static str = Box::leak(row.into_boxed_str());
    let at = drawn(cx, row)
        .expect("the Weekly sync row is drawn")
        .center();
    let menu = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, _| {
            workspace.picks.menu.as_ref().map(|(id, _)| id.clone())
        })
    };
    let wheel_at = |cx: &mut VisualTestContext, distance: f32| {
        cx.simulate_event(ScrollWheelEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.), px(-distance))),
            ..Default::default()
        });
    };
    cx.simulate_mouse_move(at, None, none);
    cx.simulate_mouse_down(at, MouseButton::Right, none);
    wheel_at(cx, 0.);
    cx.simulate_mouse_up(at, MouseButton::Right, none);
    cx.run_until_parked();
    assert_eq!(
        menu(cx).as_deref(),
        Some("Weekly sync"),
        "the motionless wheel event macOS sends as two fingers leave the trackpad is not a scroll"
    );
    wheel_at(cx, 20.);
    cx.run_until_parked();
    assert_eq!(menu(cx), None, "a real scroll still closes the menu");
}

#[gpui::test]
fn a_two_finger_tap_on_an_explorer_project_keeps_its_menu_until_the_list_really_scrolls(
    cx: &mut TestAppContext,
) {
    use gpui::{MouseButton, MouseDownEvent, PlatformInput, ScrollDelta, ScrollWheelEvent};
    cx.update(|cx| {
        cx.set_global(minicode_files::desktop_os::DesktopOs {
            copy_file: std::sync::Arc::new(|_| Ok(())),
            list_editors: std::sync::Arc::new(Vec::new),
            open_editor: std::sync::Arc::new(|_, _| Ok(())),
        })
    });
    let (workspace, cx, _data) = crate::workspace::narrow::tests::open_explorer(cx);
    cx.update(|window, cx| {
        window.activate_window();
        cx.set_reduce_motion(true);
    });
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    cx.run_until_parked();
    let at = drawn(cx, "rail-project-/work/p")
        .expect("the project row")
        .center();
    let menu_open = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, _| workspace.projects_ui.menu.is_some())
    };
    let wheel = |position, distance: f32| ScrollWheelEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-distance))),
        ..Default::default()
    };
    let none = Modifiers::none();
    cx.simulate_mouse_move(at, None, none);
    cx.update(|window, cx| {
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                position: at,
                modifiers: none,
                button: MouseButton::Right,
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(PlatformInput::ScrollWheel(wheel(at, 0.)), cx);
    });
    cx.simulate_mouse_up(at, MouseButton::Right, none);
    cx.run_until_parked();
    assert!(
        menu_open(cx),
        "the motionless wheel event macOS sends as two fingers leave the trackpad, \
         arriving before the menu's first frame, is not a scroll"
    );
    let beside_menu = point(at.x - px(20.), at.y);
    cx.simulate_event(wheel(beside_menu, 20.));
    cx.run_until_parked();
    assert!(
        !menu_open(cx),
        "a real scroll over the list still closes the menu"
    );
}

#[gpui::test]
fn the_session_list_leaves_bottom_padding_and_keeps_the_sticky_header_at_the_top(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = crowded(cx);
    let list = drawn(cx, "rail-session-list").expect("the session list");
    for _ in 0..6 {
        wheel(cx, 1000.);
    }
    let last_bounds = workspace.read_with(cx, |workspace, _| {
        let state = workspace.rail.state();
        let count = state.item_count();
        assert!(count > 0);
        state
            .bounds_for_item(count - 1)
            .expect("the last rail item bounds")
    });
    assert!(
        list.bottom() - last_bounds.bottom() >= px(crate::rail::LIST_PAD_X) - px(0.5),
        "the last row leaves bottom padding matching the top: list={list:?} last={last_bounds:?}"
    );
    let sticky = drawn(cx, "sticky-session-heading").expect("the sticky header stays active");
    assert_eq!(
        sticky.top(),
        list.top(),
        "the sticky header sits flush against the list top with no gap"
    );
}

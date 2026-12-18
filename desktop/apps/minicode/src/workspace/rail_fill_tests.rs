use super::*;
use gpui::{Bounds, Pixels, point, px};
use minicode_ui::row_fill::ROW_FILL_INSET;

fn filled(cx: &mut VisualTestContext, fill: gpui::Hsla, within: Bounds<Pixels>) -> Bounds<Pixels> {
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .filter(|quad| quad.background.as_solid() == Some(fill))
            .map(|quad| {
                Bounds::new(
                    point(
                        px(quad.bounds.origin.x.0 / scale),
                        px(quad.bounds.origin.y.0 / scale),
                    ),
                    gpui::size(
                        px(quad.bounds.size.width.0 / scale),
                        px(quad.bounds.size.height.0 / scale),
                    ),
                )
            })
            .find(|quad| quad.intersects(&within))
            .expect("a painted fill inside the row")
    })
}

#[gpui::test]
fn a_hovered_header_and_the_selected_row_below_it_keep_two_points_between_their_fills(
    cx: &mut TestAppContext,
) {
    let (fixture, cx) = windowed(cx);
    let workspace = fixture.workspace().clone();
    let (header, first) = workspace.read_with(cx, |workspace, _| {
        workspace
            .rail_items
            .windows(2)
            .find_map(|pair| match (&pair[0].item, &pair[1].item) {
                (crate::rail::Item::Header { .. }, crate::rail::Item::Session(card))
                    if !card.needs_approval && !card.draft =>
                {
                    Some((pair[0].key.clone(), card.id.clone()))
                }
                _ => None,
            })
            .expect("a header with a settled session right below it")
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_id(&first, window, cx)
    });
    cx.run_until_parked();
    let header_selector: &'static str = Box::leak(crate::rail::selector(&header).into_boxed_str());
    let header_row = cx
        .debug_bounds(header_selector)
        .expect("the header is drawn");
    cx.simulate_mouse_move(header_row.center(), None, gpui::Modifiers::default());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let session_selector = workspace.read_with(cx, |workspace, _| {
        let key = workspace
            .rail_items
            .iter()
            .find(|item| matches!(&item.item, crate::rail::Item::Session(card) if card.id == first))
            .expect("the opened row")
            .key
            .clone();
        Box::leak(crate::rail::selector(&key).into_boxed_str())
    });
    let session_selector: &'static str = session_selector;
    let session_row = cx.debug_bounds(session_selector).expect("the row is drawn");
    let theme = cx.read(|cx| *minicode_ui::theme(cx));
    let hovered = filled(cx, theme.fill_control, header_row);
    let selected = filled(cx, theme.fill_selected, session_row);
    assert_eq!(hovered.bottom(), header_row.bottom() - ROW_FILL_INSET);
    assert_eq!(selected.top(), session_row.top() + ROW_FILL_INSET);
    assert_eq!(
        selected.top() - hovered.bottom(),
        px(2.),
        "the hovered header's fill ends 2 pt above the selected row's fill"
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen capture of a hovered rail header over the selected row; RAIL_FILL_CAPTURE_OUT saves the frame"]
fn capture_a_hovered_header_over_the_selected_row() {
    use crate::session_view::scroll_perf_tests::bench;
    let out = std::path::PathBuf::from(
        std::env::var_os("RAIL_FILL_CAPTURE_OUT").expect("RAIL_FILL_CAPTURE_OUT names a folder"),
    );
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let data = tempfile::tempdir().expect("isolated preferences");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    capture
        .app()
        .update(|cx| crate::settings::runtime::init(data.path(), cx));
    let machines = capture.app().new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let machine = crate::machine::Machine {
        machines,
        id: minicode_connection::machines::MachineId("synthetic".into()),
    };
    let settings = DeviceSettings::load(data.path());
    let window = capture
        .app()
        .open_window(gpui::size(px(900.), px(600.)), |_, cx| {
            cx.new(|cx| Workspace::new(None, settings, None, None, false, cx))
        })
        .expect("off-screen Workspace");
    bench::settle(&mut capture, window.into());
    let summaries = (0..4)
        .map(|index| {
            serde_json::json!({"id":format!("atlas-{index}"), "projectId":"atlas",
            "revision":1, "status":"idle", "createdAt":1, "updatedAt":2 + index,
            "title":format!("Atlas session {index}"), "harness":"claude",
            "cwd":"/synthetic/atlas", "model":"claude:opus", "runtimeMode":"supervised"})
        })
        .collect::<Vec<_>>();
    window
        .update(capture.app(), |workspace, window, cx| {
            workspace.machine = Some(machine);
            workspace.environment_id = Some("synthetic".into());
            workspace.shown_connection = ConnectionState::Connected;
            workspace.restore = Restore::Applied;
            workspace.sessions =
                crate::sessions::SessionList::new(vec![crate::sessions::ProjectRef {
                    id: "atlas".into(),
                    cwd: "/synthetic/atlas".into(),
                    listed: true,
                    look: Default::default(),
                }]);
            workspace
                .sessions
                .apply_snapshot(
                    "atlas",
                    serde_json::from_value(serde_json::json!(summaries)).expect("rows"),
                )
                .expect("synthetic project");
            workspace.set_session_sort(
                minicode_app_client::rules::navigator::SessionSort::Project,
                cx,
            );
            workspace.refresh_rail(cx);
            let first = workspace
                .rail_items
                .windows(2)
                .find_map(|pair| match (&pair[0].item, &pair[1].item) {
                    (crate::rail::Item::Header { .. }, crate::rail::Item::Session(card)) => {
                        Some(card.id.clone())
                    }
                    _ => None,
                })
                .expect("a session right below its header");
            let summary = workspace
                .sessions
                .rows()
                .find(|row| row.id == first)
                .expect("listed")
                .clone();
            workspace.open(&summary, window, cx);
            cx.notify();
        })
        .expect("seed and open");
    bench::settle(&mut capture, window.into());
    let bounds = window
        .update(capture.app(), |workspace, _, _| {
            let header = workspace
                .rail_items
                .windows(2)
                .position(|pair| {
                    matches!(
                        (&pair[0].item, &pair[1].item),
                        (
                            crate::rail::Item::Header { .. },
                            crate::rail::Item::Session(_)
                        )
                    )
                })
                .expect("a header right above a session");
            workspace.rail.state().bounds_for_item(header)
        })
        .expect("read the rail")
        .expect("the header is laid out");
    for _ in 0..2 {
        capture
            .app()
            .update_window(window.into(), |_, window, cx| {
                let header_row = point(
                    bounds.center().x,
                    bounds.bottom() - px(crate::rail::HEADER_HEIGHT / 2.),
                );
                window.simulate_mouse_move(header_row, cx);
                window.refresh();
            })
            .expect("hover the header");
        bench::settle(&mut capture, window.into());
    }
    let image = capture
        .app()
        .capture_screenshot(window.into())
        .expect("rail image");
    std::fs::create_dir_all(&out).expect("capture folder");
    image
        .save(out.join("rail-hovered-header-over-selected-row.png"))
        .expect("save capture");
}

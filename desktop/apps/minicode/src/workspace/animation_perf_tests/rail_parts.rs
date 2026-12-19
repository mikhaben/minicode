use super::*;

fn counted(counters: &[(&'static str, u32)], name: &str) -> u32 {
    counters
        .iter()
        .find(|(counter, _)| *counter == name)
        .map_or(0, |(_, count)| *count)
}

#[test]
fn a_rail_spinner_tick_redraws_the_orbs_without_rendering_a_rail_row_or_a_tab() {
    let mut world = working_workspace(40, OpenSession::Idle, WORKING_SESSIONS);
    world.capture.app().update(|cx| {
        crate::settings::appearance::Preferences {
            orb_style: "dots".into(),
            ..Default::default()
        }
        .apply(cx);
    });
    bench::settle(&mut world.capture, world.window);
    let ticks = measure_ticks(&mut world.capture, world.window);
    assert_eq!(ticks.frames, TICKS, "the rail's orbs draw on every tick");
    assert_eq!(counted(&ticks.counters, "rail rows rendered"), 0);
    assert_eq!(counted(&ticks.counters, "tab strip renders"), 0);
    let workspace = world
        .window
        .downcast::<Workspace>()
        .expect("a Workspace window");
    workspace
        .update(world.capture.app(), |_, _, cx| cx.notify())
        .expect("a change in the Workspace");
    bench::settle(&mut world.capture, world.window);
    let changed = gpui::frame_stats::take();
    assert!(
        counted(&changed.counters, "rail rows rendered") > 0
            && counted(&changed.counters, "tab strip renders") > 0,
        "a change in the Workspace left its rail or tabs as they were: {:?}",
        changed.counters
    );
}

#[test]
fn a_relisted_rail_shows_when_only_the_session_pane_asked_for_the_draw() {
    let mut world = working_workspace(40, OpenSession::Idle, WORKING_SESSIONS);
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    world
        .window
        .downcast::<Workspace>()
        .expect("a Workspace window")
        .update(world.capture.app(), |workspace, _, cx| {
            workspace.refresh_rail(cx);
            let pane = workspace.open.clone().expect("an open session");
            pane.update(cx, |_, cx| cx.notify());
        })
        .expect("a change in the Workspace");
    bench::settle(&mut world.capture, world.window);
    let drawn = gpui::frame_stats::take();
    assert!(
        counted(&drawn.counters, "rail rows rendered") > 0
            && counted(&drawn.counters, "tab strip renders") > 0,
        "the window drew an older rail or strip: {:?}",
        drawn.counters
    );
}

fn sticky_heading_over(world: &mut World, row_offset: f32) -> image::RgbaImage {
    let workspace = world
        .window
        .downcast::<Workspace>()
        .expect("a Workspace window");
    let (bounds, scale) = workspace
        .update(world.capture.app(), |workspace, window, cx| {
            let state = workspace.rail.state();
            state.scroll_to(gpui::ListOffset {
                item_ix: 4,
                offset_in_item: px(row_offset),
            });
            cx.notify();
            (state.viewport_bounds(), window.scale_factor())
        })
        .expect("scroll the rail");
    bench::settle(&mut world.capture, world.window);
    let shot = world
        .capture
        .app()
        .capture_screenshot(world.window)
        .expect("the Metal headless renderer draws the rail");
    let device = |value: gpui::Pixels| (f32::from(value) * scale) as u32;
    image::imageops::crop_imm(
        &shot,
        device(bounds.left()),
        device(bounds.top()),
        device(bounds.size.width - px(SCROLLBAR_LANE)),
        device(px(crate::rail::HEADER_HEIGHT)),
    )
    .to_image()
}

const SCROLLBAR_LANE: f32 = 16.;

#[test]
fn working_orbs_scrolled_under_the_sticky_heading_stay_behind_it() {
    let mut world = working_workspace(40, OpenSession::Idle, VIVID_WORKING_ROWS * 2);
    let covered: Vec<_> = [0., 8., 16., 24.]
        .map(|offset| sticky_heading_over(&mut world, offset))
        .into();
    assert!(
        covered[0]
            .pixels()
            .any(|pixel| pixel != covered[0].get_pixel(0, 0)),
        "the sticky heading is drawn"
    );
    for (step, heading) in covered.iter().enumerate() {
        assert!(
            heading == &covered[0],
            "an orb under the heading shows through it at step {step}"
        );
    }
}

#[test]
fn an_idle_window_parks_the_clock_though_its_tab_keeps_a_hidden_idle_indicator() {
    let mut world = working_workspace(40, OpenSession::Idle, 0);
    let idle = json!([{"id":"scroll","projectId":"p","revision":2,"status":"idle","createdAt":1,"updatedAt":4,
        "title":"Open idle session","harness":"claude","cwd":"/synthetic/working","model":"claude:opus","runtimeMode":"supervised"}]);
    world
        .window
        .downcast::<Workspace>()
        .expect("a Workspace window")
        .update(world.capture.app(), |workspace, _, cx| {
            workspace
                .sessions
                .apply_snapshot("p", serde_json::from_value(idle).expect("an idle row"))
                .expect("idle project");
            workspace.refresh_rail(cx);
            cx.notify();
        })
        .expect("settle the open session");
    let settled = minicode_ui::scrollbar::GONE_AFTER + std::time::Duration::from_secs(1);
    world.capture.app().advance_clock(settled);
    bench::settle(&mut world.capture, world.window);
    let cost = elapse_ticks(&mut world.capture, world.window);
    assert_eq!(
        cost.frames, 0,
        "an idle window drew for {:?}: {:?}",
        cost.origins, cost.rendered
    );
    assert!(
        !world
            .capture
            .app()
            .update(|cx| minicode_ui::motion::running(cx)),
        "nothing visible animates, yet the clock runs"
    );
}

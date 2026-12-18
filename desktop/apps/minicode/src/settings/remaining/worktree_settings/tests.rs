use super::*;
use crate::settings::flow_tests::{Fixture, until};
use gpui::{TestAppContext, px};
use minicode_ui::locator::{Find, Target};

#[gpui::test]
fn project_worktrees_hold_the_picker_create_and_refresh_in_one_header_row(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|_, cx| {
        WorktreeSettings::new(fixture.machine.clone(), String::new(), false, cx)
    });
    cx.simulate_resize(gpui::size(px(1440.), px(1600.)));
    until(cx, "worktrees load", |cx| {
        page.read(cx).worktrees.read(cx).data().is_some()
    });
    let centre = |cx: &mut gpui::VisualTestContext, id: &str| {
        minicode_launch::testing::locate(cx, &Find::Id(id.into()), Some(Target::Press))
            .unwrap_or_else(|| panic!("{id} in Project worktrees"))
            .bounds
            .center()
            .y
    };
    let create = centre(cx, "worktrees-create");
    for id in ["project-picker", "worktrees-refresh"] {
        let other = centre(cx, id);
        assert!(
            (other - create).abs() < px(1.),
            "{id} centre {other:?} is not on Create worktree's header row at {create:?}"
        );
    }
}

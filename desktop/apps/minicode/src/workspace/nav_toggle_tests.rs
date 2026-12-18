use std::any::TypeId;

use super::*;
use minicode_ui::locator::Find;

fn press(cx: &mut VisualTestContext, id: &str) {
    let found = minicode_launch::testing::locate(cx, &Find::Id(id.into()), None)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    cx.simulate_click(found.bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

fn expand_rail(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    workspace.update(cx, |workspace, cx| {
        workspace.toggle_project_rail(cx);
        workspace
            .rail
            .state()
            .scroll_to(gpui::ListOffset::default());
    });
    cx.run_until_parked();
}

fn automations_shown(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> bool {
    workspace.read_with(cx, |workspace, _| workspace.automations_view().is_some())
}

fn palettes(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
    workspace.read_with(cx, |workspace, cx| {
        workspace
            .overlays
            .read(cx)
            .layers()
            .iter()
            .filter(|layer| layer.entity_type() == TypeId::of::<crate::palette::PaletteView>())
            .count()
    })
}

#[gpui::test]
fn clicking_the_shown_destination_again_keeps_it_shown(cx: &mut TestAppContext) {
    let (fixture, _view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    cx.run_until_parked();
    press(cx, "compact-automations");
    assert!(automations_shown(&workspace, cx));
    press(cx, "compact-automations");
    assert!(
        automations_shown(&workspace, cx),
        "the shown destination ignores a second click"
    );
    press(cx, "compact-sessions");
    assert!(workspace.read_with(cx, |workspace, _| workspace.deck_shown()));
    press(cx, "compact-sessions");
    assert!(
        workspace.read_with(cx, |workspace, _| workspace.deck_shown()),
        "Sessions stays shown"
    );
    expand_rail(&workspace, cx);
    press(cx, "rail-automations");
    assert!(automations_shown(&workspace, cx));
    press(cx, "rail-automations");
    assert!(automations_shown(&workspace, cx));
}

#[gpui::test]
fn search_toggles_the_palette_from_both_rails(cx: &mut TestAppContext) {
    let (fixture, _view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    cx.run_until_parked();
    press(cx, "compact-search");
    assert_eq!(
        palettes(&workspace, cx),
        1,
        "the first click opens the palette"
    );
    press(cx, "compact-search");
    assert_eq!(palettes(&workspace, cx), 0, "the second click closes it");
    expand_rail(&workspace, cx);
    press(cx, "rail-search");
    assert_eq!(palettes(&workspace, cx), 1);
    press(cx, "rail-search");
    assert_eq!(palettes(&workspace, cx), 0);
}

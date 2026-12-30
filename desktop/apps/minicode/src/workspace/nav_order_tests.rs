use gpui::{
    Bounds, Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext,
    point, px,
};
use minicode_ui::reorder::MAKE_ROOM;

use super::Layout;
use crate::device::DeviceSettings;
use crate::settings::remaining::local::Local;
use crate::workspace::narrow::tests::open;
use crate::workspace::{Menu, Workspace};

const SAVED: &str = "minicode.navOrder";
const ACTIONS: [&str; 7] = [
    "new",
    "search",
    "jobs",
    "inbox",
    "notes",
    "automations",
    "sessions",
];

fn located(cx: &mut VisualTestContext, id: &str) -> Option<Bounds<Pixels>> {
    cx.update(|window, cx| {
        minicode_ui::locator::start_locating(cx);
        minicode_ui::locator::fresh_frame(window, cx)
            .into_iter()
            .find(|entry| entry.id.as_deref() == Some(id))
            .map(|entry| entry.bounds)
    })
}

fn place(cx: &mut VisualTestContext, id: &str) -> Bounds<Pixels> {
    located(cx, id).unwrap_or_else(|| panic!("{id} is drawn"))
}

fn order(cx: &mut VisualTestContext, rail: &str) -> Vec<&'static str> {
    let mut rows = ACTIONS
        .into_iter()
        .filter_map(|action| Some((action, located(cx, &format!("{rail}-{action}"))?)))
        .collect::<Vec<_>>();
    rows.sort_by(|(_, a), (_, b)| f32::from(a.top()).total_cmp(&f32::from(b.top())));
    rows.into_iter().map(|(action, _)| action).collect()
}

fn hold(cx: &mut VisualTestContext, id: &str, to: Point<Pixels>) {
    let from = place(cx, id).center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        from + point(px(0.), px(6.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.run_until_parked();
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.read(|cx| cx.has_active_drag()), "a real drag starts");
}

fn release(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    settle(cx);
}

fn settle(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(MAKE_ROOM.duration);
    cx.run_until_parked();
}

fn new_menu_open(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> bool {
    workspace.read_with(cx, |workspace, _| {
        matches!(workspace.menu, Some(Menu::New { .. }))
    })
}

#[gpui::test]
fn a_dragged_action_keeps_its_place_in_both_rails_and_after_a_restart(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open(cx);
    assert_eq!(order(cx, "rail"), ACTIONS[..6], "Jobs starts below Search");
    let over_inbox = place(cx, "rail-inbox").center();
    hold(cx, "rail-automations", over_inbox);
    release(cx, over_inbox);
    assert_eq!(
        order(cx, "rail"),
        ["new", "search", "jobs", "automations", "inbox", "notes"]
    );
    assert!(
        workspace.read_with(cx, |workspace, _| workspace.automations.is_none()),
        "a drag is not a click"
    );

    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    cx.run_until_parked();
    let compact = [
        "new",
        "search",
        "jobs",
        "automations",
        "inbox",
        "notes",
        "sessions",
    ];
    assert_eq!(order(cx, "compact"), compact);

    workspace.update(cx, |workspace, cx| {
        workspace.layout = Layout::load(&DeviceSettings::load(data.path()));
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(order(cx, "compact"), compact);
}

#[gpui::test]
fn a_dragged_action_moves_only_vertically_and_stops_at_the_ends_of_its_block(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = open(cx);
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    cx.run_until_parked();
    let (first, own, last) = (
        place(cx, "compact-new"),
        place(cx, "compact-search"),
        place(cx, "compact-sessions"),
    );
    let (toggle, settings) = (place(cx, "compact-expand"), place(cx, "compact-settings"));
    let below = settings.center() + point(px(90.), px(40.));
    hold(cx, "compact-search", below);
    let held = place(cx, "compact-search");
    assert_eq!(held.left(), own.left());
    assert_eq!(held.top(), last.top());
    cx.simulate_mouse_move(
        point(px(200.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.run_until_parked();
    let held = place(cx, "compact-search");
    assert_eq!(held.left(), own.left());
    assert_eq!(held.top(), first.top());
    cx.simulate_mouse_move(below, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    release(cx, below);
    assert_eq!(order(cx, "compact").last(), Some(&"search"));
    assert_eq!(place(cx, "compact-expand"), toggle);
    assert_eq!(place(cx, "compact-settings"), settings);
}

#[gpui::test]
fn dropping_last_keeps_the_hidden_actions_where_they_were(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open(cx);
    let notes = |shown| Local {
        notes: shown,
        sounds: true,
        suppress_async_ask_notices: false,
        quick_composer: true,
        diff_viewer: "editor".into(),
        follow_up: "steer".into(),
        undo_send: true,
        reveal_unsupported_files: false,
    };
    cx.update(|_, cx| cx.set_global(notes(false)));
    workspace.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let end = place(cx, "rail-automations").center();
    hold(cx, "rail-search", end);
    release(cx, end);
    assert_eq!(
        order(cx, "rail"),
        ["new", "jobs", "inbox", "automations", "search"]
    );
    assert_eq!(
        DeviceSettings::load(data.path()).get(SAVED),
        Some(r#"["new","jobs","inbox","notes","automations","search","sessions"]"#)
    );
    cx.update(|_, cx| cx.set_global(notes(true)));
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    cx.run_until_parked();
    assert_eq!(
        order(cx, "compact"),
        [
            "new",
            "jobs",
            "inbox",
            "notes",
            "automations",
            "search",
            "sessions"
        ]
    );
}

#[gpui::test]
fn escape_puts_a_dragged_action_back_and_a_plain_click_still_opens_it(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open(cx);
    let over_inbox = place(cx, "rail-inbox").center();
    hold(cx, "rail-new", over_inbox);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    settle(cx);
    release(cx, over_inbox);
    assert_eq!(order(cx, "rail"), ACTIONS[..6]);
    assert_eq!(DeviceSettings::load(data.path()).get(SAVED), None);
    assert!(!new_menu_open(&workspace, cx));
    let new = place(cx, "rail-new").center();
    cx.simulate_click(new, Modifiers::none());
    cx.run_until_parked();
    assert!(new_menu_open(&workspace, cx));
}

#[gpui::test]
fn an_older_saved_order_drops_unknown_actions_and_gains_the_missing_ones(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open(cx);
    let mut settings = DeviceSettings::load(data.path());
    settings
        .set(SAVED, r#"["inbox","retired","inbox","new"]"#)
        .expect("a synthetic saved order");
    workspace.update(cx, |workspace, cx| {
        workspace.layout = Layout::load(&settings);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(
        order(cx, "rail"),
        ["inbox", "new", "search", "jobs", "notes", "automations"]
    );
}

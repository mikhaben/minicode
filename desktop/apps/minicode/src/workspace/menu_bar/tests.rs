use gpui::{Modifiers, TestAppContext};

use super::*;
use crate::device::DeviceSettings;

fn labels(menu: BarMenu) -> Vec<&'static str> {
    entries(menu, false, true)
        .iter()
        .map(|entry| match entry {
            BarEntry::Item { label, .. } => *label,
            BarEntry::Separator => "—",
        })
        .collect()
}

#[test]
fn the_menus_list_menu_bar_tsx_items_in_order() {
    assert_eq!(
        labels(BarMenu::File),
        [
            "New Tab",
            "New Terminal",
            "New Window",
            "—",
            "Autosave",
            "—",
            "Open Project…",
            "Search…",
            "Go to File…",
            "Find in Files…",
            "—",
            "Close Pane",
            "Close Other Tabs",
            "Close All Tabs",
        ]
    );
    assert_eq!(
        labels(BarMenu::View),
        [
            "Toggle Sidebar",
            "Toggle Session Sidebar",
            "Inbox",
            "Notes",
            "Toggle Terminal",
            "Switch Recent Model…",
            "Choose Model…",
            "Show Changes",
            "—",
            "Zoom In",
            "Zoom Out",
            "Reset Zoom",
        ]
    );
    assert_eq!(
        labels(BarMenu::Terminal),
        ["New Terminal", "Toggle Terminal"]
    );
    let offline = entries(BarMenu::Terminal, false, false);
    assert!(matches!(offline[0], BarEntry::Item { disabled: true, .. }));
}

#[test]
fn only_a_lone_alt_tap_toggles_the_bar() {
    let mut bar = MenuBar::default();
    let none = Modifiers::default();
    let alt_shift = Modifiers {
        alt: true,
        shift: true,
        ..Modifiers::default()
    };

    bar.alt_changed(&Modifiers::alt());
    bar.key_pressed();
    bar.alt_changed(&none);
    assert!(!bar.open, "Alt held for a shortcut");

    bar.alt_changed(&Modifiers::alt());
    bar.alt_changed(&alt_shift);
    bar.alt_changed(&none);
    assert!(!bar.open, "Alt with another modifier");

    bar.alt_changed(&Modifiers::alt());
    assert!(bar.alt_changed(&none));
    assert!(bar.open);

    bar.active = Some(BarMenu::View);
    bar.alt_changed(&Modifiers::alt());
    bar.alt_changed(&none);
    assert!(!bar.open);
    assert_eq!(bar.active, None);
}

#[gpui::test]
fn a_clicked_menu_opens_hovering_switches_it_and_show_changes_opens_the_changes_column(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("a temporary data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::new(
            None,
            DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        );
        workspace.menu_bar.enabled = true;
        workspace.menu_bar.open = true;
        workspace.layout.sessions_open = false;
        workspace
    });
    cx.run_until_parked();
    let file = cx.debug_bounds("menu-bar-File").expect("the File button");
    cx.simulate_click(file.center(), Modifiers::default());
    cx.run_until_parked();
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace.menu_bar.active),
        Some(BarMenu::File)
    );
    let view = cx.debug_bounds("menu-bar-View").expect("the View button");
    cx.simulate_mouse_move(view.center(), None, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace.menu_bar.active),
        Some(BarMenu::View)
    );
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.run_bar_command(SHOW_CHANGES, window, cx)
    });
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(workspace.sidebar, Sidebar::Changes);
        assert!(workspace.column_open(cx), "the side panel opens on Changes");
        assert!(!workspace.menu_bar.open);
        assert_eq!(workspace.menu_bar.active, None);
    });
}

#[gpui::test]
fn tab_reaches_each_menu_button_by_name_and_enter_opens_its_menu(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("a temporary data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::new(
            None,
            DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        );
        workspace.menu_bar.enabled = true;
        workspace.menu_bar.open = true;
        workspace
    });
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let focused_name = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
            .and_then(|tree| tree.focused())
            .map(|control| (control.role, control.name))
    };
    let mut reached = None;
    for _ in 0..64 {
        cx.update(|window, cx| window.focus_next(cx));
        if let Some((role, name)) = focused_name(cx)
            && name == "View"
        {
            reached = Some(role);
            break;
        }
    }
    assert_eq!(
        reached.as_deref(),
        Some("Button"),
        "the View trigger is a named, reachable button"
    );
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").expect("Enter"),
    });
    cx.run_until_parked();
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace.menu_bar.active),
        Some(BarMenu::View),
        "Enter on the focused trigger opens its menu"
    );
}

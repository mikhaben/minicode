use std::cell::RefCell;
use std::rc::Rc;

use gpui::{AppContext, Modifiers, TestAppContext};
use minibot_native::settings::{DeviceStore, Page, Settings, SettingsEvent};
use minicode_theme::MiniMode;

#[gpui::test]
fn a_notification_toggle_persists_only_on_this_device(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated device");
    let other = tempfile::tempdir().expect("other isolated device");
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Day)));
    let (_, cx) = cx.add_window_view(|_, _| {
        let mut settings = Settings::new(root.path(), Page::Notifications);
        settings.notifications_available = true;
        settings
    });
    cx.run_until_parked();
    let toggle = cx
        .debug_bounds("notifications-enabled")
        .expect("notification toggle");
    cx.simulate_click(toggle.center(), Modifiers::none());
    assert!(
        DeviceStore::new(root.path())
            .read()
            .expect("saved device")
            .notifications_enabled
    );
    assert!(
        !DeviceStore::new(other.path())
            .read()
            .expect("other device")
            .notifications_enabled
    );
}

#[gpui::test]
fn machine_owned_page_captures_only_the_chosen_machine(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated device");
    let settings = cx.new(|_| {
        let mut settings = Settings::new(root.path(), Page::Appearance);
        settings.machine = Some("machine-a".into());
        settings
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let received = events.clone();
    cx.update(|cx| {
        cx.subscribe(&settings, move |_, event: &SettingsEvent, _| {
            if let SettingsEvent::Page { machine, .. } = event {
                received.borrow_mut().push(machine.clone());
            }
        })
        .detach()
    });
    settings.update(cx, |settings, cx| settings.select(Page::Engine, cx));
    settings.update(cx, |settings, cx| {
        settings.machine = Some("machine-b".into());
        settings.select(Page::Accounts, cx);
    });
    assert_eq!(
        *events.borrow(),
        vec![Some("machine-a".into()), Some("machine-b".into())]
    );
}

#[test]
fn corrupt_device_preferences_report_the_path_instead_of_silently_resetting() {
    let root = tempfile::tempdir().expect("isolated device");
    std::fs::write(root.path().join("settings-device.json"), b"{broken").expect("plant corruption");
    assert!(
        DeviceStore::new(root.path())
            .read()
            .expect_err("corrupt")
            .contains("settings-device.json")
    );
}

#[gpui::test]
fn the_machines_notice_dot_tracks_the_current_notice_instead_of_staying_on(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated device");
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Night)));
    let (settings, cx) = cx.add_window_view(|_, _| {
        let mut settings = Settings::new(root.path(), Page::Appearance);
        settings.machines_notice = true;
        settings
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-machines-notice").is_some());
    settings.update(cx, |settings, cx| {
        settings.machines_notice = false;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-machines-notice").is_none());
}

#[gpui::test]
fn a_machine_page_with_no_machine_offers_pairing(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated device");
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Day)));
    let (settings, cx) = cx.add_window_view(|_, _| {
        let mut settings = Settings::new(root.path(), Page::Accounts);
        settings.name = "Pip".into();
        settings
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("state-panel").is_some());
    let pair = cx.debug_bounds("settings-pair").expect("Pair a machine");
    cx.simulate_click(pair.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| settings.read(cx).page), Page::Machines);
}

#[gpui::test]
fn settings_keeps_the_close_target_round_and_the_page_clear_of_it(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated device");
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Night)));
    let (_, cx) = cx.add_window_view(|_, _| Settings::new(root.path(), Page::Appearance));
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
    cx.run_until_parked();
    let close = cx.debug_bounds("settings-close").expect("Close settings");
    assert_eq!(close.size, gpui::size(gpui::px(42.), gpui::px(42.)));
    let page = cx
        .debug_bounds("settings-content")
        .expect("settings content");
    assert_eq!(page.origin.x, gpui::px(284.));
    assert_eq!(page.origin.y, gpui::px(40.));
    assert_eq!(page.size.width, gpui::px(898.));
}

#[gpui::test]
fn control_audit_every_settings_navigation_button_selects_its_page_and_close_emits(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated device");
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Night)));
    let (settings, cx) = cx.add_window_view(|_, _| {
        let mut settings = Settings::new(root.path(), Page::Appearance);
        settings.synthetic = true;
        settings.mac = true;
        settings.notifications_available = true;
        settings
    });
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(1000.)));
    let closed = Rc::new(std::cell::Cell::new(false));
    let received = closed.clone();
    cx.update(|_, cx| {
        cx.subscribe(&settings, move |_, event: &SettingsEvent, _| {
            if matches!(event, SettingsEvent::Closed) {
                received.set(true);
            }
        })
        .detach()
    });
    for page in Page::GROUPS.iter().flat_map(|group| group.iter()) {
        cx.run_until_parked();
        let id = format!("settings-nav-{page:?}");
        let button = cx
            .debug_bounds(Box::leak(id.into_boxed_str()))
            .expect("navigation button");
        cx.simulate_click(button.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(&settings.read_with(cx, |settings, _| settings.page), page);
    }
    let close = cx.debug_bounds("settings-close").expect("Close settings");
    cx.simulate_click(close.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(closed.get());
}

#[gpui::test]
fn control_audit_every_appearance_choice_persists_its_selected_value(cx: &mut TestAppContext) {
    use minibot_native::settings::appearance::{FeedWidth, SideChats, ThemeChoice};
    let root = tempfile::tempdir().expect("isolated device");
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Night)));
    let (_settings, cx) = cx.add_window_view(|_, _| Settings::new(root.path(), Page::Appearance));
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(1400.)));
    let mut press = |id: &'static str| {
        cx.run_until_parked();
        let button = cx.debug_bounds(id).expect(id);
        cx.simulate_click(button.center(), Modifiers::none());
        cx.run_until_parked();
        DeviceStore::new(root.path())
            .read()
            .expect("saved appearance")
    };
    for (id, expected) in [
        ("theme-Light", ThemeChoice::Light),
        ("theme-Dark", ThemeChoice::Dark),
        ("theme-System", ThemeChoice::System),
    ] {
        assert_eq!(press(id).theme, expected);
    }
    for (id, expected) in [
        ("feed-Wide", FeedWidth::Wide),
        ("feed-Normal", FeedWidth::Normal),
    ] {
        assert_eq!(press(id).feed_width, expected);
    }
    for (id, expected) in [
        ("side-Columns", SideChats::Columns),
        ("side-Tabs", SideChats::Tabs),
    ] {
        assert_eq!(press(id).side_chats, expected);
    }
}

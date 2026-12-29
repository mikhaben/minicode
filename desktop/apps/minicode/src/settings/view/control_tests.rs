use super::*;
use crate::settings::flow_tests::{Fixture, until};
use gpui::{Modifiers, TestAppContext, VisualTestContext, point, size};

fn mount(cx: &mut TestAppContext) -> (Entity<SettingsView>, &mut VisualTestContext, Fixture) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    cx.update(minicode_ui::locator::start_locating);
    let runtime = cx.read(|cx| {
        cx.global::<super::super::runtime::SettingsRuntime>()
            .clone()
    });
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        SettingsView::new(
            vec![SettingsTarget {
                name: "Synthetic machine".into(),
                machine: fixture.machine.clone(),
            }],
            runtime.store,
            runtime.shortcuts,
            cx,
        )
    });
    cx.simulate_resize(size(px(1440.), px(900.)));
    cx.simulate_a11y_activation();
    (view, cx, fixture)
}

pub(crate) use minicode_app_core::testing::controls::{
    bounds, click, click_role, press, press_debug,
};

#[gpui::test]
fn providers_machine_picker_sits_with_the_page_heading(cx: &mut TestAppContext) {
    let (view, cx, fixture) = mount(cx);
    view.update(cx, |view, cx| {
        view.targets.push(SettingsTarget {
            name: "Remote fixture".into(),
            machine: Machine {
                machines: fixture.machine.machines.clone(),
                id: minicode_connection::machines::MachineId("fixture-remote".into()),
            },
        });
        view.select("clis".into(), cx);
    });
    minicode_launch::testing::render_frame(cx);
    let title = cx
        .debug_bounds("settings-page-heading")
        .expect("Providers heading");
    let picker = bounds(cx, "Machine: Synthetic machine");
    assert!(picker.left() > title.right());
    assert!((picker.center().y - title.center().y).abs() < px(5.));
    click(cx, "Machine: Synthetic machine");
    click(cx, "Remote fixture");
    assert_eq!(view.read_with(cx, |view, _| view.selected), 1);
}

#[gpui::test]
fn chat_machine_picker_sits_with_the_page_heading_for_machine_held_sections(
    cx: &mut TestAppContext,
) {
    let (view, cx, fixture) = mount(cx);
    cx.simulate_resize(size(px(1440.), px(1800.)));
    view.update(cx, |view, cx| {
        view.targets.push(SettingsTarget {
            name: "Remote fixture".into(),
            machine: Machine {
                machines: fixture.machine.machines.clone(),
                id: minicode_connection::machines::MachineId("fixture-remote".into()),
            },
        });
        view.select("chat".into(), cx);
    });
    let data = cx.update(|_, cx| {
        minicode_app_core::machine_settings::Data::shared(fixture.machine.clone(), cx)
    });
    until(
        cx,
        "chat settings and model catalogs settle before opening the picker",
        |cx| {
            data.read(cx).loaded
                && minicode_connection::model_catalogs::ModelCatalogs::read_shared(cx)
                    .and_then(|catalogs| catalogs.state(&fixture.machine.id, None))
                    .is_some_and(|state| {
                        state.settled(&minicode_app_client::rules::catalog::HARNESSES)
                    })
        },
    );
    minicode_launch::testing::render_frame(cx);
    let title = cx
        .debug_bounds("settings-page-heading")
        .expect("Chat heading");
    let picker = bounds(cx, "Machine: Synthetic machine");
    assert!(picker.left() > title.right());
    assert!((picker.center().y - title.center().y).abs() < px(5.));
    click(cx, "Machine: Synthetic machine");
    click(cx, "Remote fixture");
    assert_eq!(view.read_with(cx, |view, _| view.selected), 1);
    click(cx, "Machine: Remote fixture");
    click(cx, "Synthetic machine");
    assert_eq!(view.read_with(cx, |view, _| view.selected), 0);
}

#[gpui::test]
fn every_visible_settings_navigation_button_opens_its_named_page(cx: &mut TestAppContext) {
    let (view, cx, _fixture) = mount(cx);
    for group in super::super::sections::GROUPS {
        for &(page, label) in group.sections {
            click(cx, label);
            view.read_with(cx, |view, _| assert_eq!(view.page(), page, "{label}"));
        }
    }
    click(cx, "Search settings");
    cx.simulate_input("Sounds");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        view.read_with(cx, |view, _| view.page().to_owned()),
        "general"
    );
    assert!(view.read_with(cx, |view, cx| view.search.read(cx).text().is_empty()));
    let dismissed = std::rc::Rc::new(std::cell::Cell::new(false));
    let observed = dismissed.clone();
    let _event =
        cx.update(|_, cx| cx.subscribe(&view, move |_, _: &Dismiss, _| observed.set(true)));
    click(cx, "Back");
    assert!(dismissed.get());
}

#[gpui::test]
fn general_visible_switches_save_their_local_or_machine_choice(cx: &mut TestAppContext) {
    use crate::settings::remaining::local::{Local, NOTES, QUICK_COMPOSER, SOUNDS};
    use minicode_app_core::machine_settings::Data;
    let (view, cx, fixture) = mount(cx);
    view.update(cx, |view, cx| view.select("general".into(), cx));
    let data = cx.update(|_, cx| Data::shared(fixture.machine.clone(), cx));
    until(cx, "general settings loaded", |cx| data.read(cx).app_loaded);
    let store = view.read_with(cx, |view, _| view.store.clone());
    for (label, key) in [
        ("Sounds", SOUNDS),
        ("Notes", NOTES),
        ("Quick composer", QUICK_COMPOSER),
    ] {
        let before = Local::load(&store);
        click(cx, label);
        assert_eq!(
            store.borrow().get(key),
            Some("0"),
            "{label} starts enabled and saves off"
        );
        click(cx, label);
        let after = Local::load(&store);
        assert_eq!(
            (after.sounds, after.notes, after.quick_composer),
            (before.sounds, before.notes, before.quick_composer)
        );
    }
    let before = data.read_with(cx, |data, _| data.values().app.notifications_enabled);
    click(cx, "Notifications");
    until(cx, "notification choice served", |cx| {
        let data = data.read(cx);
        data.values().app.notifications_enabled != before
            && !data.disabled("notifications.enabled", cx)
    });
}

#[gpui::test]
fn appearance_visible_sliders_swatches_glass_and_restore_persist_their_changes(
    cx: &mut TestAppContext,
) {
    let (view, cx, _fixture) = mount(cx);
    view.update(cx, |view, cx| view.select("appearance".into(), cx));
    let page = view.read_with(cx, |view, _| view.appearance.clone().expect("appearance"));
    for label in [
        "Hue",
        "Saturation",
        "Background lightness",
        "Sidebar opacity",
        "Blur radius",
    ] {
        let before = page.read_with(cx, |page, _| {
            serde_json::to_value(&page.prefs).expect("preferences")
        });
        let track = bounds(cx, label);
        cx.simulate_click(
            point(track.left() + track.size.width * 0.7, track.center().y),
            Modifiers::none(),
        );
        let after = page.read_with(cx, |page, _| {
            serde_json::to_value(&page.prefs).expect("preferences")
        });
        assert_ne!(before, after, "{label} changes its preference");
    }
    for label in ["Blue", "Violet", "Pink", "Red", "Amber", "Green", "Default"] {
        let before = page.read_with(cx, |page, _| page.prefs.accent.clone());
        click(cx, label);
        let after = page.read_with(cx, |page, _| page.prefs.accent.clone());
        assert_ne!(before, after, "{label} selects its accent");
    }
    click(cx, "Custom color");
    assert!(
        minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Label("Hex color".into()),
            None
        )
        .is_some()
    );
    cx.simulate_keystrokes("escape");
    let before = page.read_with(cx, |page, _| page.prefs.body_glass);
    click(cx, "Main pane glass");
    assert_ne!(page.read_with(cx, |page, _| page.prefs.body_glass), before);
    click(cx, "Restore defaults");
    let store = view.read_with(cx, |view, _| view.store.clone());
    assert_eq!(
        super::super::appearance::Preferences::load(&store.borrow()).expect("saved defaults"),
        super::super::appearance::Preferences::default()
    );
}

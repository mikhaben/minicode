use super::*;
use crate::settings::flow_tests::Fixture;
use gpui::{TestAppContext, VisualTestContext};
use minicode_ui::a11y::{Control, Tree};

fn mounted(cx: &mut TestAppContext) -> (Entity<SettingsView>, &mut VisualTestContext, Fixture) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    cx.update(minicode_ui::locator::start_locating);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let runtime = cx
            .global::<super::super::runtime::SettingsRuntime>()
            .clone();
        let mut view = SettingsView::new(
            vec![SettingsTarget {
                name: "Synthetic machine".into(),
                machine: fixture.machine.clone(),
            }],
            runtime.store,
            runtime.shortcuts,
            cx,
        );
        view.select("appearance".into(), cx);
        view
    });
    cx.simulate_a11y_activation();
    (view, cx, fixture)
}

fn controls(cx: &mut VisualTestContext) -> Vec<Control> {
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, _| Tree::read(window))
        .expect("native reader tree")
        .controls()
}

#[gpui::test]
fn settings_navigation_uses_named_buttons_not_tabs(cx: &mut TestAppContext) {
    let (_view, cx, _fixture) = mounted(cx);
    let controls = controls(cx);
    for group in super::super::sections::GROUPS {
        for &(_, label) in group.sections {
            assert!(
                controls.contains(&Control::new("Button", label)),
                "button {label}: {controls:?}"
            );
            assert!(!controls.contains(&Control::new("Tab", label)));
        }
    }
}

#[gpui::test]
fn accent_swatches_use_reacts_capitalized_names(cx: &mut TestAppContext) {
    let (_view, cx, _fixture) = mounted(cx);
    let controls = controls(cx);
    for label in ["Default", "Blue", "Violet", "Pink", "Red", "Amber", "Green"] {
        assert!(
            controls.contains(&Control::new("Button", label)),
            "swatch {label}: {controls:?}"
        );
    }
}

#[gpui::test]
fn settings_search_is_a_named_combobox(cx: &mut TestAppContext) {
    let (_view, cx, _fixture) = mounted(cx);
    assert!(controls(cx).contains(&Control::new("ComboBox", "Search settings")));
}

#[gpui::test]
fn settings_header_exposes_both_history_buttons_with_shortcuts(cx: &mut TestAppContext) {
    let (_view, cx, _fixture) = mounted(cx);
    let controls = controls(cx);
    for label in ["Back (⌘[)", "Forward (⌘])"] {
        assert!(
            controls.contains(&Control::new("Button", label)),
            "{label}: {controls:?}"
        );
    }
    let located = cx.update(minicode_ui::locator::fresh_frame);
    for id in ["back", "forward"] {
        let entry = located
            .iter()
            .find(|entry| entry.id.as_deref() == Some(id))
            .unwrap_or_else(|| panic!("settings header {id}"));
        assert_eq!(
            entry.target,
            minicode_ui::locator::Target::Surface,
            "disabled settings header {id} stays non-pressable"
        );
    }
}

#[gpui::test]
fn pairing_keeps_the_connections_page_drawn_and_reuses_it_after_cancel(cx: &mut TestAppContext) {
    let (view, cx, _fixture) = mounted(cx);
    view.update(cx, |view, cx| view.select("machines".into(), cx));
    let page = view.read_with(cx, |view, _| {
        view.panel.as_ref().expect("Connections").entity_id()
    });
    view.update(cx, |view, cx| view.select("pair".into(), cx));
    let controls = controls(cx);
    for label in ["Add a machine", "Pair a device", "Show code"] {
        assert!(
            controls.contains(&Control::new("Button", label)),
            "{label}: {controls:?}"
        );
    }
    view.read_with(cx, |view, _| {
        assert_eq!(view.page(), "machines");
        assert_eq!(
            view.panel
                .as_ref()
                .expect("Connections stays mounted")
                .entity_id(),
            page
        );
    });
    let pair = view.read_with(cx, |view, _| view.pair.clone().expect("pairing dialog"));
    pair.update(cx, |_, cx| cx.emit(crate::settings::pair_device::Closed));
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert!(view.pair.is_none());
        assert_eq!(
            view.panel
                .as_ref()
                .expect("Connections after cancel")
                .entity_id(),
            page
        );
    });
}

#[gpui::test]
fn appearance_keeps_reacts_photo_preview_below_the_initial_viewport(cx: &mut TestAppContext) {
    let (view, cx, _fixture) = mounted(cx);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    view.update(cx, |view, cx| view.select("appearance".into(), cx));
    controls(cx);
    let measured = cx
        .update(|window, _| Tree::read(window))
        .expect("reader tree")
        .measurements();
    let photo = measured
        .iter()
        .find(|row| row.control.name == "Photo")
        .expect("Photo remains a real control");
    assert_eq!(photo.bounds[3], 144., "React's empty photo preview is h-36");
    assert!(
        !photo.visible(),
        "the header and width-constrained page keep Photo below the initial viewport: {photo:?}"
    );
}

#[gpui::test]
fn connections_dialogs_keep_reacts_named_machine_and_device_controls(cx: &mut TestAppContext) {
    let (view, cx, _fixture) = mounted(cx);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    for dialog in ["confirm-restart", "pair-address"] {
        view.update(cx, |view, cx| {
            view.select("machines".into(), cx);
            view.capture_connections(&format!("running,mixed,devices,{dialog}"), cx);
        });
        let controls = controls(cx);
        let missing = [
            "Travel Mac macOS · arm64 Running",
            "Build relay SSH Connected",
            "Studio Mac Paired Reconnecting",
            "Workshop server SSH Needs sign-in",
            "Lab Pi SSH Update required",
            "Alex’s iPhone Phone Mini Connected",
            "Edit machine",
            "Restart",
            "Stop",
        ]
        .into_iter()
        .filter(|label| !controls.contains(&Control::new("Button", label)))
        .collect::<Vec<_>>();
        assert!(
            missing.is_empty(),
            "{dialog} is missing {missing:?}: {controls:?}"
        );
        for prefix in [
            "Workshop browser Browser Minicode ",
            "Studio desktop Computer Minicode ",
        ] {
            assert!(
                controls
                    .iter()
                    .any(|control| control.role == "Button" && control.name.starts_with(prefix)),
                "{dialog}: {prefix}"
            );
        }
    }
}

#[gpui::test]
fn pairing_names_its_machine_and_tailnet_and_cancel_keeps_connections(cx: &mut TestAppContext) {
    let (view, cx, _fixture) = mounted(cx);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    view.update(cx, |view, cx| {
        view.select("machines".into(), cx);
        view.capture_connections("running,mixed,devices,pair-address", cx);
    });
    let controls = controls(cx);
    let missing = [Control::new("Button", "Cancel"), Control::new("RadioButton", "Tailscale Recommended Serves Travel Mac privately on your tailnet at travel-mac.tailnet.example.test"), Control::new("RadioButton", "My own HTTPS address A reverse proxy or tunnel you run in front of Travel Mac.")]
        .into_iter().filter(|control| !controls.contains(control)).collect::<Vec<_>>();
    assert!(missing.is_empty(), "missing {missing:?}: {controls:?}");
    let cancel = cx.read(|cx| {
        minicode_ui::locator::find(
            minicode_ui::locator::located(cx),
            &minicode_ui::locator::Find::Label("Cancel".into()),
            None,
        )
        .expect("pairing Cancel")
        .bounds
    });
    cx.simulate_click(cancel.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert!(view.pair.is_none());
        assert_eq!(view.page(), "machines");
    });
}

#[gpui::test]
fn editable_settings_search_selects_clears_and_keeps_escape_inside_its_popup(
    cx: &mut TestAppContext,
) {
    use std::{cell::Cell, rc::Rc};
    let (view, cx, _fixture) = mounted(cx);
    let dismissed = Rc::new(Cell::new(false));
    let changed = dismissed.clone();
    let _dismissed =
        cx.update(|_, cx| cx.subscribe(&view, move |_, _: &Dismiss, _| changed.set(true)));
    view.update_in(cx, |view, window, cx| {
        view.search
            .update(cx, |field, cx| field.set_text("appearance", cx));
        view.search.read(cx).focus_handle(cx).focus(window, cx);
    });
    assert!(controls(cx).contains(&Control::new("ListBox", "Settings search results")));
    cx.simulate_keystrokes("down up enter");
    view.read_with(cx, |view, cx| {
        assert_eq!(view.page(), "appearance");
        assert!(view.search.read(cx).text().is_empty());
    });
    assert!(cx.update(|window, cx| {
        !view
            .read(cx)
            .search
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
    }));
    view.update_in(cx, |view, window, cx| {
        view.search
            .update(cx, |field, cx| field.set_text("chat", cx));
        view.search.read(cx).focus_handle(cx).focus(window, cx);
    });
    controls(cx);
    let clear = cx.read(|cx| {
        minicode_ui::locator::find(
            minicode_ui::locator::located(cx),
            &minicode_ui::locator::Find::Id("clear-settings-search".into()),
            None,
        )
        .expect("clear settings search")
        .bounds
    });
    cx.simulate_click(clear.center(), gpui::Modifiers::none());
    assert!(view.read_with(cx, |view, cx| view.search.read(cx).text().is_empty()));
    assert!(cx.update(|window, cx| {
        view.read(cx)
            .search
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
    }));
    view.update(cx, |view, cx| {
        view.search
            .update(cx, |field, cx| field.set_text("chat", cx))
    });
    cx.simulate_keystrokes("escape");
    assert!(view.read_with(cx, |view, cx| view.search.read(cx).text().is_empty()));
    assert!(
        !dismissed.get(),
        "Escape dismisses the search before Settings"
    );
}

const PER_ITEM_PAGES: [&str; 7] = [
    "clis",
    "accounts",
    "mcp",
    "skills",
    "plugins",
    "permissions",
    "inbox",
];
const SETTING_ROLES: [&str; 4] = ["Switch", "Slider", "ComboBox", "RadioGroup"];
const SEARCH_FIELD: &str = "Search settings";

fn setting_name(control: &Control) -> Option<&str> {
    if !SETTING_ROLES.contains(&control.role.as_str())
        || control.name.is_empty()
        || *control == Control::new("ComboBox", SEARCH_FIELD)
    {
        return None;
    }
    Some(match control.role.as_str() {
        "ComboBox" => control
            .name
            .split_once(": ")
            .map_or(control.name.as_str(), |(label, _)| label),
        _ => control.name.as_str(),
    })
}

#[gpui::test]
fn every_setting_a_page_shows_can_be_found_by_searching_its_name(cx: &mut TestAppContext) {
    let (view, cx, _fixture) = mounted(cx);
    let mut unfound = Vec::new();
    for group in super::super::sections::GROUPS {
        for &(page, _) in group.sections {
            if PER_ITEM_PAGES.contains(&page) {
                continue;
            }
            view.update(cx, |view, cx| view.select(page.into(), cx));
            for control in controls(cx) {
                let Some(name) = setting_name(&control) else {
                    continue;
                };
                let result = crate::settings::search::search(name)
                    .into_iter()
                    .find(|result| result.page == page && result.label == name)
                    .filter(|result| result.setting.is_some());
                let found = result.is_some_and(|result| {
                    view.update(cx, |view, cx| view.go(result, cx));
                    cx.run_until_parked();
                    minicode_launch::testing::render_frame(cx);
                    view.read_with(cx, |view, _| view.revealed_target().is_some())
                });
                if !found {
                    unfound.push(format!("{page} › {} ({})", control.name, control.role));
                }
            }
        }
    }
    assert!(
        unfound.is_empty(),
        "add these to settings/search_index.rs with a Reveal target: {unfound:#?}"
    );
}

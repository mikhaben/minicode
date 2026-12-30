use super::*;
use gpui::TestAppContext;

#[gpui::test]
fn settings_back_closes_settings_without_popping_the_deck_visit(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated settings history");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        Workspace::new(
            None,
            crate::device::DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_settings(window, cx)
    });
    assert!(workspace.read_with(cx, |workspace, _| workspace.can_rail_back()));
    workspace.update_in(cx, |workspace, window, cx| workspace.rail_back(window, cx));
    assert!(workspace.read_with(cx, |workspace, _| workspace.settings_view.is_none()));
}

#[gpui::test]
fn settings_forward_closes_settings_and_follows_the_deck_visit(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated settings forward history");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let mut workspace = Workspace::new(
            None,
            crate::device::DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        );
        for id in ["first", "second"] {
            workspace.decks.open_file(
                minicode_app_client::rules::workspace_tabs::new_file_tab(
                    id.into(),
                    &format!("/synthetic/settings-history/{id}.rs"),
                    "/synthetic/settings-history",
                    false,
                    None,
                    None,
                ),
                true,
            );
        }
        assert!(workspace.decks.back());
        workspace
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_settings(window, cx)
    });
    assert!(workspace.read_with(cx, |workspace, _| workspace.can_rail_forward()));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.rail_forward(window, cx)
    });
    workspace.read_with(cx, |workspace, _| {
        assert!(workspace.settings_view.is_none());
        assert_eq!(
            workspace.decks.active_file().map(|file| file.path.as_str()),
            Some("/synthetic/settings-history/second.rs")
        );
    });
}

#[gpui::test]
fn settings_opens_with_the_windows_glass(cx: &mut TestAppContext) {
    for glass in [false, true] {
        let root = tempfile::tempdir().expect("isolated settings glass");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let (workspace, cx) = cx.add_window_view(|_, cx| {
            Workspace::new(
                None,
                crate::device::DeviceSettings::load(root.path()),
                None,
                None,
                glass,
                cx,
            )
        });
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_settings(window, cx)
        });
        let opened = workspace.read_with(cx, |workspace, cx| {
            workspace
                .settings_view
                .as_ref()
                .map(|view| view.read(cx).glass)
        });
        assert_eq!(
            opened,
            Some(glass),
            "settings in a window with glass {glass}"
        );
    }
}

#[gpui::test]
fn usage_accounts_entry_wires_history_and_glass_and_keeps_disabled_forward_inert(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated usage accounts history");
    let runtime = minicode_connection::runtime().expect("runtime");
    let machines = cx.new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let machine = crate::machine::Machine {
        machines,
        id: minicode_connection::machines::MachineId::local(),
    };
    cx.update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::locator::start_locating(cx);
    });
    let (workspace, cx) = cx.add_window_view({
        let machine = machine.clone();
        move |_, cx| {
            let mut workspace = Workspace::new(
                Some(machine),
                crate::device::DeviceSettings::load(root.path()),
                None,
                None,
                true,
                cx,
            );
            for id in ["first", "second"] {
                workspace.decks.open_file(
                    minicode_app_client::rules::workspace_tabs::new_file_tab(
                        id.into(),
                        &format!("/synthetic/usage-accounts/{id}.rs"),
                        "/synthetic/usage-accounts",
                        false,
                        None,
                        None,
                    ),
                    true,
                );
            }
            workspace
        }
    });
    cx.update(|window, _| window.activate_window());

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_usage_accounts(machine.clone(), window, cx)
    });
    let located = cx.update(minicode_ui::locator::fresh_frame);
    let back = located
        .iter()
        .find(|entry| entry.id.as_deref() == Some("back"))
        .expect("Settings header Back")
        .clone();
    let forward = located
        .iter()
        .find(|entry| entry.id.as_deref() == Some("forward"))
        .expect("Settings header Forward")
        .clone();
    assert_eq!(back.target, minicode_ui::locator::Target::Press);
    assert_eq!(forward.target, minicode_ui::locator::Target::Surface);
    workspace.read_with(cx, |workspace, cx| {
        let view = workspace.settings_view.as_ref().expect("settings view");
        assert_eq!(view.read(cx).page(), "accounts");
        assert!(view.read(cx).glass, "usage accounts preserves window glass");
        assert!(workspace.can_rail_back());
        assert!(!workspace.can_rail_forward());
    });

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.rail_forward(window, cx)
    });
    assert!(
        workspace.read_with(cx, |workspace, _| workspace.settings_view.is_some()),
        "rail_forward without forward history does not close Settings"
    );

    cx.simulate_click(back.bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, _| {
        assert!(workspace.settings_view.is_none());
        assert_eq!(
            workspace.decks.active_file().map(|file| file.path.as_str()),
            Some("/synthetic/usage-accounts/second.rs"),
            "Back from Accounts closes Settings without popping the deck visit"
        );
    });

    workspace.update_in(cx, |workspace, window, cx| {
        assert!(workspace.decks.back());
        workspace.session_event(
            &crate::session_view::SessionEvent::OpenAccounts(
                minicode_connection::machines::MachineId::local(),
            ),
            window,
            cx,
        );
    });
    let located = cx.update(minicode_ui::locator::fresh_frame);
    let back = located
        .iter()
        .find(|entry| entry.id.as_deref() == Some("back"))
        .expect("OpenAccounts header Back")
        .clone();
    let forward = located
        .iter()
        .find(|entry| entry.id.as_deref() == Some("forward"))
        .expect("OpenAccounts header Forward")
        .clone();
    assert_eq!(back.target, minicode_ui::locator::Target::Press);
    assert_eq!(
        forward.target,
        minicode_ui::locator::Target::Press,
        "valid forward visit remains enabled in Accounts Settings"
    );
    cx.simulate_click(forward.bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, _| {
        assert!(workspace.settings_view.is_none());
        assert_eq!(
            workspace.decks.active_file().map(|file| file.path.as_str()),
            Some("/synthetic/usage-accounts/second.rs"),
            "clicking Forward from Accounts Settings closes Settings and follows Forward"
        );
    });
}

#[gpui::test]
fn main_rail_visit_buttons_stay_inert_when_unavailable_and_activate_with_keyboard_when_enabled(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated rail visit buttons");
    cx.update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::locator::start_locating(cx);
    });
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        Workspace::new(
            None,
            crate::device::DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    cx.update(|window, _| window.activate_window());
    let located = cx.update(minicode_ui::locator::fresh_frame);
    for id in ["back", "forward"] {
        let entry = located
            .iter()
            .find(|entry| entry.id.as_deref() == Some(id))
            .unwrap_or_else(|| panic!("main rail {id} button"));
        assert_eq!(
            entry.target,
            minicode_ui::locator::Target::Surface,
            "unavailable main rail {id} is not pressable"
        );
    }

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_settings(window, cx)
    });
    cx.simulate_a11y_activation();
    let located = cx.update(minicode_ui::locator::fresh_frame);
    let back = located
        .iter()
        .find(|entry| entry.id.as_deref() == Some("back"))
        .expect("Settings Back");
    assert_eq!(back.target, minicode_ui::locator::Target::Press);
    let forward = located
        .iter()
        .find(|entry| entry.id.as_deref() == Some("forward"))
        .expect("Settings Forward");
    assert_eq!(forward.target, minicode_ui::locator::Target::Surface);

    let stops = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("accessible settings frame")
            .tab_stop_count()
    });
    let mut reached_back = false;
    let mut reached_forward = false;
    for _ in 0..=stops {
        cx.update(|window, cx| window.focus_next(cx));
        minicode_launch::testing::render_frame(cx);
        let focused = cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .and_then(|tree| tree.focused())
            .map(|control| control.name);
        if focused.as_deref() == Some("Forward (⌘])") {
            reached_forward = true;
            cx.simulate_keystrokes("enter");
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse("enter").expect("enter"),
            });
            cx.run_until_parked();
            assert!(
                workspace.read_with(cx, |workspace, _| workspace.settings_view.is_some()),
                "keyboard Enter on focused disabled Forward stays inert"
            );
        }
        if focused.as_deref() == Some("Back (⌘[)") {
            reached_back = true;
            if reached_forward {
                break;
            }
        }
    }
    assert!(reached_forward, "Tab reaches disabled Forward button");
    assert!(reached_back, "Tab reaches enabled Back button in Settings");
    for _ in 0..=stops {
        let focused = cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .and_then(|tree| tree.focused())
            .map(|control| control.name);
        if focused.as_deref() == Some("Back (⌘[)") {
            break;
        }
        cx.update(|window, cx| window.focus_next(cx));
        minicode_launch::testing::render_frame(cx);
    }
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").expect("enter"),
    });
    cx.run_until_parked();
    assert!(
        workspace.read_with(cx, |workspace, _| workspace.settings_view.is_none()),
        "keyboard Enter on focused enabled Back closes Settings"
    );
}

#[gpui::test]
fn opening_settings_over_jobs_pauses_device_preview_and_closing_resumes_it(
    cx: &mut TestAppContext,
) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let root = tempfile::tempdir().expect("isolated settings jobs preview");
    let (workspace, cx) = cx.add_window_view({
        let machine = fixture.machine.clone();
        move |_, cx| {
            Workspace::new(
                Some(machine),
                crate::device::DeviceSettings::load(root.path()),
                None,
                None,
                false,
                cx,
            )
        }
    });
    workspace.update_in(cx, |workspace, window, cx| workspace.open_jobs(window, cx));
    cx.run_until_parked();
    crate::settings::flow_tests::until(cx, "jobs device preview polls devices.active", |_| {
        !fixture.calls("devices.active").is_empty()
    });

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_settings(window, cx)
    });
    cx.run_until_parked();
    assert!(
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .jobs_view()
                .is_some_and(|jobs| !jobs.read(cx).device_preview_visible())
        }),
        "opening Settings over Jobs must pause JobsView device preview"
    );

    let active_while_covered = fixture.calls("devices.active").len();
    cx.executor()
        .advance_clock(crate::jobs::device::DEVICE_SCREENSHOT_REFRESH_INTERVAL * 4);
    cx.run_until_parked();
    assert_eq!(
        fixture.calls("devices.active").len(),
        active_while_covered,
        "JobsView must not poll devices.active while Settings covers it"
    );

    workspace.update_in(cx, |workspace, window, cx| workspace.rail_back(window, cx));
    cx.run_until_parked();
    assert!(
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .jobs_view()
                .is_some_and(|jobs| jobs.read(cx).device_preview_visible())
        }),
        "closing Settings must resume JobsView device preview"
    );
    crate::settings::flow_tests::until(cx, "jobs device preview resumes polling", |_| {
        fixture.calls("devices.active").len() > active_while_covered
    });
}

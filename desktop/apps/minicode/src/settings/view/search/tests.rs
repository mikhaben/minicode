use super::SettingsView;
use crate::settings::runtime::SettingsRuntime;
use gpui::{AppContext, TestAppContext};

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen Settings search; set SETTINGS_KIT_CAPTURE_OUT"]
fn capture_settings_search_picker() {
    let out = std::path::PathBuf::from(
        std::env::var("SETTINGS_KIT_CAPTURE_OUT").expect("capture output"),
    );
    std::fs::create_dir_all(&out).expect("capture directory");
    let (mut capture, view, _data, _server, _runtime) =
        crate::settings::remaining::kit_captures::capture_window(|machine, cx| {
            let runtime = cx.global::<SettingsRuntime>().clone();
            SettingsView::new(
                vec![crate::settings::view::SettingsTarget {
                    name: "Synthetic machine".into(),
                    machine,
                }],
                runtime.store,
                runtime.shortcuts,
                cx,
            )
        });
    capture.settle("settings loaded");
    view.update(capture.app(), |view, cx| {
        view.search
            .update(cx, |field, cx| field.set_text("model", cx))
    });
    assert!(
        crate::settings::search::search("model").len() > 1,
        "the capture exercises result rows"
    );
    capture.settle("settings-search");
    capture.save_png(&out.join("settings-search.png"));
}

#[gpui::test]
fn diff_view_search_opens_its_appearance_layout_control(cx: &mut TestAppContext) {
    let result = crate::settings::search::search("Diff view");
    assert!(
        result
            .iter()
            .any(|result| result.page == "appearance" && result.setting == Some("diff-view"))
    );
    assert!(
        !result
            .iter()
            .any(|result| result.page == "chat" && result.label == "Diff view")
    );
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (view, cx) = cx.add_window_view(|_, cx| {
        SettingsView::new(
            vec![crate::settings::view::SettingsTarget {
                name: "Synthetic machine".into(),
                machine: fixture.machine.clone(),
            }],
            runtime.store,
            runtime.shortcuts,
            cx,
        )
    });
    view.update(cx, |view, cx| {
        view.search
            .update(cx, |field, cx| field.set_text("Diff view", cx));
        assert!(view.choose_search(cx));
    });
    minicode_launch::testing::render_frame(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.page.as_ref(), "appearance");
        assert!(
            view.reveal
                .targets
                .borrow()
                .get("diff-view")
                .and_then(|slot| slot.bounds())
                .is_some()
        );
    });
}

#[test]
fn session_tab_settings_are_both_searchable_as_keybindings() {
    for (query, id) in [
        ("Open sessions in new tabs", "session-click-new-tabs"),
        ("Replace current tab with", "session-new-tab-modifier"),
    ] {
        assert!(
            crate::settings::search::search(query)
                .iter()
                .any(|result| result.page == "keybindings" && result.setting == Some(id)),
            "{query}"
        );
    }
}

#[gpui::test]
fn the_settings_machine_picker_uses_reacts_thirty_point_page_trigger(cx: &mut TestAppContext) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (view, cx) = cx.add_window_view(|_, cx| {
        SettingsView::new(
            ["Synthetic machine", "Second machine"]
                .into_iter()
                .map(|name| crate::settings::view::SettingsTarget {
                    name: name.into(),
                    machine: fixture.machine.clone(),
                })
                .collect(),
            runtime.store,
            runtime.shortcuts,
            cx,
        )
    });
    view.update(cx, |view, cx| view.select("mcp".into(), cx));
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    let bounds = cx
        .update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("reader")
                .measurements()
        })
        .into_iter()
        .find(|control| control.control.name == "Machine: Synthetic machine")
        .expect("machine trigger")
        .bounds;
    assert_eq!(bounds[3], 30.);
}

#[gpui::test]
fn settings_machine_pickers_disappear_without_a_choice(cx: &mut TestAppContext) {
    use minicode_ui::locator::{Find, Target};
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        SettingsView::new(
            vec![crate::settings::view::SettingsTarget {
                name: "Synthetic machine".into(),
                machine: fixture.machine.clone(),
            }],
            runtime.store,
            runtime.shortcuts,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
    cx.simulate_a11y_activation();
    for label in ["Accounts", "Permissions", "MCP servers", "Skills", "Chat"] {
        crate::settings::view::control_tests::click(cx, label);
        assert!(
            minicode_launch::testing::locate(
                cx,
                &Find::Id("settings-machine".into()),
                Some(Target::Press),
            )
            .is_none(),
            "{label} has no machine choice"
        );
    }
    assert_eq!(view.read_with(cx, |view, _| view.selected), 0);
}

#[gpui::test]
fn accounts_machine_picker_sits_beside_the_heading_and_changes_the_target(cx: &mut TestAppContext) {
    use minicode_ui::locator::{Find, Target};
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (view, cx) = cx.add_window_view(|_, cx| {
        SettingsView::new(
            ["First machine", "Second machine"]
                .into_iter()
                .map(|name| crate::settings::view::SettingsTarget {
                    name: name.into(),
                    machine: fixture.machine.clone(),
                })
                .collect(),
            runtime.store,
            runtime.shortcuts,
            cx,
        )
    });
    view.update(cx, |view, cx| view.select("accounts".into(), cx));
    let picker = minicode_launch::testing::locate(
        cx,
        &Find::Id("settings-machine".into()),
        Some(Target::Press),
    )
    .expect("accounts machine picker");
    assert!(
        picker.bounds.left() > gpui::px(300.),
        "machine picker belongs beside Accounts, not in navigation: {:?}",
        picker.bounds
    );
    assert_eq!(picker.bounds.top(), gpui::px(73.));
    cx.simulate_click(picker.bounds.center(), gpui::Modifiers::none());
    let option = minicode_launch::testing::locate(
        cx,
        &Find::Label("Second machine".into()),
        Some(Target::Press),
    )
    .expect("second machine option");
    cx.simulate_click(option.bounds.center(), gpui::Modifiers::none());
    view.read_with(cx, |view, _| assert_eq!(view.selected, 1));
    let before = fixture.calls("accounts.keepAlive").len();
    let refresh = minicode_launch::testing::locate(
        cx,
        &Find::Id("refresh-accounts".into()),
        Some(Target::Press),
    )
    .expect("refresh accounts beside the heading");
    cx.simulate_click(refresh.bounds.center(), gpui::Modifiers::none());
    let expected = ["antigravity", "claude", "codex", "opencode"];
    crate::settings::flow_tests::until(cx, "refresh each usage provider", |_| {
        fixture.calls("accounts.keepAlive").len() >= before + expected.len()
    });
    let calls = fixture.calls("accounts.keepAlive");
    let mut providers: Vec<_> = calls[before..]
        .iter()
        .map(|call| {
            call["params"]["provider"]
                .as_str()
                .expect("refresh provider")
        })
        .collect();
    providers.sort_unstable();
    assert_eq!(providers, expected);
}

#[gpui::test]
fn searching_a_general_control_reveals_its_real_toggle(cx: &mut TestAppContext) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (view, cx) = cx.add_window_view(|_, cx| {
        SettingsView::new(
            vec![crate::settings::view::SettingsTarget {
                name: "Synthetic machine".into(),
                machine: fixture.machine.clone(),
            }],
            runtime.store,
            runtime.shortcuts,
            cx,
        )
    });
    view.update(cx, |view, cx| {
        view.search
            .update(cx, |field, cx| field.set_text("Sounds", cx));
        assert!(view.choose_search(cx));
    });
    minicode_launch::testing::render_frame(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.page.as_ref(), "general");
        assert_eq!(view.reveal.selected.get(), Some("sounds"));
        assert!(
            view.reveal
                .targets
                .borrow()
                .get("sounds")
                .and_then(|slot| slot.bounds())
                .is_some(),
            "search must reveal the actual sound control, not only the page"
        );
    });
    for query in ["async question", "decision"] {
        view.update(cx, |view, cx| {
            view.select("chat".into(), cx);
            view.search
                .update(cx, |field, cx| field.set_text(query, cx));
            assert!(view.choose_search(cx), "{query} chooses a result");
        });
        minicode_launch::testing::render_frame(cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.page.as_ref(), "general", "{query} opens general");
            assert_eq!(
                view.reveal.selected.get(),
                Some("suppress-async-ask-notices"),
                "{query} selects suppress-async-ask-notices"
            );
            assert!(
                view.reveal
                    .targets
                    .borrow()
                    .get("suppress-async-ask-notices")
                    .and_then(|slot| slot.bounds())
                    .is_some(),
                "{query} reveals the real suppress-async-ask-notices control"
            );
        });
    }
}

#[gpui::test]
fn worktrees_search_reveals_its_project_control(cx: &mut TestAppContext) {
    use gpui::Focusable;
    let root = tempfile::tempdir().expect("isolated worktrees search");
    let runtime = minicode_connection::runtime().expect("synthetic connection runtime");
    cx.update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::field::bind_keys(cx);
    });
    let settings = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (view, cx) = cx.add_window_view(|_, cx| {
        let machines = cx.new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        let mut view = SettingsView::new(
            vec![crate::settings::view::SettingsTarget {
                name: "Local".into(),
                machine: crate::machine::Machine {
                    machines,
                    id: minicode_connection::machines::MachineId::local(),
                },
            }],
            settings.store,
            settings.shortcuts,
            cx,
        );
        view.set_project(
            Some((
                minicode_connection::machines::MachineId::local(),
                "/synthetic/active".into(),
            )),
            cx,
        );
        view
    });
    view.update_in(cx, |view, window, cx| {
        view.search
            .update(cx, |field, cx| field.set_text("working copy", cx));
        window.focus(&view.search.focus_handle(cx), cx);
    });
    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.page.as_ref(), "worktrees");
        assert_eq!(view.reveal.selected.get(), Some("project-worktrees"));
        assert!(
            view.reveal
                .targets
                .borrow()
                .get("project-worktrees")
                .and_then(|slot| slot.bounds())
                .is_some()
        );
    });
    assert_eq!(super::section_label("worktrees"), "Worktrees");
}

#[gpui::test]
fn selecting_a_setting_switches_sections_and_clears_the_search(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated settings search");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let view = cx.new(|cx| SettingsView::new(Vec::new(), runtime.store, runtime.shortcuts, cx));
    view.update(cx, |view, cx| {
        view.search
            .update(cx, |field, cx| field.set_text("scroll position", cx));
        view.choose_search(cx);
        assert_eq!(view.page.as_ref(), "chat");
        assert_eq!(view.reveal.selected.get(), Some("anchor-prompts"));
        assert!(view.search.read(cx).text().is_empty());
        assert!(view.appearance.as_ref().expect("chat panel").read(cx).chat);
    });
}

#[gpui::test]
fn restore_appearance_keeps_only_chat_preferences(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated appearance reset");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let page =
        cx.new(|cx| crate::settings::appearance::AppearancePage::new(runtime.store.clone(), cx));
    page.update(cx, |page, cx| {
        page.prefs.hue = 100;
        page.prefs.ui_scale = 1.7;
        page.prefs.transcript_layout = "full".into();
        page.prefs.transcript_anchor = false;
        page.prefs.clock = "24h".into();
        page.commit(cx);
        page.restore_defaults(cx);
        let default = crate::settings::appearance::Preferences::default();
        assert_eq!(page.prefs.hue, default.hue);
        assert_eq!(page.prefs.ui_scale, default.ui_scale);
        assert_eq!(page.prefs.transcript_layout, "full");
        assert!(!page.prefs.transcript_anchor);
        assert_eq!(page.prefs.clock, default.clock);
        let saved = crate::settings::appearance::Preferences::load(&runtime.store.borrow())
            .expect("saved reset");
        assert_eq!(saved, page.prefs);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn settings_search_scrolls_the_chosen_control_into_the_viewport(cx: &mut TestAppContext) {
    use gpui::Focusable;
    let root = tempfile::tempdir().expect("isolated search reveal");
    cx.update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::field::bind_keys(cx);
    });
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (view, cx) = cx.add_window_view(|_, cx| {
        SettingsView::new(Vec::new(), runtime.store, runtime.shortcuts, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(600.)));
    view.update_in(cx, |view, window, cx| {
        view.search
            .update(cx, |field, cx| field.set_text("interface scale", cx));
        window.focus(&view.search.read(cx).focus_handle(cx), cx);
    });
    cx.simulate_keystrokes("enter");
    assert!(
        view.read_with(cx, |view, cx| view.search.read(cx).text().is_empty()),
        "Enter chooses the result"
    );
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        let targets = view.reveal.targets.borrow();
        let target = targets
            .get("interface-scale")
            .and_then(|slot| slot.bounds())
            .expect("scale control was laid out");
        assert!(
            view.scroll.bounds().contains(&target.center()),
            "{target:?} visible in {:?}; offset {:?}, maximum {:?}, pending {}, selected {:?}",
            view.scroll.bounds(),
            view.scroll.offset(),
            view.scroll.max_offset(),
            view.pending_scroll,
            view.reveal.selected.get()
        );
    });
}

#[gpui::test]
fn arrow_keys_move_the_active_search_result_that_enter_opens(cx: &mut TestAppContext) {
    use gpui::Focusable;
    let root = tempfile::tempdir().expect("isolated settings search keys");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    cx.update(minicode_ui::field::bind_keys);
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (view, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        SettingsView::new(Vec::new(), runtime.store, runtime.shortcuts, cx)
    });
    let query = "a";
    let results = crate::settings::search::search(query);
    assert!(results.len() >= 3, "the query lists several results");
    view.update_in(cx, |view, window, cx| {
        view.search
            .update(cx, |field, cx| field.set_text(query, cx));
        window.focus(&view.search.read(cx).focus_handle(cx), cx);
    });
    minicode_launch::testing::render_frame(cx);
    cx.simulate_keystrokes("down down up down");
    assert_eq!(view.read_with(cx, |view, _| view.search_active), 2);
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |view, cx| {
        assert_eq!(view.page.as_ref(), results[2].page);
        assert_eq!(view.reveal.selected.get(), results[2].setting);
        assert!(view.search.read(cx).text().is_empty());
    });
}

#[gpui::test]
fn searching_accounts_providers_and_machines_reveals_their_real_controls(cx: &mut TestAppContext) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (view, cx) = cx.add_window_view(|_, cx| {
        SettingsView::new(
            vec![crate::settings::view::SettingsTarget {
                name: "Synthetic machine".into(),
                machine: fixture.machine.clone(),
            }],
            runtime.store,
            runtime.shortcuts,
            cx,
        )
    });
    for (query, page, target) in [
        ("Provider accounts", "accounts", "provider-accounts"),
        ("Show remaining usage", "accounts", "show-remaining-usage"),
        ("Agent CLIs", "clis", "agent-clis"),
        ("Claude Code hooks", "clis", "claude-hooks"),
        (
            "Disable built-in subagents",
            "clis",
            "disable-builtin-subagents",
        ),
        ("Your machines", "machines", "remote-machines"),
    ] {
        view.update(cx, |view, cx| {
            view.search
                .update(cx, |field, cx| field.set_text(query, cx));
            assert!(view.choose_search(cx), "{query} has a result");
        });
        minicode_launch::testing::render_frame(cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.page.as_ref(), page);
            assert_eq!(view.reveal.selected.get(), Some(target));
            assert!(
                view.reveal
                    .targets
                    .borrow()
                    .get(target)
                    .and_then(|slot| slot.bounds())
                    .is_some(),
                "{query} reveals its control"
            );
        });
    }
}

#[gpui::test]
fn orb_display_settings_search_matches_natural_queries_and_reveals_real_controls(
    cx: &mut TestAppContext,
) {
    for (query, expected) in [
        ("orb color", "orb-palette"),
        ("tinted", "orb-palette"),
        ("monochrome", "orb-palette"),
        ("full color", "orb-palette"),
        ("special colors", "orb-status-colors"),
        ("status colors", "orb-status-colors"),
        ("vivid status", "vivid-status"),
    ] {
        assert!(
            crate::settings::search::search(query)
                .iter()
                .any(|result| result.page == "appearance" && result.setting == Some(expected)),
            "query {query:?} should match appearance/{expected}"
        );
    }
    for stale in ["colored", "tinted"] {
        assert!(
            !crate::settings::search::search(stale)
                .iter()
                .any(|result| result.setting == Some("vivid-status")),
            "stale alias {stale:?} must not match vivid-status"
        );
    }
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (view, cx) = cx.add_window_view(|_, cx| {
        SettingsView::new(
            vec![crate::settings::view::SettingsTarget {
                name: "Synthetic machine".into(),
                machine: fixture.machine.clone(),
            }],
            runtime.store,
            runtime.shortcuts,
            cx,
        )
    });
    for (query, target) in [
        ("orb color", "orb-palette"),
        ("status colors", "orb-status-colors"),
        ("vivid status", "vivid-status"),
    ] {
        view.update(cx, |view, cx| {
            view.search
                .update(cx, |field, cx| field.set_text(query, cx));
            assert!(view.choose_search(cx), "{query} chooses a result");
        });
        minicode_launch::testing::render_frame(cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.page.as_ref(), "appearance");
            assert_eq!(view.reveal.selected.get(), Some(target));
            assert!(
                view.reveal
                    .targets
                    .borrow()
                    .get(target)
                    .and_then(|slot| slot.bounds())
                    .is_some(),
                "{query} reveals {target}"
            );
        });
    }
}

#[gpui::test]
fn auto_resume_search_matches_label_and_aliases_and_reveals_its_chat_toggle(
    cx: &mut TestAppContext,
) {
    for query in [
        "Resume automatically at reset",
        "auto resume",
        "resume at reset",
        "usage limit",
        "quota",
        "automatic resume",
        "reset",
    ] {
        assert!(
            crate::settings::search::search(query).iter().any(|result| {
                result.page == "chat"
                    && result.setting == Some("auto-resume-at-reset")
                    && result.label == "Resume automatically at reset"
            }),
            "query {query:?} should match chat/auto-resume-at-reset"
        );
    }
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let data = cx.update(|cx| {
        minicode_app_core::machine_settings::Data::shared(fixture.machine.clone(), cx)
    });
    crate::settings::flow_tests::until(cx, "settings loaded", |cx| data.read(cx).loaded);
    let runtime = cx.read(|cx| cx.global::<SettingsRuntime>().clone());
    let (view, cx) = cx.add_window_view(|_, cx| {
        SettingsView::new(
            vec![crate::settings::view::SettingsTarget {
                name: "Synthetic machine".into(),
                machine: fixture.machine.clone(),
            }],
            runtime.store,
            runtime.shortcuts,
            cx,
        )
    });
    for query in [
        "Resume automatically at reset",
        "auto resume",
        "resume at reset",
        "automatic resume",
        "reset",
    ] {
        view.update(cx, |view, cx| {
            view.select("general".into(), cx);
            view.search
                .update(cx, |field, cx| field.set_text(query, cx));
            assert!(view.choose_search(cx), "{query} chooses a result");
        });
        minicode_launch::testing::render_frame(cx);
        view.read_with(cx, |view, _| {
            assert_eq!(view.page.as_ref(), "chat", "{query} opens chat");
            assert_eq!(
                view.reveal.selected.get(),
                Some("auto-resume-at-reset"),
                "{query} selects auto-resume-at-reset"
            );
            assert!(
                view.reveal
                    .targets
                    .borrow()
                    .get("auto-resume-at-reset")
                    .and_then(|slot| slot.bounds())
                    .is_some(),
                "{query} reveals the real auto-resume-at-reset control"
            );
        });
    }
}

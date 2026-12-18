use super::*;

#[gpui::test]
fn overview_visibility_belongs_to_the_tab_and_new_tabs_start_closed(cx: &mut TestAppContext) {
    let (fixture, _, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    let first = workspace.read_with(cx, |workspace, _| {
        workspace.decks.active_id().expect("first tab").to_owned()
    });
    click(cx, crate::overview::SHOW_OVERVIEW);
    workspace.update_in(cx, |workspace, window, cx| {
        let row = workspace
            .sessions
            .rows()
            .find(|row| row.id == "session-2")
            .expect("second session")
            .clone();
        workspace.decks.open_agent(&row.id);
        workspace.show_active(window, cx);
    });
    cx.run_until_parked();
    assert!(!workspace.read_with(cx, |workspace, cx| workspace.overview.read(cx).is_open()));
    click(cx, crate::overview::SHOW_OVERVIEW);
    let second = workspace.read_with(cx, |workspace, _| {
        workspace.decks.active_id().expect("second tab").to_owned()
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.decks.select(&first);
        workspace.show_active(window, cx);
    });
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |workspace, cx| workspace.overview.read(cx).is_open()));
    click(cx, crate::overview::CLOSE_OVERVIEW);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.decks.select(&second);
        workspace.show_active(window, cx);
    });
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |workspace, cx| workspace.overview.read(cx).is_open()));
    workspace.read_with(cx, |workspace, _| {
        let restored = snapshot::restore(&workspace.settings).expect("saved tabs");
        assert_eq!(
            restored
                .tabs()
                .iter()
                .map(|tab| (&tab.id, tab.overview_open))
                .collect::<Vec<_>>(),
            workspace
                .decks
                .tabs()
                .iter()
                .map(|tab| (&tab.id, tab.overview_open))
                .collect::<Vec<_>>()
        );
        assert_eq!(restored.active_id(), workspace.decks.active_id());
    });
}

#[gpui::test]
fn option_click_keeps_the_current_session_and_plain_click_replaces_it_but_never_a_new_session(
    cx: &mut TestAppContext,
) {
    let (fixture, _, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.select_card("session-3", gpui::Modifiers::none(), window, cx);
    });
    let before = workspace.read_with(cx, |workspace, _| workspace.decks.tabs().len());
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.select_card(
            "session-6",
            gpui::Modifiers {
                alt: true,
                ..Default::default()
            },
            window,
            cx,
        );
    });
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.decks.tabs().len(), before + 1);
        assert_eq!(workspace.decks.active_session(), Some("session-6"));
        assert!(workspace.decks.session_tab("session-3").is_some());
    });
    let active = workspace.read_with(cx, |workspace, _| {
        workspace.decks.active_id().expect("opened tab").to_owned()
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.select_card("session-9", gpui::Modifiers::none(), window, cx);
    });
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.decks.tabs().len(), before + 1);
        assert_eq!(workspace.decks.active_id(), Some(active.as_str()));
        assert_eq!(workspace.decks.active_session(), Some("session-9"));
        assert!(workspace.decks.session_tab("session-3").is_some());
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx);
        let shell = workspace
            .decks
            .active_session()
            .expect("draft shell")
            .to_owned();
        workspace.select_card("session-6", gpui::Modifiers::none(), window, cx);
        assert!(
            workspace.new_sessions.contains_key(&shell),
            "a plain click keeps a New session draft"
        );
        assert!(workspace.decks.session_tab(&shell).is_some());
        assert_eq!(workspace.decks.active_session(), Some("session-6"));
    });
}

#[gpui::test]
fn new_session_shortcut_opens_distinct_visible_tabs_and_send_converts_the_active_tab(
    cx: &mut TestAppContext,
) {
    let (fixture, _, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    let before = workspace.read_with(cx, |workspace, _| workspace.decks.tabs().len());
    let keys = cx.read(|cx| {
        cx.global::<crate::settings::runtime::SettingsRuntime>()
            .shortcuts
            .chord("App: New Session")
            .expect("New session binding")
            .to_owned()
    });
    cx.simulate_keystrokes(&keys);
    cx.run_until_parked();
    let first = workspace.read_with(cx, |workspace, cx| {
        assert_eq!(workspace.decks.tabs().len(), before + 1);
        assert!(workspace.title_tab_strip_visible(cx));
        workspace.new_session_draft().expect("first draft").clone()
    });
    click(cx, crate::overview::SHOW_OVERVIEW);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(80));
    cx.simulate_keystrokes(&keys);
    cx.run_until_parked();
    let (draft, tab) = workspace.read_with(cx, |workspace, cx| {
        assert_eq!(workspace.decks.tabs().len(), before + 2);
        assert!(workspace.title_tab_strip_visible(cx));
        let draft = workspace.new_session_draft().expect("second draft").clone();
        assert_ne!(first, draft);
        assert!(!workspace.overview.read(cx).is_open());
        (
            draft,
            workspace.decks.active_id().expect("draft tab").to_owned(),
        )
    });
    until(cx, "new session defaults", |cx| {
        draft.read(cx).start().is_some()
    });
    let composer = draft.read_with(cx, |draft, _| draft.composer().clone());
    composer.update(cx, |composer, cx| {
        composer.type_and_send("New tab prompt", false, cx)
    });
    until(cx, "the draft becomes a session", |cx| {
        let workspace = workspace.read(cx);
        workspace.new_session_draft().is_none() && workspace.open.is_some()
    });
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.decks.active_id(), Some(tab.as_str()));
        assert_eq!(workspace.decks.tabs().len(), before + 2);
    });
    workspace.update_in(cx, |workspace, window, cx| {
        let first_tab = workspace
            .decks
            .tabs()
            .iter()
            .find(|tab| {
                workspace
                    .new_sessions
                    .get(&tab.content_id)
                    .is_some_and(|(draft, _)| *draft == first)
            })
            .expect("first draft tab")
            .clone();
        workspace.close_tab_now(&first_tab.id, window, cx);
        assert!(!workspace.new_sessions.contains_key(&first_tab.content_id));
        assert_eq!(workspace.decks.active_id(), Some(tab.as_str()));
        assert_eq!(workspace.decks.tabs().len(), before + 1);
    });
}

#[gpui::test]
fn option_click_reaches_session_rows_in_all_three_layouts(cx: &mut TestAppContext) {
    let (fixture, _, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    for layout in ["rail", "collapsed", "explorer"] {
        cx.update(|_, cx| {
            crate::settings::appearance::lay_out_sessions_in(
                if layout == "explorer" {
                    crate::settings::appearance::SESSIONS_IN_EXPLORER
                } else {
                    crate::settings::appearance::SESSIONS_IN_RAIL
                },
                cx,
            )
        });
        workspace.update_in(cx, |workspace, window, cx| {
            if workspace.layout.rail_open != (layout != "collapsed") {
                workspace.toggle_project_rail(cx);
            }
            workspace.open_sessions(window, cx);
            workspace.open_id("session-3", window, cx);
        });
        cx.run_until_parked();
        minicode_launch::testing::render_frame(cx);
        workspace.update(cx, |workspace, cx| {
            workspace.reveal("session-6");
            cx.notify();
        });
        let (before, label) = workspace.read_with(cx, |workspace, _| {
            let card = workspace
                .rail_items
                .iter()
                .find_map(|item| match &item.item {
                    Item::Session(card) if card.id == "session-6" => Some(card),
                    _ => None,
                })
                .expect("listed session");
            (workspace.decks.tabs().len(), card.label.clone())
        });
        let bounds = crate::settings::view::control_tests::bounds(cx, &label);
        cx.simulate_click(
            bounds.center(),
            gpui::Modifiers {
                alt: true,
                ..Default::default()
            },
        );
        cx.run_until_parked();
        let opened = workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.decks.tabs().len(), before + 1, "{layout}");
            assert_eq!(
                workspace.decks.active_session(),
                Some("session-6"),
                "{layout}"
            );
            workspace.decks.active_id().expect("clicked tab").to_owned()
        });
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.close_tab_now(&opened, window, cx)
        });
    }
}

#[gpui::test]
fn closing_the_last_empty_draft_forgets_its_saved_tab(cx: &mut TestAppContext) {
    let (fixture, cx) = windowed(cx);
    let workspace = fixture.workspace().clone();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.decks = Decks::default();
        workspace.open_home_draft(window, cx);
        let tab = workspace
            .decks
            .active_id()
            .expect("home draft tab")
            .to_owned();
        workspace.close_tab_now(&tab, window, cx);
        assert!(workspace.decks.tabs().is_empty());
        assert!(snapshot::restore(&workspace.settings).is_none());
    });
}

#[gpui::test]
fn the_pane_shows_its_quote_only_once_every_tab_is_closed(cx: &mut TestAppContext) {
    let (fixture, cx) = windowed(cx);
    let workspace = fixture.workspace().clone();
    let tab = workspace.update_in(cx, |workspace, window, cx| {
        workspace.decks = Decks::default();
        workspace.open_home_draft(window, cx);
        workspace
            .decks
            .active_id()
            .expect("home draft tab")
            .to_owned()
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds(super::empty_quote::EMPTY_QUOTE).is_none());
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.close_tab_now(&tab, window, cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds(super::empty_quote::EMPTY_QUOTE).is_some());
}

#[gpui::test]
fn the_saved_click_modifier_changes_which_click_opens_a_tab(cx: &mut TestAppContext) {
    let (fixture, _, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    cx.update(|_, cx| {
        let runtime = cx.global::<crate::settings::runtime::SettingsRuntime>();
        runtime
            .store
            .borrow_mut()
            .set("session-new-tab-modifier", "shift")
            .expect("saved click modifier");
    });
    let before = workspace.read_with(cx, |workspace, _| workspace.decks.tabs().len());
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.select_card(
            "session-3",
            gpui::Modifiers {
                shift: true,
                ..Default::default()
            },
            window,
            cx,
        );
    });
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.decks.tabs().len(), before + 1);
        assert_eq!(workspace.decks.active_session(), Some("session-3"));
        assert!(workspace.picks.selected.is_empty());
    });
}

#[gpui::test]
fn an_agent_from_another_project_opens_in_its_parents_strip(cx: &mut TestAppContext) {
    let (fixture, _, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    let (parent_tab, child_tab) = workspace.update_in(cx, |workspace, window, cx| {
        let parent = workspace
            .sessions
            .rows()
            .find(|row| row.id == "session-rich")
            .expect("the parent")
            .clone();
        let mut child = parent.clone();
        child.id = "cross-project-agent".into();
        child.cwd = "/Users/test/elsewhere".into();
        child.parent_session_id = Some(parent.id.clone());
        let project = child.project_id.clone();
        workspace
            .sessions
            .apply_event(
                &project,
                minicode_connection::minicode_protocol::sessions::SessionsListEvent::Upsert {
                    session: Box::new(child),
                },
            )
            .expect("a synthetic agent");
        let parent_tab = workspace
            .decks
            .active_id()
            .expect("the parent's tab")
            .to_owned();
        let child_tab = workspace.decks.open_agent("cross-project-agent");
        workspace.show_active(window, cx);
        (parent_tab, child_tab)
    });
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, _| {
        let strip: Vec<&str> = workspace
            .strip_tabs()
            .iter()
            .map(|tab| tab.id.as_str())
            .collect();
        assert_eq!(workspace.decks.active_id(), Some(child_tab.as_str()));
        assert!(
            strip.contains(&parent_tab.as_str()) && strip.contains(&child_tab.as_str()),
            "the agent's tab and its parent's share one strip: {strip:?}"
        );
    });
}

fn tab_of(
    workspace: &Entity<Workspace>,
    session: &str,
    cx: &mut VisualTestContext,
) -> Option<String> {
    workspace.read_with(cx, |workspace, _| {
        workspace
            .decks
            .tabs()
            .iter()
            .find(|tab| tab.content_id == session)
            .map(|tab| tab.id.clone())
    })
}

#[gpui::test]
fn the_new_tabs_switch_opens_plain_clicks_in_new_tabs_and_lets_the_modifier_replace(
    cx: &mut TestAppContext,
) {
    let (fixture, _, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    cx.update(|_, cx| {
        let runtime = cx.global::<crate::settings::runtime::SettingsRuntime>();
        runtime
            .store
            .borrow_mut()
            .set(
                crate::settings::keybindings::session_click::NEW_TABS_KEY,
                "1",
            )
            .expect("saved switch");
    });
    let before = workspace.read_with(cx, |workspace, _| workspace.decks.tabs().len());
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.select_card("session-3", gpui::Modifiers::none(), window, cx);
    });
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(
            workspace.decks.tabs().len(),
            before + 1,
            "a plain click adds a tab"
        );
        assert_eq!(workspace.decks.active_session(), Some("session-3"));
        assert!(workspace.decks.session_tab("session-rich").is_some());
    });
    let opened = tab_of(&workspace, "session-3", cx).expect("session-3's tab");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.select_card(
            "session-6",
            gpui::Modifiers {
                alt: true,
                ..Default::default()
            },
            window,
            cx,
        );
    });
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.decks.tabs().len(), before + 1, "Option replaces");
        assert_eq!(workspace.decks.active_id(), Some(opened.as_str()));
        assert_eq!(workspace.decks.active_session(), Some("session-6"));
    });
}

#[gpui::test]
fn an_overview_agent_click_appends_a_new_tab_whatever_the_new_tabs_switch_says(
    cx: &mut TestAppContext,
) {
    let (fixture, view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    let option = gpui::Modifiers {
        alt: true,
        ..Default::default()
    };
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.select_card("session-3", option, window, cx);
        workspace.select_card("session-9", option, window, cx);
    });
    let first = tab_of(&workspace, "session-rich", cx).expect("the parent's tab");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.decks.select(&first);
        workspace.show_active(window, cx);
        assert!(workspace.decks.tabs().len() >= 3);
        assert_ne!(
            workspace.decks.tabs().last().map(|tab| tab.id.as_str()),
            Some(first.as_str()),
            "the active tab is not last, so beside it is not the end"
        );
    });
    for (agent, switch) in [("session-6", "0"), ("session-2", "1")] {
        cx.update(|_, cx| {
            let runtime = cx.global::<crate::settings::runtime::SettingsRuntime>();
            runtime
                .store
                .borrow_mut()
                .set(
                    crate::settings::keybindings::session_click::NEW_TABS_KEY,
                    switch,
                )
                .expect("saved switch");
        });
        let before = workspace.read_with(cx, |workspace, _| workspace.decks.tabs().len());
        view.update(cx, |_, cx| {
            cx.emit(crate::session_view::SessionEvent::OpenSession(agent.into()))
        });
        until(cx, "the agent's tab opens", |cx| {
            workspace.read(cx).decks.active_session() == Some(agent)
        });
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(
                workspace.decks.tabs().len(),
                before + 1,
                "{agent} adds a tab"
            );
            assert_eq!(
                workspace
                    .decks
                    .tabs()
                    .last()
                    .map(|tab| tab.content_id.as_str()),
                Some(agent),
                "{agent}'s tab is appended"
            );
            assert!(workspace.decks.session_tab("session-rich").is_some());
        });
    }
}

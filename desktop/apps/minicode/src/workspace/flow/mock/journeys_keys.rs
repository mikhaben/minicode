use minicode_app_client::rules::app_search::SearchScope;
use minicode_connection::minicode_protocol::sessions::{HostSessionSummary, SessionsSend};

use super::journeys::{SAVED, demo_flow};
use super::*;
use crate::palette::PaletteView;
use crate::settings::runtime::SettingsRuntime;

const SCOPE_KEY: &str = "minicode.searchScope.v1";

fn palette(flow: &mut Flow) -> Option<Entity<PaletteView>> {
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .overlays
            .read(cx)
            .top()
            .and_then(|layer| layer.clone().downcast::<PaletteView>().ok())
    })
}

fn chord(flow: &mut Flow, keys: &str) {
    flow.cx.simulate_keystrokes(keys);
    flow.cx.run_until_parked();
}

fn open_row(flow: &mut Flow) -> Option<String> {
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .open
            .as_ref()
            .map(|view| view.read(cx).row_id().to_owned())
    })
}

pub(super) fn settings_root(flow: &mut Flow, overrides: Option<&str>) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("a settings root");
    if let Some(overrides) = overrides {
        let mut settings = DeviceSettings::load(&root.path().join("preferences"));
        settings
            .set(crate::shortcuts::STORAGE_KEY, overrides)
            .expect("the keybinding overrides are saved");
    }
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(root.path(), cx));
    root
}

#[gpui::test]
fn toggles_search_from_its_shortcut_opens_on_the_remembered_scope_and_leaves_scope_digits_to_the_palette(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let _root = settings_root(&mut flow, None);
    flow.open(SAVED);
    flow.cx.update(|_, cx| {
        let runtime = cx.global::<SettingsRuntime>().clone();
        runtime
            .store
            .borrow_mut()
            .set(SCOPE_KEY, "conversations")
            .expect("the remembered scope");
    });
    chord(&mut flow, "cmd-k");
    let open = palette(&mut flow).expect("the search shortcut opens the palette");
    assert_eq!(
        open.read_with(flow.cx, |palette, _| palette.scope()),
        SearchScope::Conversations,
        "the palette opens on the remembered scope"
    );
    chord(&mut flow, "cmd-1");
    assert_eq!(
        open.read_with(flow.cx, |palette, _| palette.scope()),
        SearchScope::All,
        "the open palette takes its scope digit"
    );
    assert_eq!(open_row(&mut flow).as_deref(), Some(SAVED));
    chord(&mut flow, "cmd-k");
    assert!(
        palette(&mut flow).is_none(),
        "the shortcut closes the open palette"
    );
    chord(&mut flow, "cmd-1");
    assert!(palette(&mut flow).is_none());
    assert_eq!(open_row(&mut flow).as_deref(), Some(SAVED));
}

#[gpui::test]
fn runs_session_previous_from_a_tab_digit_once_tab_activate_is_disabled_and_leaves_the_digit_to_the_palette(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let overrides = serde_json::json!({
        "Tab: Activate 1–8": null,
        "Session: Previous in Current Tab": "cmd-1",
    })
    .to_string();
    let _root = settings_root(&mut flow, Some(&overrides));
    flow.open(SAVED);
    chord(&mut flow, "cmd-1");
    let previous = flow.until(
        "Session: Previous opens another session",
        |workspace, cx| {
            let open = workspace
                .open
                .as_ref()
                .map(|view| view.read(cx).row_id().to_owned())?;
            (open != SAVED).then_some(open)
        },
    );
    chord(&mut flow, "cmd-down");
    flow.until(
        "Session: Next returns to the saved session",
        |workspace, cx| {
            (workspace
                .open
                .as_ref()
                .map(|view| view.read(cx).row_id().to_owned())
                .as_deref()
                == Some(SAVED))
            .then_some(())
        },
    );
    assert_ne!(previous, SAVED);
    chord(&mut flow, "cmd-k");
    let open = palette(&mut flow).expect("the search shortcut opens the palette");
    chord(&mut flow, "cmd-1");
    assert_eq!(
        open.read_with(flow.cx, |palette, _| palette.scope()),
        SearchScope::All,
        "the open palette takes the digit"
    );
    assert_eq!(open_row(&mut flow).as_deref(), Some(SAVED));
}

fn history_row(palette: &Entity<PaletteView>, cx: &App) -> Option<HostSessionSummary> {
    palette
        .read(cx)
        .model()
        .read(cx)
        .sessions
        .iter()
        .find(|row| row.id == SAVED)
        .cloned()
}

#[gpui::test]
fn keeps_project_history_clocks_and_revisions_exact_while_a_hidden_transcript_streams(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let _root = settings_root(&mut flow, None);
    flow.open(SAVED);
    chord(&mut flow, "cmd-k");
    let open = palette(&mut flow).expect("the search shortcut opens the palette");
    let resting = flow.until("the history row is listed", |_, cx| history_row(&open, cx));
    let send = serde_json::from_value(serde_json::json!({
        "sessionId": SAVED,
        "text": "Stream in the background",
    }))
    .expect("send params");
    flow.call::<SessionsSend>(send);
    flow.until("the history row runs", |_, cx| {
        history_row(&open, cx)
            .filter(|row| row.status == SessionStatus::Running)
            .map(|_| ())
    });
    let gated = flow.until(
        "the hidden stream saves up to its approval",
        |workspace, _| {
            workspace
                .sessions
                .rows()
                .find(|row| row.id == SAVED)
                .filter(|row| {
                    row.needs_input
                        && row.revision > resting.revision
                        && row.updated_at > resting.updated_at
                })
                .cloned()
        },
    );
    flow.until(
        "the history row keeps the daemon's clock and revision",
        |workspace, cx| {
            let latest = workspace.sessions.rows().find(|row| row.id == SAVED)?;
            let shown = history_row(&open, cx)?;
            (latest.revision >= gated.revision
                && shown.updated_at == latest.updated_at
                && shown.revision == latest.revision
                && shown.status == latest.status)
                .then_some(())
        },
    );
    assert!(palette(&mut flow).is_some(), "the palette stays open");
}

fn archive_frames(flow: &Flow, id: &str) -> usize {
    flow.sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter(|frame| {
            frame.contains(&format!("\"sessionId\":\"{id}\""))
                && frame.contains("\"archived\":true")
        })
        .count()
}

#[gpui::test]
fn archives_the_focused_conversation_from_its_shortcut_but_not_when_held_or_over_the_palette(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let _root = settings_root(&mut flow, None);
    flow.open(SAVED);
    let composer = flow
        .view()
        .read_with(flow.cx, |view, _| view.composer().clone());
    composer.update(flow.cx, |composer, cx| composer.set_text("keep typing", cx));
    chord(&mut flow, "cmd-k");
    assert!(palette(&mut flow).is_some());
    chord(&mut flow, "cmd-shift-a");
    chord(&mut flow, "escape");
    assert!(palette(&mut flow).is_none());
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let composer = workspace
            .open
            .as_ref()
            .expect("the open conversation")
            .read(cx)
            .composer()
            .clone();
        window.focus(&gpui::Focusable::focus_handle(composer.read(cx), cx), cx);
    });
    flow.cx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("cmd-shift-a").expect("the archive chord"),
        is_held: true,
        prefer_character_input: false,
    });
    flow.cx.run_until_parked();
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(
            !workspace.picks.removing.contains(SAVED)
                && workspace
                    .decks
                    .tabs()
                    .iter()
                    .any(|tab| tab.content_id == SAVED),
            "a held archive chord archived the conversation"
        );
    });
    chord(&mut flow, "cmd-shift-a");
    flow.until_sent_with(
        "sessions.update",
        &[&format!("\"sessionId\":\"{SAVED}\""), "\"archived\":true"],
    );
    flow.until("the archived conversation's tab closes", |workspace, _| {
        (!workspace
            .decks
            .tabs()
            .iter()
            .any(|tab| tab.content_id == SAVED))
        .then_some(())
    });
    assert_eq!(
        archive_frames(&flow, SAVED),
        1,
        "the press over the open palette archived nothing"
    );
}

fn project_order(flow: &mut Flow) -> Vec<String> {
    flow.workspace.read_with(flow.cx, |workspace, _| {
        let listed: Vec<String> = workspace
            .sessions
            .projects()
            .iter()
            .filter(|project| project.listed)
            .map(|project| project.cwd.clone())
            .collect();
        let sections = crate::workspace::project_rail::rail_sections(
            &listed,
            &workspace.projects.order,
            &workspace.projects.pinned,
        );
        sections
            .pinned
            .into_iter()
            .chain(sections.projects)
            .collect::<Vec<_>>()
    })
}

#[gpui::test]
fn steps_through_the_rail_projects_from_their_shortcuts_once_per_press_unless_text_is_typed(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let _root = settings_root(&mut flow, None);
    crate::workspace::narrow::tests::explorer_window(flow.cx);
    flow.open(SAVED);
    let selected = |flow: &mut Flow| {
        flow.workspace
            .read_with(flow.cx, |workspace, cx| workspace.selected_project(cx))
    };
    let order = project_order(&mut flow);
    assert!(order.len() > 2, "the demo lists several projects");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.navigate_project(Some(&order[0]), window, cx)
    });
    let composer = flow.until("the selected project's composer", |workspace, cx| {
        workspace
            .new_session_draft()
            .map(|draft| draft.read(cx).composer().clone())
            .or_else(|| {
                workspace
                    .open
                    .as_ref()
                    .map(|view| view.read(cx).composer().clone())
            })
    });
    composer.update(flow.cx, |composer, cx| composer.set_text("typed", cx));
    flow.cx.update(|window, cx| {
        window.focus(&gpui::Focusable::focus_handle(composer.read(cx), cx), cx);
    });
    chord(&mut flow, "cmd-shift-right");
    assert_eq!(
        selected(&mut flow).as_deref(),
        Some(order[0].as_str()),
        "the composer's text keeps the chord"
    );
    composer.update(flow.cx, |composer, cx| composer.set_text("", cx));
    chord(&mut flow, "cmd-shift-right");
    assert_eq!(selected(&mut flow).as_deref(), Some(order[1].as_str()));
    flow.cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(80));
    chord(&mut flow, "cmd-shift-left");
    chord(&mut flow, "cmd-shift-left");
    assert_eq!(
        selected(&mut flow).as_deref(),
        Some(order[0].as_str()),
        "a second press within 80 ms is the same press, as React's run debounce has it"
    );
    flow.cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(80));
    chord(&mut flow, "cmd-shift-left");
    assert_eq!(
        selected(&mut flow).as_deref(),
        order.last().map(String::as_str),
        "Previous wraps from the first project to the last"
    );
}

#[gpui::test]
fn with_the_rail_collapsed_a_project_step_moves_the_view_and_keeps_the_hidden_selection(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let _root = settings_root(&mut flow, None);
    crate::workspace::narrow::tests::explorer_window(flow.cx);
    flow.open(SAVED);
    let order = project_order(&mut flow);
    assert!(order.len() > 2, "the demo lists several projects");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.select_project(&order[0], window, cx);
        workspace.toggle_project_rail(cx);
    });
    let shown = |workspace: &Workspace, cx: &App| {
        let id = &workspace.decks.active()?.focused_id;
        match workspace.new_sessions.get(id) {
            Some((draft, _)) => Some(draft.read(cx).cwd().to_owned()),
            None => Some(super::journeys::project_of(workspace, id).1),
        }
    };
    let next = order[1].clone();
    flow.until("the first project is shown", |workspace, cx| {
        shown(workspace, cx).filter(|cwd| {
            minicode_app_client::rules::workspace_tabs::same_project_path(cwd, &order[0])
        })
    });
    chord(&mut flow, "cmd-shift-right");
    flow.until("the step shows the next project", |workspace, cx| {
        shown(workspace, cx)
            .filter(|cwd| minicode_app_client::rules::workspace_tabs::same_project_path(cwd, &next))
    });
    assert_eq!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.projects.selected.clone()),
        order[0],
        "the collapsed rail's hidden project selection stays put"
    );
}

pub(super) fn tabs(flow: &mut Flow) -> (usize, Option<String>) {
    flow.workspace.read_with(flow.cx, |workspace, _| {
        (
            workspace.decks().tabs().len(),
            workspace.decks().active().map(|tab| tab.id.clone()),
        )
    })
}

pub(super) fn rail_neighbour(flow: &mut Flow, from: &str, delta: i32) -> String {
    flow.workspace.read_with(flow.cx, |workspace, _| {
        let ids = workspace
            .rail_items
            .iter()
            .filter_map(|item| match &item.item {
                crate::rail::Item::Session(card) => Some(card.id.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        minicode_app_client::rules::workspace_tabs::adjacent_item_id(&ids, Some(from), delta)
            .filter(|id| *id != from)
            .expect("a neighbouring rail session")
            .to_owned()
    })
}

pub(super) fn shows(flow: &mut Flow, session: &str) {
    let wanted = session.to_owned();
    flow.until(
        &format!("the active tab shows {session}"),
        |workspace, cx| {
            (workspace
                .open
                .as_ref()
                .map(|view| view.read(cx).row_id().to_owned())
                .as_deref()
                == Some(wanted.as_str()))
            .then_some(())
        },
    );
}

fn open_in_own_tab(flow: &mut Flow, session: &str) {
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let row = workspace
            .sessions
            .rows()
            .find(|row| row.id == session)
            .cloned()
            .expect("the session row");
        let separate = gpui::Modifiers {
            alt: true,
            ..Default::default()
        };
        workspace.open_clicked(&row, separate, window, cx);
    });
    shows(flow, session);
}

fn past_shortcut_debounce(flow: &mut Flow) {
    flow.cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(100));
    flow.cx.run_until_parked();
}

#[gpui::test]
fn bound_session_step_shortcuts_switch_the_active_tab_like_a_plain_rail_click(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let overrides = serde_json::json!({
        "Session: Previous in Current Tab": "alt-1",
        "Session: Next in Current Tab": "alt-2",
    })
    .to_string();
    let _root = settings_root(&mut flow, Some(&overrides));
    flow.until("the saved session is listed", |workspace, _| {
        (workspace.sessions.is_loaded() && workspace.sessions.rows().any(|row| row.id == SAVED))
            .then_some(())
    });
    open_in_own_tab(&mut flow, SAVED);
    let target = rail_neighbour(&mut flow, SAVED, 1);
    let (count, tab) = tabs(&mut flow);
    chord(&mut flow, "alt-2");
    shows(&mut flow, &target);
    assert_eq!(
        tabs(&mut flow),
        (count, tab.clone()),
        "Session: Next opened {target} in a new tab instead of the active one"
    );
    past_shortcut_debounce(&mut flow);
    chord(&mut flow, "alt-1");
    shows(&mut flow, SAVED);
    assert_eq!(
        tabs(&mut flow),
        (count, tab),
        "Session: Previous kept the tab"
    );
}

#[gpui::test]
fn a_session_step_shortcut_activates_the_tab_already_showing_its_target(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let overrides = serde_json::json!({ "Session: Next in Current Tab": "alt-2" }).to_string();
    let _root = settings_root(&mut flow, Some(&overrides));
    flow.open(SAVED);
    let (_, saved_tab) = tabs(&mut flow);
    let saved_tab = saved_tab.expect("the saved session's tab");
    let target = rail_neighbour(&mut flow, SAVED, 1);
    open_in_own_tab(&mut flow, &target);
    let (count, target_tab) = tabs(&mut flow);
    assert_ne!(target_tab.as_deref(), Some(saved_tab.as_str()));
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.select_tab(&saved_tab, window, cx)
    });
    shows(&mut flow, SAVED);
    chord(&mut flow, "alt-2");
    shows(&mut flow, &target);
    assert_eq!(
        tabs(&mut flow),
        (count, target_tab),
        "Session: Next must activate the tab already showing {target}"
    );
}

fn click_row(flow: &mut Flow, session: &str) {
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.select_card(session, gpui::Modifiers::default(), window, cx)
    });
    shows(flow, session);
}

pub(super) fn row_cwd(flow: &mut Flow, session: &str) -> String {
    flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id == session)
            .map(|row| row.cwd.clone())
            .expect("the session row")
    })
}

pub(super) fn open_sessions_in_new_tabs(flow: &mut Flow) {
    flow.cx.update(|_, cx| {
        let runtime = cx.global::<SettingsRuntime>().clone();
        runtime
            .store
            .borrow_mut()
            .set(
                crate::settings::keybindings::session_click::NEW_TABS_KEY,
                "1",
            )
            .expect("the new-tabs choice");
    });
}

#[gpui::test]
fn a_plain_click_and_the_next_shortcut_replace_the_selected_tab_across_projects(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let overrides = serde_json::json!({ "Session: Next in Current Tab": "alt-2" }).to_string();
    let _root = settings_root(&mut flow, Some(&overrides));
    flow.open(SAVED);
    let (count, tab) = tabs(&mut flow);
    assert_eq!(count, 1, "one tab open");
    let target = rail_neighbour(&mut flow, SAVED, 1);
    assert_ne!(
        row_cwd(&mut flow, &target),
        row_cwd(&mut flow, SAVED),
        "the target belongs to another project"
    );
    click_row(&mut flow, &target);
    assert_eq!(
        tabs(&mut flow),
        (1, tab.clone()),
        "a plain click on another project's session replaced the selected tab"
    );
    click_row(&mut flow, SAVED);
    past_shortcut_debounce(&mut flow);
    chord(&mut flow, "alt-2");
    shows(&mut flow, &target);
    assert_eq!(
        tabs(&mut flow),
        (1, tab),
        "Session: Next to another project's session replaced the selected tab"
    );
}

#[gpui::test]
fn with_sessions_opening_in_new_tabs_a_plain_click_opens_a_second_tab(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let _root = settings_root(&mut flow, None);
    open_sessions_in_new_tabs(&mut flow);
    flow.open(SAVED);
    let (count, tab) = tabs(&mut flow);
    let target = rail_neighbour(&mut flow, SAVED, 1);
    click_row(&mut flow, &target);
    let (after, active) = tabs(&mut flow);
    assert_eq!(after, count + 1, "a plain click opened a separate tab");
    assert_ne!(active, tab);
}

#[gpui::test]
fn with_sessions_opening_in_new_tabs_the_next_shortcut_opens_a_second_tab(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let overrides = serde_json::json!({ "Session: Next in Current Tab": "alt-2" }).to_string();
    let _root = settings_root(&mut flow, Some(&overrides));
    open_sessions_in_new_tabs(&mut flow);
    flow.open(SAVED);
    let (count, tab) = tabs(&mut flow);
    let target = rail_neighbour(&mut flow, SAVED, 1);
    chord(&mut flow, "alt-2");
    shows(&mut flow, &target);
    let (after, active) = tabs(&mut flow);
    assert_eq!(after, count + 1, "Session: Next opened a separate tab");
    assert_ne!(active, tab);
}

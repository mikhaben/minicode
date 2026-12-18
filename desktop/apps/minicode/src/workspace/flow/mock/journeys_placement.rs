use minicode_app_client::rules::workspace_tabs::same_project_path;

use super::journeys::{SAVED, demo_flow};
use super::journeys_keys::{
    open_sessions_in_new_tabs, rail_neighbour, row_cwd, settings_root, shows, tabs,
};
use super::*;
use crate::quick_composer::QuickComposer;

fn notification_click(flow: &mut Flow, session: &str) {
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_id(session, window, cx)
    });
    shows(flow, session);
}

fn other_project_session(flow: &mut Flow) -> String {
    let target = rail_neighbour(flow, SAVED, 1);
    assert_ne!(
        row_cwd(flow, &target),
        row_cwd(flow, SAVED),
        "the target belongs to another project"
    );
    target
}

#[gpui::test]
fn a_notification_click_replaces_the_selected_tab_with_another_projects_session(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let _root = settings_root(&mut flow, None);
    flow.open(SAVED);
    let (count, tab) = tabs(&mut flow);
    assert_eq!(count, 1, "one tab open");
    let target = other_project_session(&mut flow);
    notification_click(&mut flow, &target);
    assert_eq!(
        tabs(&mut flow),
        (1, tab),
        "a notification click on another project's session replaced the selected tab"
    );
}

#[gpui::test]
fn with_sessions_opening_in_new_tabs_a_notification_click_opens_a_second_tab(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let _root = settings_root(&mut flow, None);
    open_sessions_in_new_tabs(&mut flow);
    flow.open(SAVED);
    let (count, tab) = tabs(&mut flow);
    let target = other_project_session(&mut flow);
    notification_click(&mut flow, &target);
    let (after, active) = tabs(&mut flow);
    assert_eq!(
        after,
        count + 1,
        "a notification click opened a separate tab"
    );
    assert_ne!(active, tab);
}

fn quick_composer(flow: &mut Flow) -> Entity<QuickComposer> {
    let workspace = flow.workspace.clone();
    flow.cx.update(|_, cx| {
        crate::workspace::quick_composer::install_quick_composer(&workspace, false, cx)
    });
    flow.cx
        .update(|_, cx| crate::quick_composer::panel::show(cx));
    let quick = flow
        .cx
        .update(|_, cx| crate::quick_composer::panel::composer(cx))
        .expect("quick composer");
    flow.until("Quick Composer loads its model", |_, cx| {
        quick.read(cx).is_ready().then_some(())
    });
    quick
}

fn session_outside(flow: &mut Flow, project: &str) -> String {
    flow.until("a session of another project is listed", |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| !same_project_path(&row.cwd, project))
            .map(|row| row.id.clone())
    })
}

fn quick_send(flow: &mut Flow, quick: &Entity<QuickComposer>) -> String {
    let before = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .map(|row| row.id.clone())
            .collect::<Vec<_>>()
    });
    quick.update(flow.cx, |quick, cx| {
        quick
            .prompt()
            .update(cx, |field, cx| field.set_text("Placement check", cx));
        quick.submit(true, cx);
    });
    flow.until("the quick session opens", |workspace, _| {
        workspace
            .decks
            .active_session()
            .filter(|id| !before.iter().any(|known| known == id))
            .map(str::to_owned)
    })
}

fn one_tab_outside_the_quick_project(flow: &mut Flow) -> (Entity<QuickComposer>, Option<String>) {
    flow.until("the sessions are listed", |workspace, _| {
        workspace.sessions.is_loaded().then_some(())
    });
    let quick = quick_composer(flow);
    let project = quick
        .read_with(flow.cx, |quick, _| quick.cwd().map(str::to_owned))
        .expect("the quick composer's project");
    let other = session_outside(flow, &project);
    flow.open(&other);
    let (count, tab) = tabs(flow);
    assert_eq!(count, 1, "one tab open");
    (quick, tab)
}

#[gpui::test]
fn a_quick_composer_send_replaces_the_selected_tab_with_its_new_session(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let _root = settings_root(&mut flow, None);
    let (quick, tab) = one_tab_outside_the_quick_project(&mut flow);
    quick_send(&mut flow, &quick);
    assert_eq!(
        tabs(&mut flow),
        (1, tab),
        "Quick Composer's new session in another project replaced the selected tab"
    );
}

#[gpui::test]
fn with_sessions_opening_in_new_tabs_a_quick_composer_send_opens_a_second_tab(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let _root = settings_root(&mut flow, None);
    let (quick, tab) = one_tab_outside_the_quick_project(&mut flow);
    open_sessions_in_new_tabs(&mut flow);
    quick_send(&mut flow, &quick);
    let (after, active) = tabs(&mut flow);
    assert_eq!(
        after, 2,
        "Quick Composer's new session opened a separate tab"
    );
    assert_ne!(active, tab);
}

fn type_into(flow: &mut Flow, composer: &Entity<crate::composer::Composer>, text: &str) {
    let text = text.to_owned();
    composer.update(flow.cx, |composer, cx| composer.append_insert(&text, cx));
}

fn typed(flow: &mut Flow, composer: &Entity<crate::composer::Composer>) -> Option<String> {
    composer.read_with(flow.cx, |composer, cx| {
        composer
            .draft(cx)
            .map(|draft| draft.text.trim_end().to_owned())
    })
}

fn open_composer(flow: &mut Flow) -> Entity<crate::composer::Composer> {
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .open
            .as_ref()
            .expect("an open conversation")
            .read(cx)
            .composer()
            .clone()
    })
}

fn a_new_session_keeps_its_tab_and_text_when_a_session_is_opened(
    cx: &mut TestAppContext,
    new_tabs: bool,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let _root = settings_root(&mut flow, None);
    if new_tabs {
        open_sessions_in_new_tabs(&mut flow);
    }
    flow.open(SAVED);
    let target = other_project_session(&mut flow);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.until("the new chat is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    type_into(&mut flow, &composer, "Unsent idea");
    let (count, draft_tab) = tabs(&mut flow);
    notification_click(&mut flow, &target);
    flow.cx.run_until_parked();
    let (after, active) = tabs(&mut flow);
    assert_eq!(after, count + 1, "the session opens in a tab of its own");
    assert_ne!(active, draft_tab, "the opened session is selected");
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(
            workspace
                .decks()
                .tabs()
                .iter()
                .any(|tab| Some(&tab.id) == draft_tab.as_ref()),
            "the New session tab stays open"
        );
        assert!(
            workspace
                .new_sessions
                .values()
                .any(|(kept, _)| kept == &draft),
            "the New session draft is not released"
        );
    });
    assert_eq!(typed(&mut flow, &composer).as_deref(), Some("Unsent idea"));
}

#[gpui::test]
fn opening_a_session_from_a_new_session_tab_keeps_that_tab_and_its_text(cx: &mut TestAppContext) {
    a_new_session_keeps_its_tab_and_text_when_a_session_is_opened(cx, false);
}

#[gpui::test]
fn with_sessions_opening_in_new_tabs_a_new_session_tab_also_keeps_its_text(
    cx: &mut TestAppContext,
) {
    a_new_session_keeps_its_tab_and_text_when_a_session_is_opened(cx, true);
}

#[gpui::test]
fn unsent_text_in_two_conversations_survives_switching_between_them_in_one_tab(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let _root = settings_root(&mut flow, None);
    flow.open(SAVED);
    let target = other_project_session(&mut flow);
    let first = open_composer(&mut flow);
    type_into(&mut flow, &first, "For the first");
    notification_click(&mut flow, &target);
    assert_eq!(
        tabs(&mut flow).0,
        1,
        "a plain click replaced the conversation tab"
    );
    let second = open_composer(&mut flow);
    type_into(&mut flow, &second, "For the second");
    notification_click(&mut flow, SAVED);
    let back = open_composer(&mut flow);
    assert_eq!(typed(&mut flow, &back).as_deref(), Some("For the first"));
    notification_click(&mut flow, &target);
    let again = open_composer(&mut flow);
    assert_eq!(typed(&mut flow, &again).as_deref(), Some("For the second"));
}

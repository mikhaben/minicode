use super::*;
use crate::settings::flow_tests::{Fixture, until};
use gpui::{Focusable, TestAppContext, VisualTestContext, px, size};
use minicode_app_client::rules::inbox_start::linked_work_item;
use minicode_app_core::testing::keyboard::tab_activate;
use minicode_connection::minicode_protocol::inbox::InboxKind;

pub(crate) fn shell(
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, &mut VisualTestContext, Fixture) {
    shell_scenario(cx, "demo")
}

pub(crate) fn shell_scenario<'a>(
    cx: &'a mut TestAppContext,
    scenario: &str,
) -> (Entity<Workspace>, &'a mut VisualTestContext, Fixture) {
    let fixture = Fixture::with_scenario(cx, scenario);
    let workspace = fixture.workspace().clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        crate::offline::Shell::new(None, workspace.clone(), cx)
    });
    cx.simulate_resize(size(px(1440.), px(900.)));
    cx.simulate_a11y_activation();
    until(cx, "workspace restored", |cx| {
        workspace.read(cx).restore == crate::workspace::Restore::Applied
            && workspace.read(cx).sessions.is_loaded()
    });
    workspace.update(cx, |workspace, cx| {
        workspace
            .terminals()
            .update(cx, |terminals, cx| terminals.hide(cx))
    });
    (workspace, cx, fixture)
}

pub(crate) fn isolate_surface(
    workspace: &Entity<Workspace>,
    surface: gpui::AnyView,
    cx: &mut VisualTestContext,
) {
    workspace.update(cx, |workspace, cx| {
        workspace.capture_surface = Some(surface);
        cx.notify();
    });
}

pub(crate) fn mount(
    cx: &mut TestAppContext,
    refuse: bool,
) -> (
    Entity<Workspace>,
    &mut VisualTestContext,
    Fixture,
    String,
    LinkedWorkItem,
) {
    let (workspace, cx, fixture) = shell(cx);
    let state = workspace.update(cx, |workspace, cx| {
        workspace.inbox_state_of(None, cx).expect("Inbox state")
    });
    until(cx, "session list and PR snapshot", |cx| {
        workspace.read(cx).sessions.is_loaded()
            && state
                .read(cx)
                .snapshot()
                .items
                .iter()
                .any(|entry| entry.item.kind == InboxKind::Pr)
    });
    let target = state.read_with(cx, |state, _| {
        linked_work_item(
            &state
                .snapshot()
                .items
                .iter()
                .find(|entry| entry.item.kind == InboxKind::Pr)
                .expect("PR")
                .item,
        )
        .expect("link")
    });
    let session = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| !row.archived && !row.needs_input)
            .expect("session")
            .id
            .clone()
    });
    if refuse {
        fixture.faults().send(serde_json::json!({"action":"fail", "method":"inbox.item", "times":1,
            "error":{"code":"not_found","message":"Synthetic missing PR","retryable":false,"uncertain":false}}));
    }
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_work_item(&target, &session, window, cx)
    });
    until(cx, "linked panel reads its item", |cx| {
        workspace
            .read(cx)
            .linked_panel(&session)
            .is_some_and(|panel| {
                panel.read(cx).detail().is_some() || panel.read(cx).error().is_some()
            })
    });
    workspace.update(cx, |workspace, cx| {
        workspace
            .terminals()
            .update(cx, |terminals, cx| terminals.hide(cx))
    });
    until(cx, "conversation loaded", |cx| {
        workspace
            .read(cx)
            .open
            .as_ref()
            .is_some_and(|view| view.read(cx).live().value().is_some())
    });
    (workspace, cx, fixture, session, target)
}

#[gpui::test]
fn tab_opens_a_failed_linked_items_url_and_closes_its_panel(cx: &mut TestAppContext) {
    let (workspace, cx, _fixture, session, target) = mount(cx, true);
    tab_activate(cx, "Button", "Open on GitHub", "space");
    assert_eq!(cx.cx.opened_url(), Some(target.url));
    tab_activate(cx, "Button", "Close pull request panel", "enter");
    assert!(workspace.read_with(cx, |workspace, _| {
        workspace.linked_panel(&session).is_none()
    }));
}

#[gpui::test]
fn escape_in_the_conversation_closes_the_visible_linked_panel(cx: &mut TestAppContext) {
    let (workspace, cx, _fixture, session, _) = mount(cx, false);
    workspace.update_in(cx, |workspace, window, cx| {
        let composer = workspace
            .open
            .as_ref()
            .expect("conversation")
            .read(cx)
            .composer()
            .clone();
        window.focus(&composer.read(cx).focus_handle(cx), cx);
    });
    cx.simulate_keystrokes("escape");
    assert!(workspace.read_with(cx, |workspace, _| {
        workspace.linked_panel(&session).is_none()
    }));
}

#[gpui::test]
fn the_linked_panel_overlays_a_narrow_conversation_instead_of_squeezing_it(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _fixture, session, target) = mount(cx, false);
    for (width, overlay) in [(1440., false), (950., true), (700., true), (1440., false)] {
        cx.simulate_resize(size(px(width), px(900.)));
        minicode_launch::testing::render_frame(cx);
        let (panel, conversation) = cx.update(|window, _| {
            let rows = minicode_ui::a11y::Tree::read(window)
                .expect("tree")
                .measurements();
            let panel = rows
                .iter()
                .find(|row| row.control.name.starts_with("Linked pull request #"))
                .expect("panel")
                .bounds;
            let conversation = rows
                .iter()
                .find(|row| {
                    row.control.name == "Ask, build, / for commands, @ for references..."
                        && row.control.role == "MultilineTextInput"
                })
                .expect("composer")
                .bounds;
            (panel, conversation)
        });
        assert_eq!(
            conversation[0] + conversation[2] > panel[0],
            overlay,
            "width {width}: panel {panel:?}, composer {conversation:?}"
        );
        workspace.update(cx, |workspace, cx| {
            workspace.close_linked_panel(&session, cx)
        });
        minicode_launch::testing::render_frame(cx);
        let unpaneled = cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("tree")
                .measurements()
                .into_iter()
                .find(|row| {
                    row.control.name == "Ask, build, / for commands, @ for references..."
                        && row.control.role == "MultilineTextInput"
                })
                .expect("composer")
                .bounds
        });
        if overlay {
            assert_eq!(
                conversation[2], unpaneled[2],
                "narrow panel preserves the conversation width at {width}"
            );
        } else {
            assert!(
                conversation[2] < unpaneled[2],
                "wide panel shares the conversation width at {width}"
            );
        }
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_work_item(&target, &session, window, cx)
        });
    }
}

#[gpui::test]
fn hidden_linked_checks_pause_and_refresh_once_on_panel_and_window_resume(cx: &mut TestAppContext) {
    let (workspace, cx, fixture, session, _) = mount(cx, false);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let checks = workspace.read_with(cx, |workspace, cx| {
        workspace
            .linked_panel(&session)
            .expect("panel")
            .read(cx)
            .detail()
            .expect("detail")
            .read(cx)
            .pr()
            .expect("PR")
            .checks
            .clone()
            .expect("checks")
    });
    until(cx, "checks loaded", |cx| !checks.read(cx).is_loading());
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_settings_page("general", window, cx)
    });
    cx.run_until_parked();
    let before = fixture.calls("inbox.github.prChecks").len();
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(90));
    cx.run_until_parked();
    assert_eq!(
        fixture.calls("inbox.github.prChecks").len(),
        before,
        "a hidden panel does not poll"
    );
    let settings = workspace.read_with(cx, |workspace, _| {
        workspace.settings_view.clone().expect("settings")
    });
    settings.update(cx, |_, cx| cx.emit(crate::settings::view::Dismiss));
    until(cx, "panel resume refresh", |_| {
        fixture.calls("inbox.github.prChecks").len() > before
    });
    assert_eq!(fixture.calls("inbox.github.prChecks").len(), before + 1);
    cx.deactivate_window();
    cx.run_until_parked();
    let before = fixture.calls("inbox.github.prChecks").len();
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(90));
    cx.run_until_parked();
    assert_eq!(
        fixture.calls("inbox.github.prChecks").len(),
        before,
        "a background window does not poll"
    );
    cx.update(|window, _| window.activate_window());
    until(cx, "window resume refresh", |_| {
        fixture.calls("inbox.github.prChecks").len() > before
    });
    assert_eq!(fixture.calls("inbox.github.prChecks").len(), before + 1);
}

#[gpui::test]
fn retained_inbox_checks_pause_behind_settings_and_refresh_on_return(cx: &mut TestAppContext) {
    let (workspace, cx, fixture) = shell(cx);
    workspace.update_in(cx, |workspace, window, cx| workspace.open_inbox(window, cx));
    let inbox = workspace.read_with(cx, |workspace, _| workspace.inbox().expect("Inbox").clone());
    until(cx, "Inbox PR loaded", |cx| {
        inbox
            .read(cx)
            .detail()
            .is_some_and(|detail| detail.read(cx).pr().is_some())
    });
    let checks = inbox.read_with(cx, |inbox, cx| {
        inbox
            .detail()
            .expect("detail")
            .read(cx)
            .pr()
            .expect("PR")
            .checks
            .clone()
            .expect("checks")
    });
    until(cx, "checks loaded", |cx| !checks.read(cx).is_loading());
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_settings_page("general", window, cx)
    });
    cx.run_until_parked();
    let before = fixture.calls("inbox.github.prChecks").len();
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(90));
    cx.run_until_parked();
    assert_eq!(
        fixture.calls("inbox.github.prChecks").len(),
        before,
        "the retained Inbox does not poll behind settings"
    );
    workspace.update_in(cx, |workspace, window, cx| workspace.open_inbox(window, cx));
    until(cx, "Inbox resume refresh", |_| {
        fixture.calls("inbox.github.prChecks").len() > before
    });
    assert_eq!(fixture.calls("inbox.github.prChecks").len(), before + 1);
}

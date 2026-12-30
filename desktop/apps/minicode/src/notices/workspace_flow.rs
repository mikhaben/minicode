use super::*;
use crate::support::serve;
use gpui::Focusable;
use minicode_connection::link::ConnectInfo;
use minicode_ui::locator::{Find, Target};

#[gpui::test]
fn tab_opens_a_reminders_title_and_clears_only_its_due_version(cx: &mut TestAppContext) {
    use crate::settings::flow_tests::until;
    use minicode_app_core::testing::keyboard::tab_activate;
    let (workspace, cx, fixture) = crate::workspace::linked_panels::tests::shell(cx);
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
    cx.simulate_a11y_activation();
    until(cx, "session list loaded", |cx| {
        workspace.read(cx).sessions.is_loaded()
    });
    let row = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| !row.archived)
            .expect("session")
            .clone()
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace
            .terminals()
            .update(cx, |terminals, cx| terminals.hide(cx));
        workspace
            .take_reminder_notices(
                Ok(vec![
                    minicode_connection::minicode_protocol::automations::SessionReminder {
                        session_id: row.id.clone(),
                        title: "Keyboard reminder".into(),
                        harness: row.harness,
                        cwd: row.cwd.clone(),
                        due_at: 123,
                        fired_at: Some(123),
                    },
                ]),
                cx,
            )
            .expect("reminder snapshot");
        window.focus(&workspace.focus, cx);
    });
    tab_activate(cx, "Link", "Keyboard reminder", "space");
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace
            .decks
            .active_session()
            .map(str::to_owned)),
        Some(row.id.clone())
    );
    until(cx, "reminder clear requested", |_| {
        fixture.calls("reminders.clear").iter().any(|frame| {
            frame["params"]["sessionId"] == row.id && frame["params"]["expectedDueAt"] == 123
        })
    });
}

#[gpui::test]
fn the_notice_stack_sits_left_of_the_docked_panel_in_both_rail_states(cx: &mut TestAppContext) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    cx.update(|cx| {
        crate::settings::appearance::lay_out_sessions_in(
            crate::settings::appearance::SESSIONS_IN_RAIL,
            cx,
        )
    });
    let root = tempfile::tempdir().expect("isolated notice layout");
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        Workspace::new(
            Some(fixture.machine.clone()),
            DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    minicode_launch::testing::wait_for(cx, &Find::Id("update-all-harnesses".into()), None, WAIT);
    let stack = |cx: &mut VisualTestContext| {
        minicode_launch::testing::locate(cx, &Find::Id("notice-stack".into()), None)
            .expect("the notice stack")
            .bounds
    };
    let viewport = cx.update(|window, _| window.viewport_size());
    assert!(
        stack(cx).right() > viewport.width - gpui::px(20.),
        "with the panel closed the stack keeps to the window's edge"
    );
    workspace.update(cx, |workspace, cx| workspace.toggle_session_sidebar(cx));
    for collapsed in [false, true] {
        if collapsed {
            workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
        }
        minicode_launch::testing::render_frame(cx);
        let panel = cx.debug_bounds("side-panel").expect("the docked panel");
        let notices = stack(cx);
        assert!(
            notices.right() <= panel.left(),
            "collapsed {collapsed}: {notices:?} covers {panel:?}"
        );
    }
}

#[gpui::test]
fn harness_updates_stay_actionable_over_settings_and_connections_without_rechecking(
    cx: &mut TestAppContext,
) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let root = tempfile::tempdir().expect("isolated settings notices");
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        Workspace::new(
            Some(fixture.machine.clone()),
            DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    minicode_launch::testing::wait_for(cx, &Find::Id("update-all-harnesses".into()), None, WAIT);
    for (page, dialog) in [
        ("general", None),
        ("appearance", None),
        ("machines", Some("confirm-restart")),
        ("machines", Some("pair-address")),
    ] {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_settings_page(page, window, cx);
            if let Some(dialog) = dialog {
                workspace
                    .settings_view
                    .as_ref()
                    .expect("settings open")
                    .update(cx, |view, cx| {
                        view.capture_connections(dialog, cx);
                    });
            }
        });
        minicode_launch::testing::render_frame(cx);
        cx.read(|cx| {
            let controls = minicode_ui::locator::located(cx);
            for id in [
                "update-all-harnesses",
                "update-harness-claude",
                "update-harness-codex",
                "update-harness-opencode",
                "update-harness-pi",
            ] {
                assert!(
                    minicode_ui::locator::find(controls, &Find::Id(id.into()), None).is_some(),
                    "{id} stays over {page} {dialog:?}"
                );
            }
            assert!(
                minicode_ui::locator::find(
                    controls,
                    &Find::Label("Dismiss harness updates".into()),
                    None
                )
                .is_some()
            );
        });
    }
    let dismiss = cx.read(|cx| {
        minicode_ui::locator::find(
            minicode_ui::locator::located(cx),
            &Find::Label("Dismiss harness updates".into()),
            None,
        )
        .expect("shared notice dismissal")
        .bounds
    });
    cx.simulate_click(dismiss.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.settings_view = None;
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
        cx.notify();
    });
    cx.run_until_parked();
    assert!(
        cx.read(|cx| minicode_ui::locator::find(
            minicode_ui::locator::located(cx),
            &Find::Label("Dismiss harness updates".into()),
            None,
        )
        .is_none()),
        "dismissal survives leaving Settings"
    );
    assert_eq!(
        fixture.calls("providers.update.check").len(),
        1,
        "settings reuse the window's launch check"
    );
}

#[gpui::test]
fn a_session_that_asks_while_unopened_shows_its_question_card(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("mock client runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.cx
        .update(|_, cx| minicode_ui::locator::start_locating(cx));
    let unopened = flow.until("an unopened session needs input", |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.needs_input && !workspace.views.contains_key(&row.id))
            .map(|row| row.id.clone())
    });
    let opened = flow.first_idle();
    flow.open(&opened);
    flow.send("Make the focused change");
    let approval = flow.approval();
    let other = flow.first_idle();
    flow.open(&other);
    let allow = format!("approve-{opened}:approval:{}-Allow", approval.request_id.0);
    minicode_launch::testing::wait_for(flow.cx, &Find::Id(allow.clone()), None, WAIT);
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, _| !workspace
            .views
            .contains_key(&unopened)),
        "the candidate remains unopened"
    );
    wait_for_question_card(&mut flow, &unopened);
}

#[gpui::test]
fn opening_settings_preserves_the_focused_conversations_approval_scope(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("mock client runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let settings_root = flow.data.path().to_owned();
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(&settings_root, cx));
    flow.cx
        .update(|_, cx| minicode_ui::locator::start_locating(cx));
    flow.open("session-rich");
    flow.until(
        "the focused conversation has its question",
        |workspace, cx| {
            live_value(workspace, cx)?
                .session
                .pending_question
                .as_ref()
                .map(|_| ())
        },
    );
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_settings_page("general", window, cx)
    });
    minicode_launch::testing::wait_for(flow.cx, &Find::Id("sounds".into()), None, WAIT);
    flow.cx.update(|window, cx| {
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
        window.simulate_next_frame(cx);
    });
    flow.cx.run_until_parked();
    flow.cx.read(|cx| {
        assert!(
            !minicode_ui::locator::located(cx).iter().any(|row| row
                .id
                .as_ref()
                .is_some_and(|id| id.starts_with("open-question-session-rich:"))),
            "Settings does not change which conversation owns pane focus"
        );
    });
}

#[gpui::test]
fn terminal_focus_keeps_the_selected_conversations_approval_toast_visible_in_settings(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("mock client runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let settings_root = flow.data.path().to_owned();
    flow.cx.update(|_, cx| {
        crate::settings::runtime::init(&settings_root, cx);
        minicode_ui::locator::start_locating(cx);
    });
    flow.cx.update(|window, _| window.activate_window());
    flow.cx.run_until_parked();
    flow.open("session-rich");
    flow.until(
        "the selected conversation has its question",
        |workspace, cx| {
            live_value(workspace, cx)?
                .session
                .pending_question
                .as_ref()
                .map(|_| ())
        },
    );
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_terminal(None, window, cx);
    });
    flow.until("the terminal has its own pane", |workspace, cx| {
        let terminals = workspace.terminals().read(cx);
        let dock = terminals.dock()?;
        terminals.pane(&dock.pane.active_file_id).cloned()
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_settings_page("general", window, cx);
    });
    flow.until(
        "the terminal leaves the selected question actionable",
        |_, cx| {
            minicode_ui::locator::located(cx)
                .iter()
                .any(|row| {
                    row.id
                        .as_ref()
                        .is_some_and(|id| id.starts_with("open-question-session-rich:"))
                })
                .then_some(())
        },
    );
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.settings_view = None;
        cx.notify();
    });
    flow.cx.update(|window, cx| {
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
        window.simulate_next_frame(cx);
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let composer = workspace
            .open
            .as_ref()
            .expect("selected conversation")
            .read(cx)
            .composer()
            .clone();
        window.focus(&composer.focus_handle(cx), cx);
    });
    flow.cx.update(|window, cx| {
        window.simulate_next_frame(cx);
    });
    flow.cx.run_until_parked();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_settings_page("general", window, cx);
    });
    flow.cx.update(|window, cx| {
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
        window.simulate_next_frame(cx);
    });
    flow.cx.run_until_parked();
    flow.cx.read(|cx| {
        assert!(
            !minicode_ui::locator::located(cx).iter().any(|row| row
                .id
                .as_ref()
                .is_some_and(|id| id.starts_with("open-question-session-rich:"))),
            "returning keyboard focus to the conversation hides its approval toast"
        );
    });
}

#[gpui::test]
fn an_out_of_sight_approval_uses_the_window_notice_and_delivers_the_original_request(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("mock client runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.cx
        .update(|_, cx| minicode_ui::locator::start_locating(cx));
    let session = flow.first_idle();
    flow.open(&session);
    flow.send("Make the focused change");
    let approval = flow.approval();
    let other = flow.first_idle();
    assert_ne!(other, session);
    flow.open(&other);
    let button_id = format!("approve-{session}:approval:{}-Allow", approval.request_id.0);
    let bounds = minicode_launch::testing::wait_for(
        flow.cx,
        &Find::Id(button_id.clone()),
        Some(Target::Press),
        WAIT,
    )
    .bounds;
    flow.cx
        .simulate_click(bounds.center(), gpui::Modifiers::none());
    let sent = flow.sent.clone();
    flow.until("the toast sends the pending request", |_, _| {
        sent.frames
            .lock()
            .expect("mock frames")
            .iter()
            .any(|frame| {
                let Ok(frame) = serde_json::from_str::<serde_json::Value>(frame) else {
                    return false;
                };
                frame["method"] == "sessions.approve"
                    && frame["params"]["requestId"] == approval.request_id.0
                    && frame["params"]["decision"] == "allow"
            })
            .then_some(())
    });
    flow.until(
        "the original conversation no longer needs input",
        |workspace, _| {
            workspace
                .sessions
                .rows()
                .find(|row| row.id == session)
                .filter(|row| !row.needs_input)
                .map(|_| ())
        },
    );
}

#[gpui::test]
fn a_restored_background_tab_that_needs_input_shows_its_question_toast(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("mock client runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source.clone());
    let (asking, other) = flow.until(
        "a question and an idle session in another project",
        |workspace, _| {
            if !workspace.sessions.is_loaded() {
                return None;
            }
            let rows = workspace.sessions.rows().collect::<Vec<_>>();
            let asking = rows.iter().find(|row| row.needs_input && !row.archived)?;
            let other = rows.iter().find(|row| {
                row.status == SessionStatus::Idle
                    && !row.needs_input
                    && !row.archived
                    && row.cwd != asking.cwd
            })?;
            Some((asking.id.clone(), other.id.clone()))
        },
    );
    flow.open(&asking);
    flow.open_beside(&other);
    flow.until("both conversations are saved as tabs", |workspace, _| {
        let saved =
            super::super::snapshot::parse(workspace.settings.get(super::super::snapshot::KEY)?)?;
        (saved.tabs.iter().any(|tab| tab.content_id == asking)
            && saved.tabs.iter().any(|tab| tab.content_id == other))
        .then_some(())
    });
    flow.cx.update(|window, _| window.remove_window());
    flow.cx.run_until_parked();
    let Flow { data, .. } = flow;
    let mut flow = start_in(cx, runtime.handle().clone(), source, data);
    flow.cx
        .update(|_, cx| minicode_ui::locator::start_locating(cx));
    flow.until(
        "the restart restores the background tab unmounted",
        |workspace, _| {
            (workspace.sessions.is_loaded()
                && workspace.restore == crate::workspace::Restore::Applied
                && workspace.decks.active_session() == Some(other.as_str())
                && workspace
                    .decks
                    .tabs()
                    .iter()
                    .any(|tab| tab.content_id == asking)
                && !workspace.views.contains_key(&asking))
            .then_some(())
        },
    );
    wait_for_question_card(&mut flow, &asking);
}

fn wait_for_question_card(flow: &mut Flow<'_>, asking: &str) {
    let question = format!("open-question-{asking}:question:");
    let started = std::time::Instant::now();
    loop {
        flow.cx.update(|window, cx| {
            minicode_ui::locator::begin_frame(cx);
            window.refresh();
            window.simulate_next_frame(cx);
        });
        flow.cx.run_until_parked();
        let drawn = flow.cx.read(|cx| {
            minicode_ui::locator::located(cx)
                .iter()
                .any(|row| row.id.as_ref().is_some_and(|id| id.starts_with(&question)))
        });
        if drawn {
            return;
        }
        assert!(started.elapsed() < WAIT, "{question} is drawn");
    }
}

#[gpui::test]
fn an_async_ask_in_a_background_session_shows_its_toast_and_opens_the_session(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{
        SessionAttention, SessionAttentionKind, SessionsListEvent,
    };
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let data = cx.update(|cx| {
        minicode_app_core::machine_settings::Data::shared(fixture.machine.clone(), cx)
    });
    cx.update(minicode_ui::locator::start_locating);
    let root = tempfile::tempdir().expect("isolated async ask workspace");
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        Workspace::new(
            Some(fixture.machine.clone()),
            DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    crate::settings::flow_tests::until(cx, "workspace sessions and settings loaded", |cx| {
        workspace.read(cx).sessions.is_loaded() && data.read(cx).loaded
    });
    let mut row = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| !row.archived && !row.needs_input)
            .expect("background session")
            .clone()
    });
    row.id = "synthetic-async-ask".into();
    row.title = "Fix App Templates".into();
    let id = row.id.clone();
    row.open_ask = Some(SessionAttention {
        kind: SessionAttentionKind::Question,
        title: "Keep the CSV export?".into(),
    });
    workspace.update(cx, |workspace, cx| {
        workspace
            .sessions
            .apply_event(
                &row.project_id,
                SessionsListEvent::Upsert {
                    session: Box::new(row.clone()),
                },
            )
            .expect("upsert async ask");
        workspace.refresh_rail(cx);
    });
    minicode_launch::testing::render_frame(cx);
    let expected_prefix = format!("open-async-ask-{id}:async-question:");
    let button = cx.read(|cx| {
        minicode_ui::locator::located(cx)
            .iter()
            .find(|control| {
                control
                    .id
                    .as_ref()
                    .is_some_and(|control_id| control_id.starts_with(&expected_prefix))
            })
            .cloned()
    });
    let button = button.expect("async ask toast should be drawn for background session");
    cx.simulate_click(button.bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace
            .decks
            .active_session()
            .map(str::to_owned)),
        Some(id.clone())
    );
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.read(
            |cx| minicode_ui::locator::located(cx).iter().all(|control| {
                !control
                    .id
                    .as_ref()
                    .is_some_and(|control_id| control_id.starts_with(&expected_prefix))
            })
        ),
        "opening and focusing the session hides its async ask toast"
    );
    let other = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|other| other.id != id && !other.archived)
            .expect("second session")
            .id
            .clone()
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_id(&other, window, cx);
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.read(
            |cx| minicode_ui::locator::located(cx).iter().any(|control| {
                control
                    .id
                    .as_ref()
                    .is_some_and(|control_id| control_id.starts_with(&expected_prefix))
            })
        ),
        "switching to another session reveals the unresolved async ask toast again"
    );
    row.open_ask = None;
    let project_id = row.project_id.clone();
    workspace.update(cx, |workspace, cx| {
        workspace
            .sessions
            .apply_event(
                &project_id,
                SessionsListEvent::Upsert {
                    session: Box::new(row),
                },
            )
            .expect("resolve async ask");
        workspace.refresh_rail(cx);
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.read(
            |cx| minicode_ui::locator::located(cx).iter().all(|control| {
                !control
                    .id
                    .as_ref()
                    .is_some_and(|control_id| control_id.starts_with(&expected_prefix))
            })
        ),
        "clearing openAsk removes the async ask toast"
    );
}

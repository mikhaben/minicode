use super::journeys::{SAVED, demo_flow, until_drawn};
use super::journeys_deck::{frames, requests};
use super::*;
use minicode_app_core::testing::controls::press;
use minicode_connection::minicode_protocol::jobs::{Job, JobOutcome, JobStatus, JobsActiveState};
use serde_json::{Value, json};

fn install_shell(flow: &mut Flow<'_>) {
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(flow.data.path(), cx));
    let workspace = flow.workspace.clone();
    flow.cx.update(move |window, cx| {
        let machine = workspace.read(cx).machine.clone();
        window.replace_root(cx, move |_, cx| {
            crate::offline::Shell::new(machine, workspace, cx)
        });
        window.activate_window();
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.attach_window(window, cx)
    });
}

#[gpui::test]
fn spotlight_notes_open_the_exact_editor_from_all_and_notes(cx: &mut TestAppContext) {
    use minicode_app_core::testing::controls::click_role;
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    install_shell(&mut flow);
    flow.open(SAVED);
    flow.cx
        .simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
    flow.cx.simulate_a11y_activation();
    press(flow.cx, "rail-search");
    until_drawn(&mut flow, "palette-scope-notes");
    until_drawn(&mut flow, "palette-scope-jobs");
    assert!(flow.cx.debug_bounds("palette-toggle-archived").is_some());
    flow.cx.simulate_input("Clients render its protocol");
    wait_for_spotlight_result(&mut flow, "Desktop architecture");
    click_role(flow.cx, "ListBoxOption", "Desktop architecture");
    wait_for_note_title(&mut flow, "Desktop architecture");

    flow.cx.simulate_keystrokes("cmd-k");
    press(flow.cx, "palette-scope-notes");
    flow.cx.simulate_input("review-checklist");
    wait_for_spotlight_result(&mut flow, "Review checklist");
    flow.cx.simulate_keystrokes("enter");
    wait_for_note_title(&mut flow, "Review checklist");

    let titlebar = flow
        .cx
        .debug_bounds("notes-sidebar-titlebar")
        .expect("sidebar titlebar");
    let detail = flow.cx.debug_bounds("note-detail").expect("note editor");
    assert_eq!(detail.top(), titlebar.top());
    assert!(detail.left() >= titlebar.right());
}

fn wait_for_spotlight_result(flow: &mut Flow, title: &str) {
    flow.until_flow(title, |flow| {
        minicode_launch::testing::render_frame(flow.cx);
        flow.cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)?
                .controls()
                .iter()
                .any(|control| control.role == "ListBoxOption" && control.name == title)
                .then_some(())
        })
    });
}

fn wait_for_note_title(flow: &mut Flow, title: &str) {
    flow.until_flow(title, |flow| {
        minicode_launch::testing::render_frame(flow.cx);
        flow.cx.update(|window, _| {
            let tree: Value = serde_json::from_str(&window.debug_a11y_tree_json()?).ok()?;
            tree["nodes"]
                .as_object()?
                .values()
                .any(|node| node["aria"]["label"] == "Note title" && node["aria"]["value"] == title)
                .then_some(())
        })
    });
    assert!(flow.cx.debug_bounds("minicode-palette-search").is_none());
}

#[gpui::test]
fn spotlight_jobs_reach_history_and_keep_the_exact_pick_when_jobs_load(cx: &mut TestAppContext) {
    use minicode_app_client::rules::labels::{session_display_title, session_id_line};
    use minicode_app_core::testing::controls::click_role;
    const LOCAL_NAME: &str = "Synthetic Studio";
    let (mut flow, server, runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    install_shell(&mut flow);
    let remote = crate::scope::Scope {
        env: Some("mock-remote".into()),
    }
    .id(SAVED);
    flow.open_beside(&remote);
    let (remote_tab, initial_tabs, remote_title, source_title, source_clipboard) = flow.until(
        "both the remote tab and the local source session are available",
        |workspace, _| {
            let remote_tab = workspace.decks.session_tab(&remote)?;
            let remote_session = workspace.sessions.rows().find(|row| row.id == remote)?;
            let source = workspace.sessions.rows().find(|row| row.id == SAVED)?;
            assert!(workspace.decks.session_tab(SAVED).is_none());
            Some((
                remote_tab.id.clone(),
                workspace.decks.tabs().len(),
                session_display_title(&remote_session.title, &remote_session.harness).to_owned(),
                session_display_title(&source.title, &source.harness).to_owned(),
                session_id_line(
                    SAVED,
                    source.harness.as_str(),
                    source.provider_session_id.as_deref(),
                ),
            ))
        },
    );
    assert_ne!(remote_title, source_title);
    flow.workspace.update(flow.cx, |workspace, _| {
        workspace.local_name = Some(LOCAL_NAME.into());
    });
    flow.cx.simulate_keystrokes("cmd-k");
    press(flow.cx, "palette-scope-jobs");
    let sent = flow.sent.clone();
    flow.until("local Jobs list and snapshot are requested", |_, _| {
        let history = requests(&sent, "jobs.list");
        let active = frames(&sent)
            .into_iter()
            .find(|frame| frame["topic"] == "jobs.active")?;
        let list = history.first()?;
        assert!(list["env"].is_null() && active["env"].is_null());
        assert!(
            list["params"]["limit"].is_null(),
            "a busy queue must not crowd older jobs out of Spotlight"
        );
        assert_eq!(list["params"]["includeEnded"], true);
        Some(())
    });
    let palette = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .overlays
            .read(cx)
            .top()
            .and_then(|view| view.clone().downcast::<crate::palette::PaletteView>().ok())
            .expect("Spotlight")
    });
    let model = palette.read_with(flow.cx, |palette, _| palette.model().clone());
    let mut active = job_fixture(
        "active-build",
        "Compile the test targets",
        "running",
        "origin",
    );
    active.machine_id = Some("mock-remote".into());
    active.machine_name = Some("Gateway server".into());
    active.session_id = Some("missing-build-session".into());
    let mut recent = job_fixture("historical-check", "Check the output", "ended", "local");
    recent.cwd = "/synthetic/older-runner".into();
    recent.session_id = Some(SAVED.into());
    let snapshot: JobsActiveState = serde_json::from_value(json!({
        "slots": 2, "paused": false, "running": [active], "queued": [], "recent": [],
        "otherAppsRunning": 0, "otherAppsQueued": 0, "updateReserved": false,
        "acceptRemote": true, "acceptSimulators": false
    }))
    .expect("synthetic Jobs snapshot");
    let source_query = format!("{LOCAL_NAME} {source_title}");
    model.update(flow.cx, |model, cx| {
        let mut outdated = snapshot.running[0].clone();
        outdated.status = JobStatus::Ended;
        outdated.ended_at = Some(outdated.updated_at);
        outdated.outcome = Some(JobOutcome::Exited { code: 0 });
        model.set_test_jobs(snapshot.clone(), vec![outdated, recent.clone()], cx);
        use crate::palette::Picked;
        use minicode_app_client::rules::app_search::SearchScope;
        let in_all = model
            .search_rows("test targets", SearchScope::All)
            .expect("All results");
        assert!(
            in_all
                .iter()
                .any(|row| row.target == Picked::Job("active-build".into()))
        );
        let in_jobs = model
            .search_rows("test targets", SearchScope::Jobs)
            .expect("Jobs results");
        assert_eq!(in_jobs.len(), 1);
        assert_eq!(in_jobs[0].target, Picked::Job("active-build".into()));
        assert_eq!(in_jobs[0].detail, "Gateway server · Running");
        let history = model
            .search_rows("older-runner", SearchScope::Jobs)
            .expect("Jobs results");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].target, Picked::Job("historical-check".into()));
        let by_names = model
            .search_rows(&source_query, SearchScope::Jobs)
            .expect("Jobs by name");
        assert_eq!(by_names.len(), 1);
        assert_eq!(by_names[0].target, Picked::Job("historical-check".into()));
        assert!(by_names[0].detail.starts_with(LOCAL_NAME));
        assert!(by_names[0].detail.ends_with(&source_title));
        assert!(
            model
                .search_rows(&remote_title, SearchScope::Jobs)
                .expect("Jobs search by remote session title")
                .is_empty()
        );
        let by_missing_session = model
            .search_rows("missing-build-session", SearchScope::Jobs)
            .expect("Jobs search by unresolved session ID");
        assert_eq!(by_missing_session.len(), 1);
        assert_eq!(
            by_missing_session[0].target,
            Picked::Job("active-build".into())
        );
    });
    flow.cx.simulate_input(&source_query);
    wait_for_spotlight_result(&mut flow, "Check the output");

    let faults = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    faults.send(json!({"action":"hold","topic":"jobs.active"}));
    flow.cx.simulate_keystrokes("enter");
    flow.until(
        "the exact historical job's details are requested",
        |workspace, _| {
            let list = requests(&sent, "jobs.get");
            let selected = list.first()?;
            assert_eq!(selected["params"]["jobId"], "historical-check");
            assert!(selected["env"].is_null());
            workspace.jobs_view()
        },
    )
    .update(flow.cx, |jobs, cx| {
        let mut delayed = snapshot;
        delayed.recent.push(recent);
        jobs.apply_active_state(delayed, cx);
        cx.notify();
    });
    until_drawn(&mut flow, "jobs-detail-status");
    until_drawn(&mut flow, "source-session");
    assert!(flow.cx.debug_bounds("jobs-detail-stop").is_none());
    assert!(flow.cx.debug_bounds("minicode-palette-search").is_none());

    flow.cx.write_to_clipboard(gpui::ClipboardItem::new_string(
        "test clipboard before copying".into(),
    ));
    press(flow.cx, "jobs-copy-session-id");
    assert_eq!(
        flow.cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some(source_clipboard.as_str())
    );
    click_role(
        flow.cx,
        "Button",
        &format!("Open {source_title} in its own tab"),
    );
    flow.until(
        "the historical job opens its local source and dismisses Jobs",
        |workspace, cx| {
            let opened = workspace.open.as_ref()?.read(cx);
            (workspace.jobs_view().is_none()
                && workspace.decks.active_session() == Some(SAVED)
                && opened.row_id() == SAVED
                && opened.live().value().is_some())
            .then_some(())
        },
    );
    flow.workspace.read_with(flow.cx, |workspace, _| {
        let source_tab = workspace
            .decks
            .session_tab(SAVED)
            .expect("a tab for the local source");
        let original_remote = workspace
            .decks
            .session_tab(&remote)
            .expect("remote tab is still open");
        assert_eq!(original_remote.id, remote_tab);
        assert_ne!(source_tab.id, original_remote.id);
        assert_eq!(workspace.decks.tabs().len(), initial_tabs + 1);
    });
    faults.send(json!({"action":"release","topic":"jobs.active"}));
}

fn job_fixture(id: &str, title: &str, status: &str, role: &str) -> Job {
    let mut job: Job = serde_json::from_value(json!({
        "id": id, "seq": 1, "role": role, "app": "minicode", "title": title, "status": status,
        "cwd": "/synthetic/worker", "createdAt": 1, "queuedAt": 1, "startedAt": 2, "updatedAt": 3
    }))
    .expect("synthetic job");
    if job.status == JobStatus::Ended {
        job.ended_at = Some(job.updated_at);
        job.outcome = Some(JobOutcome::Exited { code: 0 });
    }
    job
}

#[gpui::test]
fn spotlight_omits_notes_when_the_notes_preference_is_off(cx: &mut TestAppContext) {
    use crate::settings::remaining::local::Local;
    let (mut flow, _server, _runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    install_shell(&mut flow);
    flow.open(SAVED);
    flow.cx.update(|_, cx| {
        let mut local = cx.global::<Local>().clone();
        local.notes = false;
        cx.set_global(local);
    });
    flow.cx.simulate_keystrokes("cmd-k");
    until_drawn(&mut flow, "palette-scope-jobs");
    assert!(flow.cx.debug_bounds("palette-scope-notes").is_none());
}

#[gpui::test]
fn opening_a_conversation_from_search_does_not_reenter_the_workspace(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = super::journeys::demo_flow(cx, "demo") else {
        return;
    };
    install_shell(&mut flow);
    flow.open("session-rich");
    let query = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id == "session-6")
            .expect("the fixture's other conversation")
            .title
            .clone()
    });
    flow.cx.simulate_keystrokes("cmd-k");
    flow.cx.run_until_parked();
    flow.cx.simulate_input(&query);
    super::journeys::until_drawn(&mut flow, "minicode-palette-row-0");
    flow.cx.simulate_keystrokes("enter");
    flow.until("the search pick opens its conversation", |workspace, cx| {
        live_value(workspace, cx)
            .filter(|value| value.session.id == "session-6")
            .map(|_| ())
    });
    assert!(flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.overlays.read(cx).top().is_none()
    }));
}

#[gpui::test]
fn search_can_open_an_older_parent_with_agents(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = super::journeys::demo_flow(cx, "agents") else {
        return;
    };
    install_shell(&mut flow);
    flow.open("session-rich");
    flow.cx
        .update(|_, cx| minicode_ui::locator::start_locating(cx));
    flow.cx.simulate_keystrokes("cmd-k");
    flow.cx.run_until_parked();
    flow.cx.update(|window, cx| {
        use minicode_ui::locator::{self, Find, Target};
        let frame = locator::fresh_frame(window, cx);
        let field = locator::find(
            &frame,
            &Find::Id("minicode-palette-search".into()),
            Some(Target::Field),
        )
        .expect("the global search field needs an unambiguous replay ID");
        assert!(
            !frame
                .iter()
                .any(|entry| entry.label == "Search conversations"),
            "the session list has no search field of its own"
        );
        locator::press(field, window, cx);
    });
    flow.cx.run_until_parked();
    flow.cx.update(|window, cx| {
        minicode_ui::locator::type_text("Harden token refresh", window, cx)
            .expect("type into global search")
    });
    super::journeys::until_drawn(&mut flow, "minicode-palette-row-0");
    flow.cx.simulate_keystrokes("enter");
    flow.until("search opens the parent conversation", |workspace, cx| {
        live_value(workspace, cx)
            .filter(|value| value.session.id == "agent-parent")
            .map(|_| ())
    });
}

#[gpui::test]
fn staged_search_releases_the_workspace_before_dispatching_its_first_key(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = super::journeys::demo_flow(cx, "demo") else {
        return;
    };
    install_shell(&mut flow);
    flow.open("session-rich");
    let finished = std::rc::Rc::new(std::cell::Cell::new(false));
    let done = finished.clone();
    let out = flow.data.path().join("unused-staged-search.png");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.when_staged(move |_, _| done.set(true));
        workspace.capture = Some(minicode_launch::Screenshot {
            state: "minicode-overlay-go-to-file".into(),
            out,
            actions: vec![minicode_launch::parity::Action::Key(
                gpui::Keystroke::parse("cmd-k").expect("search shortcut"),
            )],
        });
        workspace.capture_when_ready(window, cx);
    });
    let started = Instant::now();
    while !finished.get() {
        flow.cx.executor().advance_clock(Duration::from_millis(100));
        flow.cx.run_until_parked();
        assert!(
            started.elapsed() < WAIT,
            "the staged search key is dispatched"
        );
    }
    flow.cx.simulate_input("Review minicode");
    super::journeys::until_drawn(&mut flow, "minicode-palette-row-0");
    flow.cx.simulate_keystrokes("enter");
    flow.until(
        "staged search opens another conversation",
        |workspace, cx| {
            live_value(workspace, cx)
                .filter(|value| value.session.id != "session-rich")
                .map(|_| ())
        },
    );
}

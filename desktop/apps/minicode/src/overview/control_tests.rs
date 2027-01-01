use super::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::view::control_tests::{click, press_debug};
use gpui::{AppContext, TestAppContext, size};

#[gpui::test]
fn overview_visible_tabs_objective_action_and_close_act_on_the_shown_session(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::with_scenario(cx, "agents");
    let composer =
        cx.new(|cx| crate::composer::Composer::new(None, false, fixture.machine.clone(), cx));
    let view = cx.new(|cx| {
        SessionView::new(
            crate::drafts::DraftKey {
                environment_id: "local".into(),
                session_id: "session-rich".into(),
            },
            "session-rich".into(),
            composer,
            fixture.machine.clone(),
            Rc::new(crate::listing::Clock::system()),
            cx,
        )
    });
    until(cx, "overview session loaded", |cx| {
        view.read(cx).live().value().is_some()
    });
    let (overview, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut overview = SessionOverview::new(cx);
        overview.show(Some(view.clone()), None, Some(("tab", false)), cx);
        overview.set_open(true, cx);
        overview
    });
    cx.simulate_resize(size(px(440.), px(900.)));
    cx.simulate_a11y_activation();
    let tabs = view.read_with(cx, |view, cx| SessionOverview::counts(view, cx).tabs());
    assert!(tabs.contains(&Section::Objectives));
    assert!(tabs.contains(&Section::Agents));
    for tab in tabs {
        match tab {
            Section::Objectives => press_debug(cx, "overview-tab-objectives"),
            Section::Automations => press_debug(cx, "overview-tab-automations"),
            Section::Agents => press_debug(cx, "overview-tab-agents"),
            Section::Jobs => press_debug(cx, "overview-tab-jobs"),
            Section::Changes => press_debug(cx, "overview-tab-changes"),
        }
        assert_eq!(overview.read_with(cx, |overview, _| overview.selected), tab);
    }
    press_debug(cx, "overview-tab-objectives");
    click(cx, "New objective");
    assert!(overview.read_with(cx, |overview, cx| overview.editor_field(cx).is_some()));
    click(cx, "Cancel");
    assert!(overview.read_with(cx, |overview, cx| overview.editor_field(cx).is_none()));
    press_debug(cx, "overview-close");
    assert!(!overview.read_with(cx, |overview, _| overview.is_open()));
}

fn focused_name(cx: &mut gpui::VisualTestContext) -> Option<String> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
        .and_then(|tree| tree.focused())
        .map(|control| control.name)
}

fn tab_to(cx: &mut gpui::VisualTestContext, name: &str) {
    let mut passed = Vec::new();
    for _ in 0..40 {
        cx.update(|window, cx| window.focus_next(cx));
        let now = focused_name(cx);
        if now.as_deref() == Some(name) {
            return;
        }
        passed.push(now);
    }
    panic!("Tab never reaches {name:?}; it passed {passed:?}");
}

fn press_key(cx: &mut gpui::VisualTestContext, key: &str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse(key).expect("a key"),
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_keyboard_reaches_and_selects_the_overview_tabs(cx: &mut TestAppContext) {
    let fixture = Fixture::with_scenario(cx, "agents");
    let composer =
        cx.new(|cx| crate::composer::Composer::new(None, false, fixture.machine.clone(), cx));
    let view = cx.new(|cx| {
        SessionView::new(
            crate::drafts::DraftKey {
                environment_id: "local".into(),
                session_id: "session-rich".into(),
            },
            "session-rich".into(),
            composer,
            fixture.machine.clone(),
            Rc::new(crate::listing::Clock::system()),
            cx,
        )
    });
    until(cx, "overview session loaded", |cx| {
        view.read(cx).live().value().is_some()
    });
    let (overview, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut overview = SessionOverview::new(cx);
        overview.show(Some(view.clone()), None, Some(("tab", false)), cx);
        overview.set_open(true, cx);
        overview
    });
    cx.simulate_resize(size(px(440.), px(900.)));
    cx.simulate_a11y_activation();
    tab_to(cx, Section::Agents.label());
    press_key(cx, "enter");
    assert_eq!(
        overview.read_with(cx, |overview, _| overview.selected),
        Section::Agents
    );
    tab_to(cx, Section::Objectives.label());
    press_key(cx, "space");
    assert_eq!(
        overview.read_with(cx, |overview, _| overview.selected),
        Section::Objectives
    );
    tab_to(cx, EDIT_OBJECTIVE);
    press_key(cx, "enter");
    assert!(
        overview.read_with(cx, |overview, cx| overview.editor_field(cx).is_some()),
        "a focused objective's Edit is reachable and opens the editor"
    );
}

fn seed_orbit_agents(view: &mut SessionView, cx: &mut Context<SessionView>) {
    use crate::session_view::AgentListing;
    use serde_json::json;
    let host = serde_json::from_value(json!({
        "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
        "createdAt": 0, "updatedAt": 1,
        "session": {
            "id": "orbit", "harness": "claude", "model": "", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Orbit", "cwd": "/synthetic",
            "blocks": []
        }
    }))
    .expect("synthetic Orbit session");
    view.seed(host, cx);
    let ids = ["running-a", "finished-a", "running-b", "finished-b"];
    view.set_agent_listing(
        AgentListing {
            paths: HashMap::from([("p".to_owned(), "/synthetic".to_owned())]),
            ..AgentListing::default()
        },
        cx,
    );
    let watched = ids
        .iter()
        .enumerate()
        .map(|(index, id)| {
            let ended = id.starts_with("finished");
            json!({
                "sessionId": id, "relation": "child", "reports": true,
                "row": {
                    "projectId": "p", "title": id, "harness": "claude",
                    "status": if ended { "idle" } else { "running" }, "needsInput": false,
                    "createdAt": index + 1, "parentSessionId": "orbit",
                    "latestTurn": { "runId": id, "state": if ended { "settled" } else { "running" },
                        "startedAt": 1000, "endedAt": if ended { Some(66000) } else { None } }
                }
            })
        })
        .collect::<Vec<_>>();
    view.take_agent_feeds(
        Some(serde_json::from_value(json!(watched)).expect("watched agents")),
        None,
        cx,
    );
}

fn orbit_view(machine: crate::machine::Machine, cx: &mut App) -> Entity<SessionView> {
    let composer = cx.new(|cx| crate::composer::Composer::new(None, false, machine.clone(), cx));
    cx.new(|cx| {
        let mut view = SessionView::new(
            crate::drafts::DraftKey {
                environment_id: "synthetic".into(),
                session_id: "orbit".into(),
            },
            "orbit".into(),
            composer,
            machine,
            Rc::new(crate::listing::Clock::system()),
            cx,
        );
        seed_orbit_agents(&mut view, cx);
        view
    })
}

#[gpui::test]
fn orbit_agents_keep_finished_rows_at_the_end_of_minicode_without_activity(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let root = tempfile::tempdir().expect("isolated preferences");
    cx.update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        cx.set_reduce_motion(true);
        minicode_ui::locator::start_locating(cx);
    });
    let machines = cx.new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let view = cx.update(|cx| {
        orbit_view(
            crate::machine::Machine {
                machines,
                id: minicode_connection::machines::MachineId("synthetic".into()),
            },
            cx,
        )
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut overview = SessionOverview::new(cx);
        overview.show(Some(view.clone()), None, Some(("orbit", false)), cx);
        overview.selected = Section::Agents;
        overview.set_open(true, cx);
        overview
    });
    cx.simulate_resize(size(px(440.), px(700.)));
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("overview-agents-minicode").is_some());
    assert!(cx.debug_bounds("overview-agents-finished").is_none());
    let first_finished = cx
        .debug_bounds("overview-agent-finished-a")
        .expect("finished row")
        .top()
        .min(
            cx.debug_bounds("overview-agent-finished-b")
                .expect("finished row")
                .top(),
        );
    for (id, selector) in [
        ("running-a", "overview-agent-running-a"),
        ("running-b", "overview-agent-running-b"),
    ] {
        let row = cx.debug_bounds(selector).expect("live row");
        assert!(
            row.bottom() <= first_finished,
            "{id} stays before finished rows"
        );
        let orb = minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Id(format!("overview-agent-orb-{id}")),
            Some(minicode_ui::locator::Target::Surface),
        )
        .expect("rendered orb state");
        assert_eq!(orb.label.as_ref(), "Working");
        assert_eq!(orb.bounds.size.width, px(minicode_ui::orb::DEFAULT_SIZE));
    }
    for (id, selector, orb) in [
        (
            "finished-a",
            "overview-agent-finished-a",
            "overview-agent-orb-finished-a",
        ),
        (
            "finished-b",
            "overview-agent-finished-b",
            "overview-agent-orb-finished-b",
        ),
    ] {
        let row = cx.debug_bounds(selector).expect("finished row");
        assert!(row.top() >= first_finished, "{id} follows live agents");
        assert!(cx.debug_bounds(orb).is_none());
    }
    let controls = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("tree")
            .controls()
    });
    assert!(!controls.iter().any(|control| control.name == "Finished 2"));
    for control in &controls {
        assert!(
            !["Editing", "Thinking", "background commands"]
                .iter()
                .any(|word| control.name.contains(word)),
            "no live activity text: {control:?}"
        );
    }
    assert!(
        controls
            .iter()
            .any(|control| control.name == "finished-a 1m 5s")
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen Orbit Overview captures"]
fn capture_orbit_overview_agents() {
    use crate::session_view::scroll_perf_tests::bench;
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let root = tempfile::tempdir().expect("isolated preferences");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let machines = capture.app().new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let view = capture.app().update(|cx| {
        orbit_view(
            crate::machine::Machine {
                machines,
                id: minicode_connection::machines::MachineId("synthetic".into()),
            },
            cx,
        )
    });
    let window = capture
        .app()
        .open_window(size(px(440.), px(700.)), |_, cx| {
            cx.new(|cx| {
                let mut overview = SessionOverview::new(cx);
                let mut jobs = crate::jobs::capture_tests::populated_state();
                for job in jobs
                    .running
                    .iter_mut()
                    .chain(&mut jobs.queued)
                    .chain(&mut jobs.recent)
                {
                    job.session_id = Some("orbit".into());
                }
                jobs.running[0].session_id = Some("running-a".into());
                let held = view.read(cx).jobs().clone();
                held.update(cx, |held, cx| {
                    held.apply(
                        jobs,
                        minicode_connection::machines::MachineId("synthetic".into()),
                        cx,
                    )
                });
                overview.show(Some(view), None, Some(("orbit", false)), cx);
                overview.selected = Section::Agents;
                overview.set_open(true, cx);
                overview
            })
        })
        .expect("off-screen Overview");
    let out = std::env::var_os("ORBIT_CAPTURE_OUT").map(std::path::PathBuf::from);
    window
        .update(capture.app(), |_, _, cx| cx.notify())
        .expect("redraw details");
    bench::settle(&mut capture, window.into());
    let image = capture
        .app()
        .capture_screenshot(window.into())
        .expect("Overview image");
    if let Some(dir) = &out {
        std::fs::create_dir_all(dir).expect("capture folder");
        image
            .save(dir.join("orbit-overview-agents.png"))
            .expect("save capture");
    }
    window
        .update(capture.app(), |overview, _, cx| {
            overview.select(Section::Jobs, cx)
        })
        .expect("show jobs");
    bench::settle(&mut capture, window.into());
    let image = capture
        .app()
        .capture_screenshot(window.into())
        .expect("Jobs image");
    if let Some(dir) = &out {
        image
            .save(dir.join("orbit-overview-jobs.png"))
            .expect("save capture");
    }
}

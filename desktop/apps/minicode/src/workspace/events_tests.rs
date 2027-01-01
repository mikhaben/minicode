use super::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::view::control_tests::{click, press_debug};
use gpui::{TestAppContext, VisualTestContext};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::sessions::ProjectsList;

#[path = "project_selection_tests.rs"]
mod project_selection;

#[path = "chat_seed_tests.rs"]
mod chat_seed;

#[path = "contextual_start_tests.rs"]
mod contextual_start;

#[path = "worktree_navigation_tests.rs"]
mod worktree_navigation;

#[path = "inline_file_paths_tests.rs"]
mod inline_file_paths;

#[path = "clipboard_tests.rs"]
mod clipboard;

#[path = "collapsed_sessions_tests.rs"]
mod collapsed_sessions;

#[path = "toolbar_plugins_tests.rs"]
mod toolbar_plugins;

#[path = "nav_toggle_tests.rs"]
mod nav_toggle;

#[path = "tab_overview_tests.rs"]
mod tab_overview;

#[path = "turn_history_tests.rs"]
mod turn_history;

#[path = "rail_fill_tests.rs"]
mod rail_fill;

#[path = "rail_title_tests.rs"]
mod rail_title;

#[path = "focus_chat_tests.rs"]
mod focus_chat;

fn mounted(cx: &mut TestAppContext) -> (Fixture, Entity<SessionView>, &mut VisualTestContext) {
    let (fixture, cx) = windowed(cx);
    let workspace = fixture.workspace().clone();
    let row = cx.read(|cx| {
        workspace
            .read(cx)
            .sessions()
            .rows()
            .find(|row| row.id == "session-rich")
            .expect("row")
            .clone()
    });
    workspace.update_in(cx, |workspace, window, cx| workspace.open(&row, window, cx));
    let view = workspace.read_with(cx, |workspace, _| {
        workspace.open.clone().expect("open view")
    });
    until(cx, "the session loads", |cx| {
        view.read(cx).live().value().is_some()
    });
    cx.simulate_a11y_activation();
    (fixture, view, cx)
}

fn windowed(cx: &mut TestAppContext) -> (Fixture, &mut VisualTestContext) {
    let fixture = Fixture::new(cx);
    let workspace = fixture.workspace().clone();
    until(cx, "the session is listed", |cx| {
        workspace
            .read(cx)
            .sessions()
            .rows()
            .any(|row| row.id == "session-rich")
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        workspace.update(cx, |workspace, cx| {
            workspace.attach_window(window, cx);
        });
        crate::offline::Shell::new(None, workspace.clone(), cx)
    });
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    until(
        cx,
        "the workspace restores before opening the test conversation",
        |cx| workspace.read(cx).restore == Restore::Applied,
    );
    (fixture, cx)
}

#[derive(Clone, Copy)]
enum Drawn {
    Located(&'static str),
    Debug(&'static str),
}

fn painted_at(cx: &mut VisualTestContext, at: Drawn, fill: gpui::Hsla) -> Option<bool> {
    let located = cx.update(minicode_ui::locator::fresh_frame);
    let bounds = match at {
        Drawn::Located(id) => located
            .into_iter()
            .find(|entry| entry.id.as_deref() == Some(id))
            .map(|entry| entry.bounds),
        Drawn::Debug(selector) => cx.debug_bounds(selector),
    }?;
    Some(cx.update(|window, _| {
        let scale = window.scale_factor();
        window.painted_quads().iter().any(|quad| {
            let inset = minicode_ui::row_fill::ROW_FILL_INSET.as_f32();
            (quad.bounds.origin.x.0 / scale - bounds.origin.x.as_f32()).abs() < 0.5
                && (quad.bounds.origin.y.0 / scale - bounds.origin.y.as_f32() - inset).abs() < 0.5
                && quad.background.as_solid() == Some(fill)
        })
    }))
}

#[gpui::test]
fn the_rail_selects_only_what_the_main_view_shows(cx: &mut TestAppContext) {
    let (fixture, _view, cx) = mounted(cx);
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    let workspace = fixture.workspace().clone();
    let selected = cx.read(|cx| minicode_ui::theme(cx).fill_selected);
    let (id, row) = workspace.read_with(cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .find_map(|item| match &item.item {
                crate::rail::Item::Session(card) if !card.needs_approval && !card.draft => Some((
                    card.id.clone(),
                    Drawn::Debug(Box::leak(crate::rail::selector(&item.key).into_boxed_str())),
                )),
                _ => None,
            })
            .expect("a settled session row")
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_id(&id, window, cx)
    });
    assert_eq!(
        painted_at(cx, row, selected),
        Some(true),
        "the open session's row is selected"
    );
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_notes(window, cx);
        workspace
            .rail
            .state()
            .scroll_to(gpui::ListOffset::default());
    });
    assert!(workspace.read_with(cx, |workspace, _| !workspace.deck_shown()));
    assert_eq!(
        painted_at(cx, Drawn::Located("rail-notes"), selected),
        Some(true),
        "the Notes item is selected"
    );
    assert_eq!(
        painted_at(cx, row, selected),
        Some(false),
        "the session row is not selected while Notes are shown"
    );
    workspace.update_in(cx, |workspace, window, cx| workspace.rail_back(window, cx));
    assert!(workspace.read_with(cx, |workspace, _| workspace.deck_shown()));
    assert_eq!(painted_at(cx, row, selected), Some(true));
    assert_eq!(
        painted_at(cx, Drawn::Located("rail-notes"), selected),
        Some(false),
        "opening the session clears the Notes item"
    );
}

#[gpui::test]
fn collapsed_page_titles_clear_the_traffic_lights(cx: &mut TestAppContext) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let (fixture, cx) = windowed(cx);
    let workspace = fixture.workspace().clone();
    cx.update(|_, cx| {
        crate::settings::appearance::lay_out_sessions_in(
            crate::settings::appearance::SESSIONS_IN_EXPLORER,
            cx,
        )
    });
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    let pages: [(&str, OpenPage); 3] = [
        ("Notes", |workspace, window, cx| {
            workspace.open_notes(window, cx)
        }),
        ("Inbox", |workspace, window, cx| {
            workspace.open_inbox(window, cx)
        }),
        ("Automations", |workspace, window, cx| {
            workspace.open_automations(None, window, cx)
        }),
    ];
    for (page, open) in pages {
        workspace.update_in(cx, open);
        cx.run_until_parked();
        minicode_launch::testing::render_frame(cx);
        let title = cx
            .debug_bounds("page-title")
            .unwrap_or_else(|| panic!("the {page} title"));
        assert!(
            title.left() >= gpui::px(crate::nav::TRAFFIC_LIGHTS_WIDTH),
            "the {page} title starts at {:?}, under the traffic lights",
            title.left()
        );
    }
}

type OpenPage = fn(&mut Workspace, &mut Window, &mut Context<Workspace>);

#[gpui::test]
fn a_job_in_the_overview_opens_the_jobs_page_on_that_job(cx: &mut TestAppContext) {
    use crate::overview::Section;
    let (fixture, view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    let mut jobs = crate::jobs::capture_tests::populated_state();
    jobs.running[1].session_id = Some("session-rich".into());
    view.update(cx, |view, cx| {
        view.jobs()
            .clone()
            .update(cx, |held, cx| held.apply(jobs, MachineId::local(), cx))
    });
    workspace.update(cx, |workspace, cx| {
        workspace
            .overview
            .update(cx, |overview, cx| overview.show_section(Section::Jobs, cx))
    });
    cx.run_until_parked();
    press_debug(cx, "jobs-row-job-stop-local");
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(
            workspace.selected_job(cx).as_deref(),
            Some("job-stop-local")
        );
    });
}

#[gpui::test]
fn show_agents_opens_the_sessions_overview_on_its_agents(cx: &mut TestAppContext) {
    use crate::overview::Section;
    let (fixture, view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    workspace.update(cx, |workspace, cx| {
        workspace.overview.update(cx, |overview, cx| {
            overview.show_section(Section::Objectives, cx);
            overview.close(cx);
        })
    });
    cx.run_until_parked();
    view.update(cx, |_, cx| cx.emit(SessionEvent::ShowAgents));
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, cx| {
        let overview = workspace.overview.read(cx);
        assert!(overview.is_open(), "ShowAgents opens the Overview");
        assert_eq!(overview.selected(), Section::Agents);
        assert!(
            workspace
                .decks
                .active()
                .expect("the session's tab")
                .overview_open,
            "the session's tab keeps its Overview open"
        );
    });
}

#[gpui::test]
fn tab_and_enter_toggle_the_conversations_overview_trigger(cx: &mut TestAppContext) {
    let (fixture, _view, cx) = mounted(cx);
    click(cx, "Hide Terminal (⌘J)");
    fixture.workspace().update_in(cx, |workspace, window, cx| {
        window.focus(&workspace.focus, cx)
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("overview-toggle").is_some(),
        "the Overview trigger is drawn"
    );
    let mut reached = false;
    let mut passed = Vec::new();
    let stops = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("accessible frame")
            .tab_stop_count()
    });
    for _ in 0..=stops {
        cx.simulate_keystrokes("tab");
        minicode_launch::testing::render_frame(cx);
        let focused = cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .and_then(|tree| tree.focused())
            .map(|control| control.name);
        if focused.as_deref() == Some(crate::overview::SHOW_OVERVIEW) {
            reached = true;
            break;
        }
        if passed.last() != Some(&focused) {
            passed.push(focused);
        }
    }
    assert!(
        reached,
        "Tab reaches the Overview trigger through Shell: {passed:?}"
    );
    let enter = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").expect("key"),
        });
        minicode_launch::testing::render_frame(cx);
    };
    enter(cx);
    assert!(
        cx.debug_bounds("session-overview").is_some(),
        "Enter opens Overview"
    );
    enter(cx);
    assert!(
        cx.debug_bounds("session-overview").is_none(),
        "Enter closes Overview"
    );
}

#[gpui::test]
fn the_empty_live_sessions_project_picker_uses_workspace_project_selection(
    cx: &mut TestAppContext,
) {
    let (fixture, view, cx) = mounted(cx);
    crate::workspace::narrow::tests::explorer_window(cx);
    let cwd = view.read_with(cx, |view, cx| {
        let cwd = view.live().value().expect("session").session.cwd.clone();
        assert!(!view.composer().read(cx).is_busy());
        cwd
    });
    let projects = fixture.faults().call::<ProjectsList>(Default::default());
    let target = projects
        .into_iter()
        .find(|project| project.cwd != cwd && !project.archived && !project.unlisted)
        .expect("another project");
    view.update(cx, |view, cx| {
        let mut host = view.live().value().expect("session").clone();
        host.session.blocks.clear();
        view.seed(host, cx);
    });
    press_debug(cx, "project-picker");
    click(
        cx,
        &crate::project_picker::PickerProject::of_host(&target).label,
    );
    until(
        cx,
        "the selected project becomes the workspace draft",
        |cx| {
            fixture
                .workspace()
                .read(cx)
                .new_session_draft()
                .is_some_and(|draft| draft.read(cx).cwd() == target.cwd)
        },
    );
}

#[gpui::test]
fn the_empty_remote_picker_keeps_its_machine_for_colliding_and_remote_only_paths(
    cx: &mut TestAppContext,
) {
    use minicode_connection::machines::MachineId;
    use minicode_connection::minicode_protocol::sessions::{ProjectsAdd, ProjectsOpenParams};
    use std::cell::RefCell;
    use std::rc::Rc;
    let (fixture, _local, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    until(cx, "the remote session is listed", |cx| {
        workspace
            .read(cx)
            .sessions
            .rows()
            .any(|row| unscoped(&row.id).0.as_deref() == Some("mock-remote"))
    });
    fixture.faults().call::<ProjectsAdd>(ProjectsOpenParams {
        cwd: "/isolated/collision".into(),
        app: None,
    });
    for raw in ["/isolated/collision", "/isolated/remote-only"] {
        let answer = Rc::new(RefCell::new(None));
        let saved = answer.clone();
        let request = cx.update(|_, cx| {
            fixture.machine.machines.read(cx).request::<ProjectsAdd>(
                &MachineId("mock-remote".into()),
                ProjectsOpenParams {
                    cwd: raw.into(),
                    app: None,
                },
                cx,
            )
        });
        let _work = cx.update(|_, cx| {
            cx.spawn(async move |_| {
                *saved.borrow_mut() = Some(request.await);
            })
        });
        until(cx, "remote project is opened", |_| {
            answer.borrow().is_some()
        });
        assert!(answer.borrow().as_ref().expect("answer").is_ok());
        let scoped = format!("remote://mock-remote{raw}");
        until(cx, "workspace lists the remote project", |cx| {
            workspace
                .read(cx)
                .sessions
                .projects()
                .iter()
                .any(|project| project.cwd == scoped)
        });
        let row = workspace.read_with(cx, |workspace, _| {
            workspace
                .sessions
                .rows()
                .find(|row| unscoped(&row.id).0.as_deref() == Some("mock-remote"))
                .expect("remote session")
                .clone()
        });
        workspace.update_in(cx, |workspace, window, cx| workspace.open(&row, window, cx));
        let view = workspace.read_with(cx, |workspace, _| {
            workspace.open.clone().expect("remote view")
        });
        until(cx, "remote session loads", |cx| {
            view.read(cx).live().value().is_some()
        });
        let projects = cx.update(|_, cx| {
            minicode_connection::leases::Leases::<
                minicode_connection::minicode_protocol::sessions::ProjectsTopic,
            >::shared(cx)
        });
        until(cx, "the empty picker receives its remote project", |cx| {
            projects
                .read(cx)
                .state(&MachineId("mock-remote".into()), "")
                .value()
                .is_some_and(|projects| projects.iter().any(|project| project.cwd == raw))
        });
        view.update(cx, |view, cx| {
            let mut host = view.live().value().expect("remote host").clone();
            host.session.blocks.clear();
            view.seed(host, cx);
        });
        press_debug(cx, "project-picker");
        click(cx, raw.rsplit('/').next().expect("project label"));
        until(cx, "selection opens a draft on the remote machine", |cx| {
            workspace.read(cx).new_session_draft().is_some_and(|draft| {
                crate::scope::host_path(draft.read(cx).cwd())
                    == (Some("mock-remote".into()), raw.into())
            })
        });
        let draft = workspace.read_with(cx, |workspace, _| {
            workspace.new_session_draft().expect("draft").clone()
        });
        assert_eq!(
            draft.read_with(cx, |draft, _| draft.cwd().to_owned()),
            scoped
        );
        until(cx, "the remote draft loads its model", |cx| {
            draft.read(cx).start().is_some()
        });
        let target_id = answer
            .borrow()
            .as_ref()
            .expect("answer")
            .as_ref()
            .expect("project")
            .id
            .clone();
        draft.update(cx, |draft, cx| {
            draft.create(
                String::new(),
                Vec::new(),
                crate::new_session::First::Draft,
                cx,
            )
        });
        until(
            cx,
            "the draft targets its remote machine and project",
            |_| {
                fixture.calls("sessions.create").iter().any(|call| {
                    call["env"] == "mock-remote" && call["params"]["projectId"] == target_id
                })
            },
        );
    }
}

#[gpui::test]
fn the_empty_remote_sessions_new_project_opens_its_machine_without_a_local_prompt(
    cx: &mut TestAppContext,
) {
    let (fixture, _local, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    until(cx, "the remote session is listed", |cx| {
        workspace
            .read(cx)
            .sessions
            .rows()
            .any(|row| unscoped(&row.id).0.as_deref() == Some("mock-remote"))
    });
    let row = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| unscoped(&row.id).0.as_deref() == Some("mock-remote"))
            .expect("remote session")
            .clone()
    });
    workspace.update_in(cx, |workspace, window, cx| workspace.open(&row, window, cx));
    let view = workspace.read_with(cx, |workspace, _| {
        workspace.open.clone().expect("remote view")
    });
    until(cx, "the remote session loads", |cx| {
        view.read(cx).live().value().is_some()
    });
    view.update(cx, |view, cx| {
        let mut host = view.live().value().expect("remote host").clone();
        host.session.blocks.clear();
        view.seed(host, cx);
    });
    workspace.update(cx, |workspace, cx| {
        let mut other = workspace.machine_rows.first().expect("machine").clone();
        other.id = "machine-other".into();
        other.environment_id = "mock-other".into();
        other.name = "Other machine".into();
        workspace.machine_rows.insert(0, other);
        cx.notify();
    });
    let before = fixture.calls("backend.describe").len();
    assert!(!cx.did_prompt_for_paths());
    press_debug(cx, "project-picker");
    click(cx, "New project");
    assert!(
        !cx.did_prompt_for_paths(),
        "a remote project never opens the local folder prompt"
    );
    let dialog = workspace.read_with(cx, |workspace, _| {
        workspace
            .remote_project
            .as_ref()
            .expect("the existing remote project flow")
            .0
            .clone()
    });
    until(cx, "the view's machine supplies the folder browser", |cx| {
        dialog.read(cx).directory.is_some()
    });
    assert!(
        fixture.calls("backend.describe")[before..]
            .iter()
            .any(|call| call["env"] == "mock-remote")
    );
    assert!(!cx.did_prompt_for_paths());
    crate::settings::view::control_tests::bounds(cx, "Folder path on the machine");
    click(cx, "Cancel");
    assert!(workspace.read_with(cx, |workspace, _| workspace.remote_project.is_none()));
    assert!(!cx.did_prompt_for_paths());
}

#[gpui::test]
fn the_empty_local_sessions_new_project_keeps_the_local_folder_prompt(cx: &mut TestAppContext) {
    let (fixture, view, cx) = mounted(cx);
    view.update(cx, |view, cx| {
        let mut host = view.live().value().expect("local host").clone();
        host.session.blocks.clear();
        view.seed(host, cx);
    });
    press_debug(cx, "project-picker");
    click(cx, "New project");
    assert!(cx.did_prompt_for_paths());
    assert!(
        fixture
            .workspace()
            .read_with(cx, |workspace, _| workspace.remote_project.is_none())
    );
    cx.simulate_path_prompt_response(|_| None);
}

#[gpui::test]
fn a_remote_drafts_new_project_stays_remote_and_retargets_its_existing_draft(
    cx: &mut TestAppContext,
) {
    let (fixture, _view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    until(cx, "remote project is listed", |cx| {
        workspace
            .read(cx)
            .sessions
            .projects()
            .iter()
            .any(|project| project.env.as_deref() == Some("mock-remote"))
    });
    let project = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .projects()
            .iter()
            .find(|project| project.env.as_deref() == Some("mock-remote"))
            .expect("remote project")
            .id
            .clone()
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.new_session(Some(project), window, cx)
    });
    let (draft, tab) = workspace.read_with(cx, |workspace, _| {
        (
            workspace.new_session_draft().expect("remote draft").clone(),
            workspace.decks.active_id().expect("draft tab").to_owned(),
        )
    });
    until(cx, "remote draft defaults load", |cx| {
        draft.read(cx).start().is_some()
    });
    let composer = draft.read_with(cx, |draft, _| draft.composer().clone());
    composer.update(cx, |composer, cx| {
        composer.set_text("Keep this remote draft", cx)
    });
    press_debug(cx, "project-picker");
    click(cx, "New project");
    assert!(
        !cx.did_prompt_for_paths(),
        "a remote draft never opens the local folder prompt"
    );
    let dialog = workspace.read_with(cx, |workspace, _| {
        workspace
            .remote_project
            .as_ref()
            .expect("remote flow")
            .0
            .clone()
    });
    until(cx, "remote folder browser loads", |cx| {
        dialog.read(cx).directory.is_some()
    });
    dialog.update(cx, |dialog, cx| {
        dialog.path.update(cx, |field, cx| {
            field.set_text("/isolated/from-remote-draft", cx)
        })
    });
    click(cx, "Open");
    until(cx, "the existing draft takes the remote project", |cx| {
        workspace.read(cx).new_session_draft().is_some_and(|draft| {
            draft.read(cx).cwd() == "remote://mock-remote/isolated/from-remote-draft"
        })
    });
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(workspace.decks.active_id(), Some(tab.as_str()));
        let draft = workspace
            .new_session_draft()
            .expect("retargeted draft")
            .read(cx);
        assert_eq!(
            draft.composer().read(cx).draft(cx).expect("kept text").text,
            "Keep this remote draft"
        );
    });
    assert!(
        fixture
            .calls("projects.add")
            .iter()
            .any(|call| call["env"] == "mock-remote"
                && call["params"]["cwd"] == "/isolated/from-remote-draft")
    );
    assert!(!cx.did_prompt_for_paths());
}

#[gpui::test]
fn a_local_drafts_new_project_keeps_the_local_picker(cx: &mut TestAppContext) {
    let (fixture, _view, cx) = mounted(cx);
    fixture.workspace().update_in(cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    press_debug(cx, "project-picker");
    click(cx, "New project");
    assert!(cx.did_prompt_for_paths());
    assert!(
        fixture
            .workspace()
            .read_with(cx, |workspace, _| workspace.remote_project.is_none())
    );
    cx.simulate_path_prompt_response(|_| None);
}

#[gpui::test]
fn session_changes_with_colliding_session_ids_read_each_tabs_own_machine(cx: &mut TestAppContext) {
    let (fixture, _local, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    let ids = [
        "session-rich".to_owned(),
        Scope {
            env: Some("mock-remote".into()),
        }
        .id("session-rich"),
    ];
    until(cx, "both machines list the colliding session", |cx| {
        ids.iter()
            .all(|id| workspace.read(cx).sessions.rows().any(|row| &row.id == id))
    });
    for id in ids {
        let row = workspace.read_with(cx, |workspace, _| {
            workspace
                .sessions
                .rows()
                .find(|row| row.id == id)
                .expect("machine-scoped session")
                .clone()
        });
        workspace.update_in(cx, |workspace, window, cx| workspace.open(&row, window, cx));
        let view = workspace.read_with(cx, |workspace, _| {
            workspace.open.clone().expect("conversation")
        });
        until(cx, "conversation loads on its machine", |cx| {
            view.read(cx).live().value().is_some()
        });
        let cwd = view.read_with(cx, |view, _| {
            crate::session_review::work_cwd(view.live().value().expect("host")).to_owned()
        });
        let before = fixture.calls("checkpoints.status").len();
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.session_event(
                &SessionEvent::OpenSessionChanges {
                    cwd: cwd.clone(),
                    path: None,
                },
                window,
                cx,
            )
        });
        until(cx, "the changes tab reads its checkpoint", |_| {
            fixture.calls("checkpoints.status").len() > before
        });
        let (env, raw_id) = unscoped(&id);
        let calls = fixture.calls("checkpoints.status");
        for call in &calls[before..] {
            assert_eq!(
                call["env"].as_str(),
                env.as_deref(),
                "checkpoint reads keep the tab's machine for {id}"
            );
            assert_eq!(call["params"]["sessionId"], raw_id);
            assert_eq!(call["params"]["cwd"], cwd);
        }
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(
                workspace
                    .decks
                    .active_file()
                    .expect("changes tab")
                    .session_changes
                    .as_ref()
                    .expect("session source")
                    .session_id,
                id,
                "the saved tab keeps the machine-scoped session identity"
            );
        });
    }
}

#[gpui::test]
fn an_unlisted_primary_inbox_project_never_uses_the_selected_remote_project(
    cx: &mut TestAppContext,
) {
    let (fixture, _view, cx) = mounted(cx);
    crate::workspace::narrow::tests::explorer_window(cx);
    let workspace = fixture.workspace().clone();
    until(cx, "a remote project is listed", |cx| {
        workspace
            .read(cx)
            .sessions
            .projects()
            .iter()
            .any(|project| project.env.as_deref() == Some("mock-remote"))
    });
    let remote = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .projects()
            .iter()
            .find(|project| project.env.as_deref() == Some("mock-remote"))
            .expect("remote project")
            .cwd
            .clone()
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.set_session_sort(
            minicode_app_client::rules::navigator::SessionSort::Project,
            cx,
        );
        workspace.navigate_project(Some(&remote), window, cx);
        workspace.open_inbox(window, cx);
    });
    until(cx, "the primary Inbox has an item", |cx| {
        workspace
            .read(cx)
            .inbox_state
            .as_ref()
            .is_some_and(|state| !state.read(cx).snapshot().items.is_empty())
    });
    let mut item = workspace.read_with(cx, |workspace, cx| {
        workspace
            .inbox_state
            .as_ref()
            .expect("primary Inbox")
            .read(cx)
            .snapshot()
            .items[0]
            .item
            .clone()
    });
    item.project_path = "/isolated/unlisted-primary-inbox".into();
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(
            workspace.new_session_project(cx).as_deref(),
            Some(remote.as_str())
        );
        assert!(
            !workspace
                .sessions
                .projects()
                .iter()
                .any(|project| { project.cwd == item.project_path })
        );
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.start_inbox_item(&item, window, cx)
    });
    let draft = workspace.read_with(cx, |workspace, _| {
        workspace.new_session_draft().expect("Inbox draft").clone()
    });
    draft.read_with(cx, |draft, cx| {
        assert_eq!(draft.cwd(), item.project_path);
        assert!(draft.composer().read(cx).inbox_draft().is_some());
    });
    until(cx, "the primary Inbox draft loads its model", |cx| {
        draft.read(cx).start().is_some()
    });
    let before_projects = fixture.calls("projects.open").len();
    let before = fixture.calls("sessions.create").len();
    draft.update(cx, |draft, cx| {
        draft.create(
            String::new(),
            Vec::new(),
            crate::new_session::First::Draft,
            cx,
        )
    });
    until(cx, "the Inbox draft creates on its primary machine", |_| {
        fixture.calls("sessions.create").len() > before
    });
    let projects = fixture.faults().call::<ProjectsList>(Default::default());
    let project = projects
        .iter()
        .find(|project| project.cwd == item.project_path)
        .expect("the primary opens the Inbox item's project");
    let opened = fixture.calls("projects.open");
    assert!(!opened[before_projects..].is_empty());
    for call in &opened[before_projects..] {
        assert!(call["env"].is_null());
        assert_eq!(call["params"]["cwd"], item.project_path);
    }
    for call in &fixture.calls("sessions.create")[before..] {
        assert!(
            call["env"].is_null(),
            "the Inbox stays on its primary machine"
        );
        assert_eq!(call["params"]["projectId"], project.id);
    }
    workspace.update_in(cx, |workspace, window, cx| {
        let before = workspace.decks.active_session().map(str::to_owned);
        workspace.machine = None;
        workspace.start_inbox_item(&item, window, cx);
        assert_eq!(workspace.decks.active_session(), before.as_deref());
        assert!(
            workspace
                .problems
                .iter()
                .any(|problem| { problem == crate::workspace::inbox_surface::INBOX_NEEDS_MACHINE })
        );
    });
}

#[gpui::test]
fn a_sessions_accounts_open_on_its_own_machine(cx: &mut TestAppContext) {
    let (fixture, _local, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    until(cx, "the remote machine is reachable", |cx| {
        workspace.read(cx).remotes.contains_key("mock-remote")
    });
    let remote = minicode_connection::machines::MachineId("mock-remote".into());
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.session_event(&SessionEvent::OpenAccounts(remote.clone()), window, cx)
    });
    workspace.read_with(cx, |workspace, cx| {
        let settings = workspace
            .settings_view
            .as_ref()
            .expect("settings open")
            .read(cx);
        assert_eq!(settings.page(), "accounts");
        assert_eq!(
            settings.selected_machine(),
            Some(&remote),
            "Accounts open on the session's machine, not the window's"
        );
    });
}

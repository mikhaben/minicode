use gpui::{TestAppContext, VisualTestContext};
use minicode_connection::minicode_protocol::organization::PinsView;
use serde_json::json;

use super::*;

fn snapshot<T: Topic>(data: T::Snapshot) -> Result<Step<T>, String> {
    Ok(Step::Snapshot {
        data,
        cursor: "1".into(),
    })
}

fn failed<T: Topic>(message: &str) -> Result<Step<T>, String> {
    Ok(Step::End {
        reason: minicode_connection::minicode_protocol::frames::EndReason::Failed,
        resume_cursor: None,
        error: Some(
            serde_json::from_value(json!({
                "code": "internal", "message": message, "retryable": false, "uncertain": false
            }))
            .expect("a wire error"),
        ),
    })
}

fn summary(id: &str, project_id: &str) -> serde_json::Value {
    json!({
        "id": id, "projectId": project_id, "revision": 1, "status": "idle", "createdAt": 0,
        "updatedAt": 0, "title": id, "harness": "claude", "cwd": format!("/work/{project_id}"),
        "model": "", "runtimeMode": "supervised"
    })
}

fn projects(ids: &[&str]) -> Feed {
    let listed = ids
        .iter()
        .map(|id| json!({ "id": id, "cwd": format!("/work/{id}"), "name": id }))
        .collect::<Vec<_>>();
    Feed::Projects {
        env: None,
        step: snapshot(serde_json::from_value(json!(listed)).expect("projects")),
    }
}

fn listed(project_id: &str, sessions: &[&str]) -> Vec<Feed> {
    let rows = sessions
        .iter()
        .map(|id| summary(id, project_id))
        .collect::<Vec<_>>();
    vec![
        Feed::Sessions {
            project_id: project_id.into(),
            step: snapshot(serde_json::from_value(json!(rows)).expect("sessions")),
        },
        Feed::Folders {
            project_id: project_id.into(),
            step: snapshot(FoldersState::default()),
        },
        Feed::Pins {
            project_id: project_id.into(),
            step: snapshot(PinsView {
                project_id: project_id.into(),
                session_ids: Vec::new(),
            }),
        },
    ]
}

fn open(
    cx: &mut TestAppContext,
    settings: DeviceSettings,
) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.add_window_view(|_, cx| Workspace::new(None, settings, None, None, false, cx))
}

fn drawn(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

#[gpui::test]
fn a_project_whose_session_list_fails_still_lets_the_workspace_restore_and_says_so(
    cx: &mut TestAppContext,
) {
    let data = tempfile::tempdir().expect("a temporary data root");
    let (workspace, cx) = open(cx, DeviceSettings::load(data.path()));
    workspace.update(cx, |workspace, cx| {
        workspace.environment_id = Some("env".into());
        let mut world = vec![
            Feed::Machines(snapshot(Vec::new())),
            projects(&["p", "q"]),
            Feed::Restore(Ok(None)),
            Feed::Reminders(Ok(Vec::new())),
        ];
        world.extend(listed("p", &["a"]));
        world.extend([
            Feed::Sessions {
                project_id: "q".into(),
                step: failed("synthetic list failure"),
            },
            Feed::Folders {
                project_id: "q".into(),
                step: snapshot(FoldersState::default()),
            },
            Feed::Pins {
                project_id: "q".into(),
                step: snapshot(PinsView {
                    project_id: "q".into(),
                    session_ids: Vec::new(),
                }),
            },
        ]);
        for item in world {
            workspace.apply(item, cx);
        }
    });
    drawn(cx);
    workspace.read_with(cx, |workspace, _| {
        assert!(workspace.sessions.is_loaded());
        assert_eq!(workspace.restore, Restore::Applied);
        let lines = workspace.load_failures.lines(workspace.sessions.projects());
        assert!(
            lines
                .iter()
                .any(|line| line.contains("synthetic list failure")),
            "{lines:?}"
        );
    });
}

#[gpui::test]
fn a_burst_of_feed_items_relists_the_rail_once_and_lands_the_same_rows(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().expect("a temporary data root");
    let (workspace, cx) = open(cx, DeviceSettings::load(data.path()));
    drawn(cx);
    gpui::frame_stats::enable();
    let _before = gpui::frame_stats::take();
    workspace.update(cx, |workspace, cx| {
        workspace.environment_id = Some("env".into());
        let mut world = vec![
            Feed::Machines(snapshot(Vec::new())),
            projects(&["p"]),
            Feed::Restore(Ok(None)),
            Feed::Reminders(Ok(Vec::new())),
        ];
        world.extend(listed("p", &["a", "b", "c"]));
        for item in world {
            workspace.apply(item, cx);
        }
    });
    let relistings = gpui::frame_stats::take()
        .counters
        .into_iter()
        .find(|(name, _)| *name == "rail relistings")
        .map(|(_, count)| count);
    assert_eq!(relistings, Some(1));
    drawn(cx);
    let mut rows = crate::workspace::narrow::tests::listed(&workspace, cx);
    rows.sort();
    assert_eq!(rows, ["a", "b", "c"]);
}

fn shown(cx: &mut VisualTestContext, selector: &str) -> bool {
    drawn(cx);
    let selector: &'static str = Box::leak(selector.to_owned().into_boxed_str());
    cx.debug_bounds(selector).is_some()
}

#[gpui::test]
fn this_computers_project_spins_while_its_list_is_in_flight_and_stops_when_it_lands(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = crate::workspace::narrow::tests::open(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(
            minicode_app_client::rules::navigator::SessionSort::Project,
            cx,
        );
        workspace.remote_lists.listing.insert("p".into());
        workspace.project_feeds.insert("p".into(), Vec::new());
        cx.notify();
    });
    assert!(shown(cx, "project:/work/p-loading"));
    workspace.update(cx, |workspace, cx| {
        for item in listed("p", &["a"]) {
            workspace.apply(item, cx);
        }
    });
    assert!(!shown(cx, "project:/work/p-loading"));
}

#[gpui::test]
fn a_remote_machine_spins_beside_its_icon_until_its_projects_answer_and_its_list_fails(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = crate::workspace::narrow::tests::open(cx);
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let machines = cx.new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let machine = crate::machine::Machine {
        machines,
        id: minicode_connection::machines::MachineId("studio".into()),
    };
    let scope = crate::scope::Scope {
        env: Some("studio".into()),
    };
    let remote = scope.path("/work/q");
    let project_id = scope.id("q");
    workspace.update(cx, |workspace, cx| {
        workspace.machine_rows = serde_json::from_value(json!([{
            "id": "studio", "name": "Studio", "ssh": { "target": "synthetic.invalid" },
            "environmentId": "studio", "target": "linux-arm64", "createdAt": 0,
            "connection": "connected"
        }]))
        .expect("a synthetic machine");
        workspace.sessions.set_projects(
            Some("studio"),
            vec![ProjectRef {
                id: project_id.clone(),
                cwd: remote.clone(),
                listed: true,
                look: ProjectLook::default(),
            }],
        );
        workspace.apply(
            Feed::Sessions {
                project_id: project_id.clone(),
                step: snapshot(serde_json::from_value(json!([summary("r", "q")])).expect("rows")),
            },
            cx,
        );
        workspace.remotes.insert(
            "studio".into(),
            Remote {
                machine,
                _projects: None,
            },
        );
        workspace.set_session_sort(
            minicode_app_client::rules::navigator::SessionSort::Project,
            cx,
        );
    });
    let mark = format!("rail-header-project:{remote}-machine-studio-loading");
    let plain = format!("rail-header-project:{remote}-machine-studio");
    assert!(shown(cx, &mark));
    assert!(!shown(cx, &format!("project:{remote}-loading")));
    workspace.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Projects {
                env: Some("studio".into()),
                step: snapshot(
                    serde_json::from_value(json!([{ "id": "q", "cwd": "/work/q", "name": "q" }]))
                        .expect("projects"),
                ),
            },
            cx,
        );
        workspace.apply(
            Feed::Sessions {
                project_id: project_id.clone(),
                step: failed("synthetic list failure"),
            },
            cx,
        );
    });
    assert!(!shown(cx, &mark));
    assert!(shown(cx, &plain));
    workspace.read_with(cx, |workspace, _| {
        assert!(!workspace.machine_loading(Some("studio")));
    });
}

#[gpui::test]
fn a_newly_added_machine_draws_its_empty_projects_with_the_orb_until_their_lists_land(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = crate::workspace::narrow::tests::open(cx);
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let machines = cx.new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let scope = crate::scope::Scope {
        env: Some("studio".into()),
    };
    let remote = scope.path("/work/q");
    let project_id = scope.id("q");
    workspace.update(cx, |workspace, cx| {
        workspace.machine_rows = serde_json::from_value(json!([{
            "id": "studio", "name": "Studio", "ssh": { "target": "synthetic.invalid" },
            "environmentId": "studio", "target": "linux-arm64", "createdAt": 0,
            "connection": "connected"
        }]))
        .expect("a synthetic machine");
        workspace.remotes.insert(
            "studio".into(),
            Remote {
                machine: crate::machine::Machine {
                    machines,
                    id: minicode_connection::machines::MachineId("studio".into()),
                },
                _projects: None,
            },
        );
        workspace.sessions.set_projects(
            Some("studio"),
            vec![ProjectRef {
                id: project_id.clone(),
                cwd: remote.clone(),
                listed: true,
                look: ProjectLook::default(),
            }],
        );
        workspace.remote_lists.live.insert("studio".into());
        workspace.remote_lists.listing.insert(project_id.clone());
        workspace
            .project_feeds
            .insert(project_id.clone(), Vec::new());
        workspace.set_session_sort(
            minicode_app_client::rules::navigator::SessionSort::Project,
            cx,
        );
    });
    let mark = format!("rail-header-project:{remote}-machine-studio-loading");
    let plain = format!("rail-header-project:{remote}-machine-studio");
    assert!(
        shown(cx, &mark),
        "the empty project shows while its list loads"
    );
    workspace.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Sessions {
                project_id: project_id.clone(),
                step: snapshot(serde_json::from_value(json!([])).expect("no rows")),
            },
            cx,
        );
    });
    assert!(!shown(cx, &mark));
    assert!(
        !shown(cx, &plain),
        "an empty project has no header once its list has landed"
    );
}

fn saved_tab(root: &std::path::Path, session: &str, project: &str) -> DeviceSettings {
    let mut row = serde_json::from_value::<
        minicode_connection::minicode_protocol::sessions::HostSessionSummary,
    >(summary(session, project))
    .expect("a saved summary");
    row.title = "Saved title".into();
    let mut settings = DeviceSettings::load(root);
    snapshot::save(
        &Decks::first_tab(session),
        snapshot::Docks {
            terminals: &[],
            last_side: None,
        },
        &[snapshot::stub(&row)],
        &format!("/work/{project}"),
        &Vec::new(),
        &mut settings,
    )
    .expect("the saved workspace snapshot");
    settings
}

fn tab_label(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|window, cx| {
        minicode_ui::locator::start_locating(cx);
        let frame = minicode_ui::locator::fresh_frame(window, cx);
        minicode_ui::locator::find(
            &frame,
            &minicode_ui::locator::Find::Id("title-tabs-tab-0".into()),
            None,
        )
        .map(|located| located.label.to_string())
    })
}

#[gpui::test]
fn a_tab_kept_because_its_project_list_failed_keeps_its_saved_title(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().expect("a temporary data root");
    let (workspace, cx) = open(cx, saved_tab(data.path(), "kept", "q"));
    workspace.update(cx, |workspace, cx| {
        workspace.environment_id = Some("env".into());
        let mut world = vec![
            Feed::Machines(snapshot(Vec::new())),
            projects(&["p", "q"]),
            Feed::Reminders(Ok(Vec::new())),
        ];
        world.extend(listed("p", &["a"]));
        world.extend([
            Feed::Sessions {
                project_id: "q".into(),
                step: failed("synthetic list failure"),
            },
            Feed::Folders {
                project_id: "q".into(),
                step: snapshot(FoldersState::default()),
            },
            Feed::Pins {
                project_id: "q".into(),
                step: snapshot(PinsView {
                    project_id: "q".into(),
                    session_ids: Vec::new(),
                }),
            },
        ]);
        for item in world {
            workspace.apply(item, cx);
        }
    });
    drawn(cx);
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.restore, Restore::Applied);
        assert_eq!(workspace.decks.active_session(), Some("kept"));
    });
    let label = tab_label(cx);
    assert!(
        label
            .as_deref()
            .is_some_and(|label| label.contains("Saved title")),
        "{label:?}"
    );
}

#[gpui::test]
fn a_saved_active_tab_whose_session_is_gone_opens_the_workspace_documents_session(
    cx: &mut TestAppContext,
) {
    let data = tempfile::tempdir().expect("a temporary data root");
    let (workspace, cx) = open(cx, saved_tab(data.path(), "gone", "p"));
    workspace.update(cx, |workspace, cx| {
        workspace.environment_id = Some("env".into());
        let mut world = vec![
            Feed::Machines(snapshot(Vec::new())),
            projects(&["p"]),
            Feed::Reminders(Ok(Vec::new())),
        ];
        world.extend(listed("p", &["a", "b"]));
        for item in world {
            workspace.apply(item, cx);
        }
    });
    drawn(cx);
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(
            workspace.restore,
            Restore::Waiting,
            "the workspace document is read instead of opening a home draft"
        );
    });
    workspace.update(cx, |workspace, cx| {
        workspace.apply(Feed::Restore(Ok(Some("b".into()))), cx)
    });
    drawn(cx);
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.restore, Restore::Applied);
        assert_eq!(workspace.decks.active_session(), Some("b"));
    });
}

#[gpui::test]
fn this_computers_cached_projects_open_their_lists_only_after_the_live_project_list(
    cx: &mut TestAppContext,
) {
    let data = tempfile::tempdir().expect("a temporary data root");
    let (workspace, cx) = open(cx, DeviceSettings::load(data.path()));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let machines = cx.new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    workspace.update(cx, |workspace, cx| {
        workspace.machine = Some(crate::machine::Machine {
            machines,
            id: minicode_connection::machines::MachineId::local(),
        });
        let saved = serde_json::from_value::<super::remote_lists::SavedLists>(json!({
            "version": super::remote_lists::SAVED_LISTS_VERSION,
            "environmentId": "env",
            "projects": [
                { "id": "p", "cwd": "/work/p", "name": "p" },
                { "id": "gone", "cwd": "/work/gone", "name": "gone" }
            ],
            "lists": [{
                "projectId": "p", "build": null, "rows": [summary("a", "p")],
                "folders": [], "pins": []
            }]
        }))
        .expect("this computer's saved lists");
        workspace.restore_local_lists(Ok(Some(saved)), cx);
        workspace.set_projects(
            Some("studio"),
            serde_json::from_value(json!([{ "id": "q", "cwd": "/work/q", "name": "q" }]))
                .expect("a paired machine's saved projects"),
            cx,
        );
        for cached in ["p", "gone"] {
            assert!(
                !workspace.project_feeds.contains_key(cached)
                    && !workspace.remote_lists.held.contains_key(cached),
                "{cached} waits for the live project list"
            );
        }
        workspace.apply(projects(&["p"]), cx);
        assert!(workspace.project_feeds.contains_key("p"));
        assert!(!workspace.project_feeds.contains_key("gone"));
        assert!(workspace.load_failures.is_empty());
    });
}

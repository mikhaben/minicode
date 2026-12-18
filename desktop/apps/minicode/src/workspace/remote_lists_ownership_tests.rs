use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;

use gpui::{AppContext, Entity, TestAppContext};
use minicode_connection::link::{ConnectInfo, HeldSessions, MachineStatus, Reopen};
use minicode_connection::machines::Machines;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::history::{FoldersState, SessionFolder};
use minicode_connection::minicode_protocol::organization::PinsView;
use minicode_connection::minicode_protocol::sessions::{
    HostProject, HostSessionSummary, SessionsListEvent, SessionsListParams, SessionsListSnapshot,
};

use super::*;
use crate::machine::Machine;
use crate::sessions::Feed;

const ENV_A: &str = "local-env-a";
const ENV_B: &str = "local-env-b";
const SHARED_BUILD: &str = "shared-build-1";
const COMMON_PROJECT: &str = "proj-common";

fn project(id: &str) -> HostProject {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "cwd": format!("/synthetic/work/{id}"),
        "name": id
    }))
    .expect("project")
}

fn row(id: &str, project_id: &str, revision: u64, title: &str) -> HostSessionSummary {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "projectId": project_id,
        "revision": revision,
        "status": "idle",
        "createdAt": 1_765_000_000_000_i64,
        "updatedAt": 1_765_500_000_000_i64 + (revision as i64) * 1_000,
        "title": title,
        "harness": "claude",
        "cwd": format!("/synthetic/work/{project_id}"),
        "model": "claude:sonnet",
        "runtimeMode": "full-access"
    }))
    .expect("summary")
}

fn folder(project_id: &str, collapsed: bool) -> SessionFolder {
    SessionFolder {
        id: "folder-1".into(),
        project_id: project_id.into(),
        name: "Work".into(),
        collapsed,
        sort: 1,
        color_index: Some(1),
        custom_color: None,
        session_ids: vec!["sA".into()],
    }
}

fn open_workspace(
    machine: Option<Machine>,
    root: &Path,
    cx: &mut TestAppContext,
) -> Entity<Workspace> {
    cx.new(|cx| {
        Workspace::new(
            machine,
            crate::device::DeviceSettings::load(root),
            None,
            None,
            false,
            cx,
        )
    })
}

fn local_saved_path(cx: &mut TestAppContext) -> PathBuf {
    let dir = cx.update(|cx| directory(cx)).expect("saved lists dir");
    local_file(&dir)
}

fn apply_local_snapshot_with_build(
    workspace: &Entity<Workspace>,
    project_id: &str,
    build: &str,
    rows: Vec<HostSessionSummary>,
    cx: &mut TestAppContext,
) {
    workspace.update(cx, |workspace, cx| {
        let held = HeldSessions::default();
        let mut reopen = held.reopening(SessionsListParams {
            project_id: project_id.into(),
            ..Default::default()
        });
        let _ = reopen.params(workspace.environment_id.as_deref(), Some(build));
        let snapshot = Step::Snapshot {
            data: SessionsListSnapshot::List(rows),
            cursor: format!("snap-{build}"),
        };
        reopen.delivered(&snapshot);
        workspace.remote_lists.held.insert(project_id.into(), held);
        workspace.apply(
            Feed::Sessions {
                project_id: project_id.into(),
                step: Ok(snapshot),
            },
            cx,
        );
    });
}

fn simulate_local_welcome(workspace: &Entity<Workspace>, env_id: &str, cx: &mut TestAppContext) {
    workspace.update(cx, |workspace, cx| {
        let previous = workspace.environment_id.replace(env_id.to_owned());
        workspace.reconcile_local_environment(previous.as_deref(), env_id, cx);
    });
}

#[gpui::test]
fn local_environment_switch_invalidates_previous_ownership_and_never_writes_stale_rows_under_new_env(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = local_saved_path(cx);
    let workspace = open_workspace(None, root.path(), cx);

    workspace.update(cx, |workspace, cx| {
        workspace.environment_id = Some(ENV_A.into());
        workspace.apply(
            Feed::Projects {
                env: None,
                step: Ok(Step::Snapshot {
                    data: vec![project(COMMON_PROJECT)],
                    cursor: "pA".into(),
                }),
            },
            cx,
        );
        workspace.set_projects(Some("remote-keep"), vec![project("remote-proj")], cx);
    });
    apply_local_snapshot_with_build(
        &workspace,
        COMMON_PROJECT,
        SHARED_BUILD,
        vec![row("sA", COMMON_PROJECT, 5, "From A")],
        cx,
    );
    workspace.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Folders {
                project_id: COMMON_PROJECT.into(),
                step: Ok(Step::Snapshot {
                    data: FoldersState {
                        revision: 1,
                        folders: vec![folder(COMMON_PROJECT, false)],
                    },
                    cursor: "fA".into(),
                }),
            },
            cx,
        );
        workspace.apply(
            Feed::Pins {
                project_id: COMMON_PROJECT.into(),
                step: Ok(Step::Snapshot {
                    data: PinsView {
                        project_id: COMMON_PROJECT.into(),
                        session_ids: vec!["sA".into()],
                    },
                    cursor: "pinA".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();

    let drained_a = read_kept(&saved).expect("read").expect("drained A");
    assert_eq!(drained_a.environment_id.as_deref(), Some(ENV_A));
    assert_eq!(drained_a.lists[0].build.as_deref(), Some(SHARED_BUILD));
    assert_eq!(drained_a.lists[0].rows[0].id, "sA");

    workspace.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Sessions {
                project_id: COMMON_PROJECT.into(),
                step: Ok(Step::Event {
                    data: SessionsListEvent::Upsert {
                        session: Box::new(row("sA", COMMON_PROJECT, 6, "Pending A")),
                    },
                    cursor: "pending-a".into(),
                }),
            },
            cx,
        );
        assert!(
            workspace.remote_lists.due.contains_key(LOCAL_KEY),
            "pending A batch is armed before switch"
        );
    });

    simulate_local_welcome(&workspace, ENV_B, cx);
    workspace.update(cx, |workspace, cx| {
        workspace.save_remote_lists(LOCAL_KEY, cx);
        assert!(
            !workspace.remote_lists.due.contains_key(LOCAL_KEY),
            "unowned local lists after switch to B must refuse scheduling a save"
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY * 3);
    cx.run_until_parked();

    let on_disk_while_b_stalled = read_kept(&saved).expect("read").expect("saved");
    assert_eq!(
        on_disk_while_b_stalled.environment_id.as_deref(),
        Some(ENV_A),
        "welcome B while B lists are stalled/failed must never write A rows or build under env B"
    );
    assert_eq!(on_disk_while_b_stalled.lists[0].rows[0].revision, 5);

    workspace.read_with(cx, |workspace, _| {
        assert!(
            !workspace.remote_lists.held.contains_key(COMMON_PROJECT),
            "confirmed switch to B must invalidate A's local held cursors and build"
        );
        assert!(
            !workspace
                .sessions
                .projects()
                .iter()
                .any(|project| project.env.is_none()),
            "confirmed switch to B must clear A's local projects/rows/folders/pins"
        );
        assert!(
            workspace
                .sessions
                .projects()
                .iter()
                .any(|project| project.env.as_deref() == Some("remote-keep")),
            "local switch must preserve remote machines"
        );
    });

    workspace.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Projects {
                env: None,
                step: Ok(Step::Snapshot {
                    data: vec![project(COMMON_PROJECT)],
                    cursor: "pB".into(),
                }),
            },
            cx,
        );
        workspace.apply(
            Feed::Sessions {
                project_id: COMMON_PROJECT.into(),
                step: Err("B sessions.list stalled".into()),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY * 2);
    cx.run_until_parked();

    let after_b_projects_only = read_kept(&saved).expect("read").expect("saved");
    assert_eq!(after_b_projects_only.environment_id.as_deref(), Some(ENV_B));
    assert!(
        after_b_projects_only.lists[0].rows.is_empty(),
        "B project with failed sessions.list must never inherit A's rows"
    );
    assert_eq!(
        after_b_projects_only.lists[0].build, None,
        "B project with failed sessions.list must never inherit A's build"
    );

    std::fs::write(
        &saved,
        serde_json::to_vec(&drained_a).expect("replant drained A"),
    )
    .expect("replant");
    let ahead = super::super::local_lists::read_ahead(root.path()).expect("read ahead");
    cx.update(|cx| cx.set_global(ahead));
    let restarted = open_workspace(None, root.path(), cx);
    cx.run_until_parked();
    restarted.update(cx, |workspace, cx| {
        workspace.environment_id = Some(ENV_B.into());
        workspace.apply(
            Feed::Projects {
                env: None,
                step: Ok(Step::Snapshot {
                    data: vec![project(COMMON_PROJECT)],
                    cursor: "pB-restart".into(),
                }),
            },
            cx,
        );
        let reopen_known = workspace
            .remote_lists
            .held
            .entry(COMMON_PROJECT.into())
            .or_default()
            .reopening(SessionsListParams {
                project_id: COMMON_PROJECT.into(),
                ..Default::default()
            })
            .params(workspace.environment_id.as_deref(), Some(SHARED_BUILD))
            .known;
        assert_eq!(
            reopen_known, None,
            "cold restart against same-build B must never offer A's known ids for a common project"
        );
        assert!(
            workspace
                .sessions
                .projects()
                .iter()
                .find(|project| project.id == COMMON_PROJECT)
                .expect("B common project")
                .rows
                .is_empty(),
            "cold restart against B must clear A's cached rows before B's live list arrives"
        );
    });

    apply_local_snapshot_with_build(
        &restarted,
        COMMON_PROJECT,
        SHARED_BUILD,
        vec![row("sB", COMMON_PROJECT, 1, "From B")],
        cx,
    );
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    let saved_b = read_kept(&saved).expect("read").expect("saved B");
    assert_eq!(saved_b.environment_id.as_deref(), Some(ENV_B));
    assert_eq!(saved_b.lists[0].rows[0].id, "sB");

    let stamp_before_reconnect = std::fs::metadata(&saved).expect("meta").ino();
    simulate_local_welcome(&restarted, ENV_B, cx);
    cx.executor().advance_clock(DISK_WRITE_DELAY * 2);
    cx.run_until_parked();
    restarted.read_with(cx, |workspace, _| {
        assert_eq!(
            workspace
                .remote_lists
                .held
                .get(COMMON_PROJECT)
                .and_then(HeldSessions::build)
                .as_deref(),
            Some(SHARED_BUILD),
            "same-environment reconnect must preserve held build and rows"
        );
        assert_eq!(
            workspace
                .sessions
                .projects()
                .iter()
                .find(|project| project.id == COMMON_PROJECT)
                .expect("project")
                .rows[0]
                .id,
            "sB"
        );
    });
    assert_eq!(
        std::fs::metadata(&saved).expect("meta").ino(),
        stamp_before_reconnect,
        "same-environment reconnect must not rewrite unchanged cache"
    );
}

#[gpui::test]
fn confirmed_daemon_folders_drive_change_detection_and_cache_serialization(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = local_saved_path(cx);
    let workspace = open_workspace(None, root.path(), cx);

    workspace.update(cx, |workspace, cx| {
        workspace.environment_id = Some(ENV_A.into());
        workspace.apply(
            Feed::Projects {
                env: None,
                step: Ok(Step::Snapshot {
                    data: vec![project(COMMON_PROJECT)],
                    cursor: "p1".into(),
                }),
            },
            cx,
        );
        workspace.apply(
            Feed::Sessions {
                project_id: COMMON_PROJECT.into(),
                step: Ok(Step::Snapshot {
                    data: SessionsListSnapshot::List(vec![row("sA", COMMON_PROJECT, 1, "One")]),
                    cursor: "s1".into(),
                }),
            },
            cx,
        );
        workspace.apply(
            Feed::Folders {
                project_id: COMMON_PROJECT.into(),
                step: Ok(Step::Snapshot {
                    data: FoldersState {
                        revision: 1,
                        folders: vec![folder(COMMON_PROJECT, false)],
                    },
                    cursor: "f1".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    let initial = read_kept(&saved).expect("read").expect("initial saved");
    assert!(!initial.lists[0].folders[0].collapsed);

    workspace.update(cx, |workspace, cx| {
        workspace.sessions.edit_folders(COMMON_PROJECT, |folders| {
            folders.clear();
        });
        workspace.apply(
            Feed::Sessions {
                project_id: COMMON_PROJECT.into(),
                step: Ok(Step::Event {
                    data: SessionsListEvent::Upsert {
                        session: Box::new(row("sA", COMMON_PROJECT, 2, "Two")),
                    },
                    cursor: "s2".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    let after_unrelated = read_kept(&saved).expect("read").expect("saved");
    assert_eq!(after_unrelated.lists[0].rows[0].revision, 2);
    assert_eq!(
        after_unrelated.lists[0].folders,
        vec![folder(COMMON_PROJECT, false)],
        "an unrelated batch must serialize confirmed daemon_folders and never leak unconfirmed/rejected optimistic edits"
    );
    workspace.update(cx, |workspace, _| {
        workspace.sessions.restore_folders(COMMON_PROJECT);
    });

    workspace.update(cx, |workspace, cx| {
        workspace.sessions.edit_folders(COMMON_PROJECT, |folders| {
            folders[0].collapsed = true;
        });
        workspace.apply(
            Feed::Folders {
                project_id: COMMON_PROJECT.into(),
                step: Ok(Step::Event {
                    data: FoldersState {
                        revision: 2,
                        folders: vec![folder(COMMON_PROJECT, true)],
                    },
                    cursor: "f2".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    let after_accepted = read_kept(&saved).expect("read").expect("saved");
    assert_eq!(
        after_accepted.lists[0].folders,
        vec![folder(COMMON_PROJECT, true)],
        "daemon echo matching an optimistic local edit must still save when daemon_folders changed"
    );

    let ino_after_accept = std::fs::metadata(&saved).expect("meta").ino();
    workspace.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Folders {
                project_id: COMMON_PROJECT.into(),
                step: Ok(Step::Event {
                    data: FoldersState {
                        revision: 2,
                        folders: vec![folder(COMMON_PROJECT, true)],
                    },
                    cursor: "f2-dup".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY * 2);
    cx.run_until_parked();
    assert_eq!(
        std::fs::metadata(&saved).expect("meta").ino(),
        ino_after_accept,
        "a duplicate daemon folder echo after confirmation must cause 0 disk writes"
    );
}

#[gpui::test]
fn real_machine_status_switch_drops_previous_local_feeds_and_resets_ownership(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("isolated data root");
    let runtime = minicode_connection::runtime().expect("mock runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let server = crate::support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let local = cx.update(|cx| Machine::local(machines.clone(), source, cx));
    let saved = local_saved_path(cx);
    let workspace = open_workspace(Some(local), root.path(), cx);
    crate::settings::flow_tests::until(cx, "local demo lists load", |cx| {
        workspace.read(cx).sessions.is_loaded() && workspace.read(cx).environment_id.is_some()
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    crate::settings::flow_tests::until(cx, "local cache writes", |_| saved.exists());
    let env_a = workspace
        .read_with(cx, |workspace, _| workspace.environment_id.clone())
        .expect("env A");
    assert!(matches!(
        workspace.read_with(cx, |workspace, cx| workspace
            .machine
            .as_ref()
            .and_then(|machine| machine.status(cx))),
        Some(MachineStatus::Open { .. })
    ));

    workspace.update(cx, |workspace, cx| {
        let previous = workspace.environment_id.replace(ENV_B.into());
        workspace.reconcile_local_environment(previous.as_deref(), ENV_B, cx);
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY * 2);
    cx.run_until_parked();

    let on_disk = read_kept(&saved).expect("read").expect("saved");
    assert_eq!(
        on_disk.environment_id.as_deref(),
        Some(env_a.as_str()),
        "switched local workspace must not overwrite .local.json under env B before B lists arrive"
    );
    workspace.read_with(cx, |workspace, _| {
        assert!(
            !workspace
                .project_feeds
                .keys()
                .any(|id| unscoped(id).0.is_none()),
            "local project feeds carrying A's held cursors must be dropped on confirmed switch"
        );
    });
}

#[gpui::test]
fn a_local_switch_serializes_the_new_save_behind_the_previous_environments_writer(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = local_saved_path(cx);
    let workspace = open_workspace(None, root.path(), cx);
    simulate_local_welcome(&workspace, ENV_A, cx);
    let write = cx.update(|cx| {
        cx.default_global::<SavedListsIndex>()
            .claim_slot(saved.clone())
    });
    let SlotClaim::Claimed { write_id, .. } = write else {
        panic!("first environment needs a write slot");
    };
    simulate_local_welcome(&workspace, ENV_B, cx);
    cx.update(|cx| {
        let index = cx.default_global::<SavedListsIndex>();
        assert!(matches!(
            index.claim_slot(saved.clone()),
            SlotClaim::DeferOtherInFlight
        ));
        assert!(index.finish_write(&saved, write_id, None, false));
        assert!(matches!(index.claim_slot(saved), SlotClaim::Claimed { .. }));
    });
}

#[gpui::test]
fn in_flight_local_write_from_previous_env_is_invalidated_on_switch(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = local_saved_path(cx);
    let workspace = open_workspace(None, root.path(), cx);

    workspace.update(cx, |workspace, cx| {
        workspace.environment_id = Some(ENV_A.into());
        workspace.apply(
            Feed::Projects {
                env: None,
                step: Ok(Step::Snapshot {
                    data: vec![project(COMMON_PROJECT)],
                    cursor: "pA".into(),
                }),
            },
            cx,
        );
        workspace.apply(
            Feed::Sessions {
                project_id: COMMON_PROJECT.into(),
                step: Ok(Step::Snapshot {
                    data: SessionsListSnapshot::List(vec![row("sA", COMMON_PROJECT, 1, "A1")]),
                    cursor: "sA1".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    assert_eq!(
        read_kept(&saved)
            .expect("read")
            .expect("saved")
            .environment_id
            .as_deref(),
        Some(ENV_A)
    );

    workspace.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Sessions {
                project_id: COMMON_PROJECT.into(),
                step: Ok(Step::Event {
                    data: SessionsListEvent::Upsert {
                        session: Box::new(row("sA", COMMON_PROJECT, 2, "A2")),
                    },
                    cursor: "sA2".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    simulate_local_welcome(&workspace, ENV_B, cx);
    cx.run_until_parked();

    assert!(
        cx.read(|cx| {
            cx.try_global::<SavedListsIndex>()
                .is_none_or(|index| !index.has_in_flight(&saved))
        }),
        "in-flight A write must not leave local cache stuck in-flight after switch to B"
    );
    let after_switch = read_kept(&saved).expect("read").expect("saved");
    assert_eq!(
        after_switch.environment_id.as_deref(),
        Some(ENV_A),
        "in-flight A write completing after switch must never stamp env B"
    );
}

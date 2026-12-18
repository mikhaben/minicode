use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{Entity, TestAppContext};
use minicode_connection::fake_service::FakeService;
use minicode_connection::link::{ConnectInfo, Link};
use minicode_connection::local::{LocalHost, LocalPolicy};
use minicode_connection::machines::Machines;
use minicode_connection::minicode_peer_store::{DeviceKey, MemorySecrets, PeerStore};
use minicode_connection::minicode_protocol::remote::{
    MachineConnection, MachineIdParams, MachinesConnect, MachinesDisconnect,
};
use minicode_connection::minicode_protocol::sessions::{
    SessionDeleteParams, SessionUpdateParams, SessionsDelete, SessionsListEvent,
    SessionsListParams, SessionsListTopic, SessionsUpdate,
};
use minicode_connection::peers::{PeerIdentity, PeerPorts, Peers};

use super::*;
use crate::machine::Machine;
use crate::settings::flow_tests::until;
use crate::support::mock_fault::FaultControl;

const REMOTE: &str = "mock-remote";
const REMOTE_MACHINE: &str = "machine-gateway";

fn saved(build: &str) -> SavedLists {
    serde_json::from_value(serde_json::json!({
        "version": SAVED_LISTS_VERSION,
        "projects": [{ "id": "p1", "cwd": "/srv/app", "name": "app" }],
        "lists": [{
            "projectId": "[\"mock-remote\",\"p1\"]", "build": build, "folders": [], "pins": [],
            "rows": [{
                "id": "[\"mock-remote\",\"s1\"]", "projectId": "[\"mock-remote\",\"p1\"]",
                "revision": 4, "status": "idle", "createdAt": 1, "updatedAt": 1, "title": "Kept",
                "harness": "claude", "cwd": "remote://mock-remote/srv/app",
                "model": "claude:sonnet", "runtimeMode": "full-access"
            }]
        }]
    }))
    .expect("saved lists")
}

#[test]
fn saved_lists_read_back_and_a_torn_or_other_version_file_is_dropped_not_shown() {
    let root = tempfile::tempdir().expect("scratch directory");
    let directory = root.path().join("remote-lists");
    let path = file(&directory, REMOTE).expect("a plain environment id names a file");
    write(&directory, &path, &saved("b1")).expect("written");
    assert_eq!(read(&path).expect("readable"), Some(saved("b1")));
    assert_eq!(
        std::fs::read_dir(&directory).expect("listed").count(),
        1,
        "no temporary file is left beside the saved lists"
    );
    std::fs::write(&path, b"{\"version\":1,\"projects\":[").expect("torn");
    assert!(read(&path).is_err());
    assert!(!path.exists(), "a torn file is removed");
    let mut newer = saved("b1");
    newer.version = SAVED_LISTS_VERSION + 1;
    write(&directory, &path, &newer).expect("written");
    assert!(read(&path).is_err());
    assert!(!path.exists(), "another version's file is removed");
    assert_eq!(read(&path).expect("a missing file is no lists"), None);
}

#[test]
fn a_sweep_and_an_unreadable_read_leave_this_computers_saved_lists_in_place() {
    let root = tempfile::tempdir().expect("scratch directory");
    let directory = root.path().join("remote-lists");
    let local = local_file(&directory);
    write(&directory, &local, &saved("b1")).expect("written");
    assert!(sweep(&directory, &HashSet::new()).is_empty());
    assert!(
        local.exists(),
        "a sweep of removed machines keeps this computer's lists"
    );
    assert_eq!(read_kept(&local).expect("readable"), Some(saved("b1")));
    std::fs::write(&local, b"{\"version\":1,\"projects\":[").expect("torn");
    assert!(read_kept(&local).is_err());
    assert!(
        local.exists(),
        "an unreadable cache of this computer is ignored, not deleted"
    );
}

#[test]
fn an_environment_id_that_could_leave_the_directory_names_no_file() {
    let directory = Path::new("/scratch/remote-lists");
    for env in ["../escape", "a/b", "", ".hidden"] {
        assert!(file(directory, env).is_err(), "{env:?}");
    }
    assert_eq!(
        file(directory, "mock-remote-1.2").expect("plain"),
        directory.join("mock-remote-1.2.json")
    );
}

fn remote_rows(workspace: &Entity<Workspace>, cx: &App) -> Vec<String> {
    let mut rows = workspace
        .read(cx)
        .sessions
        .rows()
        .filter(|row| unscoped(&row.id).0.as_deref() == Some(REMOTE))
        .map(|row| row.id.clone())
        .collect::<Vec<_>>();
    rows.sort();
    rows
}

fn open(local: &Machine, root: &Path, cx: &mut TestAppContext) -> Entity<Workspace> {
    cx.new(|cx| {
        Workspace::new(
            Some(local.clone()),
            crate::device::DeviceSettings::load(root),
            None,
            None,
            false,
            cx,
        )
    })
}

#[gpui::test]
fn a_dropped_machine_keeps_its_lists_dimmed_across_a_restart_until_it_is_removed(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("isolated data root");
    let runtime = minicode_connection::runtime().expect("mock runtime");
    let (options, frames) = crate::support::flow::observed(crate::app::client_options());
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let server = crate::support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let local = cx.update(|cx| Machine::local(machines.clone(), source.clone(), cx));
    let control = FaultControl::open(runtime.handle(), &server);
    let saved = saved_file(cx);
    let workspace = open(&local, root.path(), cx);
    until(cx, "the remote machine's rows are listed", |cx| {
        !remote_rows(&workspace, cx).is_empty()
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    until(cx, "the remote machine's rows are saved", |_| {
        saved.exists()
    });
    let listed = cx.read(|cx| remote_rows(&workspace, cx));
    let machine = || MachineIdParams {
        id: REMOTE_MACHINE.into(),
    };

    workspace.update(cx, |workspace, cx| {
        let rows = workspace
            .machine_rows
            .iter()
            .cloned()
            .map(|mut row| {
                if row.environment_id == REMOTE {
                    row.connection = MachineConnection::Disconnected;
                    row.build = None;
                }
                row
            })
            .collect();
        workspace.set_machines(rows, cx);
        assert!(!workspace.remotes.contains_key(REMOTE));
        let mut kept = workspace
            .sessions
            .rows()
            .filter(|row| unscoped(&row.id).0.as_deref() == Some(REMOTE))
            .map(|row| row.id.clone())
            .collect::<Vec<_>>();
        kept.sort();
        assert_eq!(
            kept, listed,
            "the drop itself keeps the machine's rows, not a later read of the saved file"
        );
    });
    control.call::<MachinesDisconnect>(machine());
    until(cx, "the mock reports the machine disconnected", |cx| {
        workspace.read(cx).machine_rows.iter().any(|row| {
            row.environment_id == REMOTE && row.connection != MachineConnection::Connected
        })
    });
    assert_eq!(cx.read(|cx| remote_rows(&workspace, cx)), listed);
    workspace.read_with(cx, |workspace, _| {
        assert!(workspace.machine_unreachable(Some(REMOTE)));
        assert!(!workspace.machine_unreachable(None));
        let dimmed = workspace
            .rail_items
            .iter()
            .filter(|item| {
                matches!(&item.item, crate::rail::Item::Session(card) if unscoped(&card.id).0.as_deref() == Some(REMOTE))
            })
            .all(|item| workspace.item_unreachable(&item.item));
        assert!(dimmed, "every row of the unreachable machine draws dimmed");
    });

    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    let restarted = open(&local, root.path(), cx);
    until(
        cx,
        "a restart shows the unreachable machine's saved rows",
        |cx| remote_rows(&restarted, cx) == listed,
    );
    assert!(restarted.read_with(cx, |restarted, _| {
        restarted.machine_unreachable(Some(REMOTE))
    }));

    let held = cx.read(|cx| {
        let mut held = BTreeMap::<String, Vec<(String, u64)>>::new();
        for row in workspace.read(cx).sessions.rows() {
            if unscoped(&row.id).0.as_deref() == Some(REMOTE) {
                held.entry(unscoped(&row.project_id).1)
                    .or_default()
                    .push((unscoped(&row.id).1, row.revision));
            }
        }
        held.values_mut().for_each(|rows| rows.sort());
        held
    });
    let projects = cx.read(|cx| {
        workspace
            .read(cx)
            .sessions
            .projects()
            .iter()
            .filter(|project| unscoped(&project.id).0.as_deref() == Some(REMOTE))
            .count()
    });
    let opened = frames.frames.lock().expect("wire frames").len();
    let reopens = || {
        frames.frames.lock().expect("wire frames")[opened..]
            .iter()
            .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
            .filter(|frame| frame["topic"] == "sessions.list" && frame["env"] == REMOTE)
            .collect::<Vec<_>>()
    };
    control.send(serde_json::json!({ "action": "hold", "topic": "sessions.list", "env": REMOTE }));
    control.call::<MachinesConnect>(machine());
    until(
        cx,
        "both workspaces reopen every kept list of the returning machine",
        |_| reopens().len() >= 2 * projects,
    );
    let gone = listed.last().expect("a kept row").clone();
    let (_, gone_raw) = unscoped(&gone);
    let gone_project = held
        .iter()
        .find(|(_, rows)| rows.iter().any(|(id, _)| *id == gone_raw))
        .map(|(project, _)| project.clone())
        .expect("the row's project");
    let bridge = Link::spawn(
        runtime.handle(),
        source.clone(),
        crate::app::client_options(),
    )
    .bridged(REMOTE);
    runtime.block_on(crate::support::flow::until_open(&bridge));
    runtime
        .block_on(bridge.request::<SessionsDelete>(SessionDeleteParams {
            project_id: gone_project,
            session_id: gone_raw,
            app: None,
        }))
        .expect("the row is deleted while the desktops' lists wait to reopen");
    control.send(serde_json::json!({ "action": "release", "topic": "sessions.list" }));
    for open in reopens() {
        let project = open["params"]["projectId"]
            .as_str()
            .expect("a list names its project");
        let mut known = open["params"]["known"]
            .as_array()
            .unwrap_or_else(|| {
                panic!("the reopen of {project} names the rows held from build mock: {open}")
            })
            .iter()
            .map(|row| {
                (
                    row["id"].as_str().expect("an id").to_owned(),
                    row["revision"].as_u64().expect("a revision"),
                )
            })
            .collect::<Vec<_>>();
        known.sort();
        assert_eq!(
            known,
            held.get(project).cloned().unwrap_or_default(),
            "the reopen of {project} names exactly the rows held"
        );
    }
    let left = listed
        .iter()
        .filter(|id| **id != gone)
        .cloned()
        .collect::<Vec<_>>();
    until(
        cx,
        "the row removed while the machine was away is gone from both rails",
        |cx| {
            remote_rows(&workspace, cx) == left
                && remote_rows(&restarted, cx) == left
                && !workspace.read(cx).machine_unreachable(Some(REMOTE))
                && !restarted.read(cx).machine_unreachable(Some(REMOTE))
        },
    );

    for open in [&workspace, &restarted] {
        open.update(cx, |open, cx| {
            let rows = open
                .machine_rows
                .iter()
                .filter(|row| row.environment_id != REMOTE)
                .cloned()
                .collect();
            open.set_machines(rows, cx);
        });
    }
    until(
        cx,
        "removing the machine clears its rows and its saved file",
        |cx| {
            remote_rows(&workspace, cx).is_empty()
                && remote_rows(&restarted, cx).is_empty()
                && !saved.exists()
        },
    );
}

fn saved_file(cx: &mut TestAppContext) -> PathBuf {
    cx.update(|cx| directory(cx))
        .expect("the settings runtime names the saved-lists directory")
        .join(format!("{REMOTE}.json"))
}

#[test]
fn a_sweep_in_one_namespace_leaves_the_other_namespaces_saved_lists() {
    let root = tempfile::tempdir().expect("scratch cache");
    let dev = saved_lists_directory(root.path(), true);
    let release = saved_lists_directory(root.path(), false);
    for directory in [&dev, &release] {
        let path = file(directory, REMOTE).expect("a plain environment id names a file");
        write(directory, &path, &saved("b1")).expect("written");
    }
    assert!(sweep(&dev, &HashSet::new()).is_empty());
    assert!(!file(&dev, REMOTE).expect("named").exists());
    assert!(
        file(&release, REMOTE).expect("named").exists(),
        "a development launch keeps the release namespace's saved lists"
    );
}

fn remote_row(revision: u64) -> HostSessionSummary {
    serde_json::from_value(serde_json::json!({
        "id": "s1", "projectId": "p1", "revision": revision, "status": "idle",
        "createdAt": 1, "updatedAt": 1, "title": "Streaming", "harness": "claude",
        "cwd": "/srv/app", "model": "claude:sonnet", "runtimeMode": "full-access"
    }))
    .expect("a summary")
}

#[gpui::test]
fn fifty_list_changes_in_one_window_are_written_once_and_a_removed_machine_stays_deleted(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = saved_file(cx);
    let workspace = cx.new(|cx| {
        Workspace::new(
            None,
            crate::device::DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    let project = workspace.update(cx, |workspace, cx| {
        let project = serde_json::from_value(
            serde_json::json!({ "id": "p1", "cwd": "/srv/app", "name": "app" }),
        )
        .expect("a project");
        workspace.set_projects(Some(REMOTE), vec![project], cx);
        workspace.sessions.projects()[0].id.clone()
    });
    let upsert = |revision| Feed::Sessions {
        project_id: project.clone(),
        step: Ok(Step::Event {
            data: SessionsListEvent::Upsert {
                session: Box::new(remote_row(revision)),
            },
            cursor: revision.to_string(),
        }),
    };
    let between = Duration::from_millis(30);
    for revision in 1..=50 {
        if revision > 1 {
            cx.executor().advance_clock(between);
        }
        workspace.update(cx, |workspace, cx| workspace.apply(upsert(revision), cx));
        cx.run_until_parked();
        assert!(!saved.exists(), "change {revision} is not written yet");
    }
    cx.executor()
        .advance_clock(DISK_WRITE_DELAY - between * 49 - Duration::from_millis(1));
    cx.run_until_parked();
    assert!(
        !saved.exists(),
        "nothing is written before the burst's deadline"
    );
    cx.executor().advance_clock(Duration::from_millis(1));
    cx.run_until_parked();
    let written = read(&saved)
        .expect("readable")
        .expect("written at the deadline");
    assert_eq!(
        written.lists[0].rows[0].revision, 50,
        "the one write holds the last change"
    );
    std::fs::remove_file(&saved).expect("removed to count further writes");
    cx.executor().advance_clock(DISK_WRITE_DELAY * 5);
    cx.run_until_parked();
    assert!(!saved.exists(), "the burst was written once");

    workspace.update(cx, |workspace, cx| workspace.apply(upsert(51), cx));
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    assert!(
        saved.exists(),
        "a later change is written after its own delay"
    );
    workspace.update(cx, |workspace, cx| {
        workspace.apply(upsert(52), cx);
        workspace.remote_lists.machines_listed = true;
        workspace.sync_remote_lists(&[], cx);
    });
    cx.run_until_parked();
    assert!(
        !saved.exists(),
        "removing the machine deletes its file at once"
    );
    cx.executor().advance_clock(DISK_WRITE_DELAY * 5);
    cx.run_until_parked();
    assert!(
        !saved.exists(),
        "the write that was due cannot bring the file back"
    );
    assert!(cx.read(|cx| remote_rows(&workspace, cx)).is_empty());
}

fn start_services(
    root: &Path,
    machines: &Entity<Machines>,
    runtime: &tokio::runtime::Runtime,
    cx: &mut TestAppContext,
) -> (FakeService, Entity<Peers>) {
    let fake = FakeService::default();
    cx.update(|cx| {
        crate::machine_services::start(
            machines,
            LocalHost::new(
                fake.ports(root, true, false),
                LocalPolicy::InstallOnConnect,
                runtime.handle().clone(),
            ),
            PeerPorts {
                store: PeerStore::new(root.join("peers.json"), Box::new(MemorySecrets::default())),
                key: DeviceKey::new(root.join("device-key")),
                app: "minicode",
            },
            PeerIdentity {
                name: "Synthetic desktop".into(),
                icon: None,
                updated_at: 0,
            },
            runtime.handle().clone(),
            cx,
        );
    });
    let peers = cx.read(|cx| {
        cx.global::<crate::machine_services::MachineServices>()
            .peers
            .clone()
    });
    (fake, peers)
}

fn a_removed_ssh_machine_leaves_the_rail_and_the_disk(
    root: &Path,
    machines: &Entity<Machines>,
    cx: &mut TestAppContext,
    before_removal: impl FnOnce(&mut TestAppContext),
) {
    let server = crate::support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let local = cx.update(|cx| Machine::local(machines.clone(), source, cx));
    let saved = saved_file(cx);
    let workspace = open(&local, root, cx);
    until(cx, "the SSH machine's rows are listed", |cx| {
        !remote_rows(&workspace, cx).is_empty()
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    until(cx, "the SSH machine's rows are saved", |_| saved.exists());
    before_removal(cx);
    assert!(
        saved.exists() && !cx.read(|cx| remote_rows(&workspace, cx)).is_empty(),
        "a machine still listed keeps its rows and file"
    );
    workspace.update(cx, |workspace, cx| {
        let rows = workspace
            .machine_rows
            .iter()
            .filter(|row| row.environment_id != REMOTE)
            .cloned()
            .collect();
        workspace.set_machines(rows, cx);
    });
    until(
        cx,
        "removing the SSH machine clears its rows and its saved file",
        |cx| remote_rows(&workspace, cx).is_empty() && !saved.exists(),
    );
}

#[gpui::test]
fn a_window_opened_after_an_empty_peer_list_loaded_clears_a_removed_machine(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("isolated data root");
    let runtime = minicode_connection::runtime().expect("mock runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let (_fake, peers) = start_services(root.path(), &machines, &runtime, cx);
    until(cx, "the empty peer list loads", |cx| peers.read(cx).loaded);
    assert!(peers.read_with(cx, |peers, _| peers.rows.is_empty()));
    a_removed_ssh_machine_leaves_the_rail_and_the_disk(root.path(), &machines, cx, |_| {});
}

#[gpui::test]
fn a_peer_store_that_loads_after_an_error_lets_a_removed_machine_clear(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("isolated data root");
    let runtime = minicode_connection::runtime().expect("mock runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let store = root.path().join("peers.json");
    std::fs::write(&store, b"{").expect("an unreadable peer store");
    let (_fake, peers) = start_services(root.path(), &machines, &runtime, cx);
    until(cx, "the unreadable peer store reports an error", |cx| {
        peers.read(cx).error.is_some()
    });
    assert!(!peers.read_with(cx, |peers, _| peers.loaded));
    a_removed_ssh_machine_leaves_the_rail_and_the_disk(root.path(), &machines, cx, |cx| {
        std::fs::remove_file(&store).expect("the peer store repaired");
        peers.update(cx, |peers, cx| peers.refresh(cx));
        until(cx, "the repaired peer store loads", |cx| {
            peers.read(cx).loaded
        });
        assert_eq!(
            peers.read_with(cx, |peers, _| peers.error.clone()),
            None,
            "a successful load clears the earlier load error"
        );
    });
}

#[derive(Clone, Copy)]
enum Lost {
    Upsert,
    Remove,
}

fn project_rows(workspace: &Workspace, project: &str) -> Vec<(String, u64)> {
    let mut rows = workspace
        .sessions
        .rows()
        .filter(|row| row.project_id == project)
        .map(|row| (unscoped(&row.id).1, row.revision))
        .collect::<Vec<_>>();
    rows.sort();
    rows
}

fn a_list_step_lost_with_its_route_is_not_named_when_the_list_reopens(
    lost: Lost,
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().expect("isolated data root");
    let runtime = minicode_connection::runtime().expect("mock runtime");
    let (options, frames) = crate::support::flow::observed(crate::app::client_options());
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let server = crate::support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let local = cx.update(|cx| Machine::local(machines.clone(), source.clone(), cx));
    let workspace = open(&local, root.path(), cx);
    until(cx, "the remote machine's rows are listed", |cx| {
        !remote_rows(&workspace, cx).is_empty()
    });
    let target = cx
        .read(|cx| remote_rows(&workspace, cx))
        .last()
        .expect("a remote row")
        .clone();
    let (project, held) = workspace.read_with(cx, |workspace, _| {
        let project = workspace
            .sessions
            .rows()
            .find(|row| row.id == target)
            .expect("the target row")
            .project_id
            .clone();
        let held = workspace.remote_lists.held[&project].clone();
        (project, held)
    });
    let (_, raw_project) = unscoped(&project);
    let (_, raw_target) = unscoped(&target);
    let before = held.rows().expect("the held rows")[&raw_target];
    let bridge = Link::spawn(
        runtime.handle(),
        source.clone(),
        crate::app::client_options(),
    )
    .bridged(REMOTE);
    runtime.block_on(crate::support::flow::until_open(&bridge));
    match lost {
        Lost::Upsert => {
            let params: SessionUpdateParams = serde_json::from_value(serde_json::json!({
                "projectId": raw_project, "sessionId": raw_target, "title": "Renamed while queued"
            }))
            .expect("update params");
            runtime
                .block_on(bridge.request::<SessionsUpdate>(params))
                .expect("the row is renamed");
        }
        Lost::Remove => {
            runtime
                .block_on(bridge.request::<SessionsDelete>(SessionDeleteParams {
                    project_id: raw_project.clone(),
                    session_id: raw_target.clone(),
                    app: None,
                }))
                .expect("the row is deleted");
        }
    }
    let delivered = || {
        let rows = held.rows().unwrap_or_default();
        match lost {
            Lost::Upsert => rows
                .get(&raw_target)
                .is_some_and(|revision| *revision > before),
            Lost::Remove => !rows.contains_key(&raw_target),
        }
    };
    runtime
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(10), async {
                while !delivered() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
        })
        .expect("the link delivers the step before the workspace applies it");

    let (rail, rows) = workspace.update(cx, |workspace, cx| {
        let rail = project_rows(workspace, &project);
        let rows = workspace.machine_rows.clone();
        let dropped = rows
            .iter()
            .cloned()
            .map(|mut row| {
                if row.environment_id == REMOTE {
                    row.connection = MachineConnection::Disconnected;
                    row.build = None;
                }
                row
            })
            .collect();
        workspace.set_machines(dropped, cx);
        assert!(!workspace.project_feeds.contains_key(&project));
        (rail, rows)
    });
    let opened = frames.frames.lock().expect("wire frames").len();
    workspace.update(cx, |workspace, cx| workspace.set_machines(rows, cx));
    let reopen = || {
        frames.frames.lock().expect("wire frames")[opened..]
            .iter()
            .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
            .find(|frame| {
                frame["topic"] == "sessions.list"
                    && frame["env"] == REMOTE
                    && frame["params"]["projectId"] == raw_project.as_str()
            })
    };
    until(cx, "the list reopens once its machine returns", |_| {
        reopen().is_some()
    });
    let reopened = reopen().expect("the reopen");
    if let Some(known) = reopened["params"]["known"].as_array() {
        let mut known = known
            .iter()
            .map(|row| {
                (
                    row["id"].as_str().expect("an id").to_owned(),
                    row["revision"].as_u64().expect("a revision"),
                )
            })
            .collect::<Vec<_>>();
        known.sort();
        assert_eq!(
            known, rail,
            "the reopen names exactly the rows the rail holds"
        );
    }
    let mut listed = bridge
        .subscribe::<SessionsListTopic>(SessionsListParams {
            project_id: raw_project.clone(),
            ..Default::default()
        })
        .expect("the daemon's list");
    let daemon = match runtime.block_on(listed.next()) {
        Some(Ok(Step::Snapshot {
            data: SessionsListSnapshot::List(rows),
            ..
        })) => {
            let mut rows = rows
                .into_iter()
                .map(|row| (row.id, row.revision))
                .collect::<Vec<_>>();
            rows.sort();
            rows
        }
        _ => panic!("the daemon lists the project in full"),
    };
    until(cx, "the rail holds the daemon's list", |cx| {
        project_rows(workspace.read(cx), &project) == daemon
    });
}

#[gpui::test]
fn an_upsert_lost_with_its_route_is_not_named_when_the_list_reopens(cx: &mut TestAppContext) {
    a_list_step_lost_with_its_route_is_not_named_when_the_list_reopens(Lost::Upsert, cx);
}

#[gpui::test]
fn a_remove_lost_with_its_route_is_not_named_when_the_list_reopens(cx: &mut TestAppContext) {
    a_list_step_lost_with_its_route_is_not_named_when_the_list_reopens(Lost::Remove, cx);
}

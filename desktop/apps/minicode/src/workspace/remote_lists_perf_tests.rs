use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, TestAppContext};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::history::{FoldersState, SessionFolder};
use minicode_connection::minicode_protocol::organization::PinsView;
use minicode_connection::minicode_protocol::sessions::{
    HostProject, HostSessionSummary, SessionsListEvent, SessionsListResume, SessionsListSnapshot,
};

use super::*;
use crate::sessions::Feed;

const PROJECTS: usize = 12;
const SESSIONS_PER_PROJECT: usize = 40;
const LOCAL_ENV_ID: &str = "synthetic-local-env";

fn realistic_projects(count: usize) -> Vec<HostProject> {
    (0..count)
        .map(|index| {
            serde_json::from_value(serde_json::json!({
                "id": format!("proj-{index:02}"),
                "cwd": format!("/synthetic/work/repo-{index:02}"),
                "repositoryKey": format!("repo-key-{index:02}"),
                "name": format!("repo-{index:02}"),
                "label": format!("Project {index:02}"),
                "icon": "code",
                "colorIndex": (index % 8) as u32
            }))
            .expect("synthetic project")
        })
        .collect()
}

fn realistic_row(project_index: usize, row_index: usize, revision: u64) -> HostSessionSummary {
    serde_json::from_value(serde_json::json!({
        "id": format!("sess-{project_index:02}-{row_index:03}"),
        "projectId": format!("proj-{project_index:02}"),
        "revision": revision,
        "runId": format!("run-{project_index:02}-{row_index:03}-{revision}"),
        "status": if row_index == 0 { "running" } else { "idle" },
        "createdAt": 1_765_000_000_000_i64 + (row_index as i64) * 60_000,
        "updatedAt": 1_765_500_000_000_i64 + (revision as i64) * 1_000,
        "archived": row_index >= 25,
        "title": format!("Synthetic session {project_index:02}-{row_index:03} investigating performance and storage layout"),
        "harness": "claude",
        "cwd": format!("/synthetic/work/repo-{project_index:02}/worktrees/task-{row_index:03}"),
        "model": "claude:sonnet-4-5",
        "modelSettings": { "effort": "high" },
        "runtimeMode": "full-access",
        "providerSessionId": format!("provider-{project_index:02}-{row_index:03}"),
        "branch": format!("feat/synthetic-branch-{row_index:03}"),
        "context": {
            "used": 42_000 + revision * 120,
            "window": 200_000
        },
        "latestTurn": {
            "runId": format!("run-{project_index:02}-{row_index:03}-{revision}"),
            "state": if row_index == 0 { "running" } else { "settled" },
            "startedAt": 1_765_500_000_000_i64,
            "endedAt": if row_index == 0 { serde_json::Value::Null } else { serde_json::json!(1_765_500_030_000_i64) }
        },
        "seenAt": 1_765_500_000_000_i64
    }))
    .expect("synthetic session summary")
}

fn realistic_folders(project_index: usize) -> Vec<SessionFolder> {
    vec![SessionFolder {
        id: format!("folder-{project_index:02}"),
        project_id: format!("proj-{project_index:02}"),
        name: "Active".into(),
        collapsed: false,
        sort: 1,
        color_index: Some(2),
        custom_color: None,
        session_ids: vec![
            format!("sess-{project_index:02}-000"),
            format!("sess-{project_index:02}-001"),
        ],
    }]
}

fn realistic_pins(project_index: usize) -> Vec<String> {
    vec![format!("sess-{project_index:02}-000")]
}

fn file_stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.ino(), meta.len()))
}

fn open_workspace(root: &Path, cx: &mut TestAppContext) -> Entity<Workspace> {
    cx.new(|cx| {
        Workspace::new(
            None,
            crate::device::DeviceSettings::load(root),
            None,
            None,
            false,
            cx,
        )
    })
}

fn seed_local_workspace(
    workspace: &Entity<Workspace>,
    projects_count: usize,
    sessions_per_project: usize,
    cx: &mut TestAppContext,
) {
    let projects = realistic_projects(projects_count);
    workspace.update(cx, |workspace, cx| {
        workspace.environment_id = Some(LOCAL_ENV_ID.into());
        workspace.apply(
            Feed::Projects {
                env: None,
                step: Ok(Step::Snapshot {
                    data: projects.clone(),
                    cursor: "p-1".into(),
                }),
            },
            cx,
        );
        for index in 0..projects_count {
            let project_id = format!("proj-{index:02}");
            let rows = (0..sessions_per_project)
                .map(|row| realistic_row(index, row, 1))
                .collect();
            workspace.apply(
                Feed::Sessions {
                    project_id: project_id.clone(),
                    step: Ok(Step::Snapshot {
                        data: SessionsListSnapshot::List(rows),
                        cursor: format!("s-{index}-1"),
                    }),
                },
                cx,
            );
            workspace.apply(
                Feed::Folders {
                    project_id: project_id.clone(),
                    step: Ok(Step::Snapshot {
                        data: FoldersState {
                            revision: 1,
                            folders: realistic_folders(index),
                        },
                        cursor: format!("f-{index}-1"),
                    }),
                },
                cx,
            );
            workspace.apply(
                Feed::Pins {
                    project_id,
                    step: Ok(Step::Snapshot {
                        data: PinsView {
                            project_id: format!("proj-{index:02}"),
                            session_ids: realistic_pins(index),
                        },
                        cursor: format!("pin-{index}-1"),
                    }),
                },
                cx,
            );
        }
    });
}

fn local_saved_path(cx: &mut TestAppContext) -> PathBuf {
    let dir = cx
        .update(|cx| directory(cx))
        .expect("saved lists directory");
    local_file(&dir)
}

#[gpui::test]
fn noop_reconnect_and_error_events_cause_zero_disk_rewrites(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = local_saved_path(cx);
    let workspace = open_workspace(root.path(), cx);
    seed_local_workspace(&workspace, PROJECTS, SESSIONS_PER_PROJECT, cx);
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    let initial = file_stamp(&saved).expect("initial local cache written");

    let projects = realistic_projects(PROJECTS);
    let mut writes = 0usize;
    let mut bytes_dirtied = 0u64;
    let mut last = initial;

    for round in 0..10 {
        workspace.update(cx, |workspace, cx| {
            workspace.apply(
                Feed::Projects {
                    env: None,
                    step: Ok(Step::Snapshot {
                        data: projects.clone(),
                        cursor: format!("p-noop-{round}"),
                    }),
                },
                cx,
            );
            for index in 0..PROJECTS {
                let project_id = format!("proj-{index:02}");
                workspace.apply(
                    Feed::Sessions {
                        project_id: project_id.clone(),
                        step: Ok(Step::Snapshot {
                            data: SessionsListSnapshot::Resume(SessionsListResume::Unchanged),
                            cursor: format!("s-unchanged-{round}"),
                        }),
                    },
                    cx,
                );
                workspace.apply(
                    Feed::Folders {
                        project_id: project_id.clone(),
                        step: Ok(Step::Snapshot {
                            data: FoldersState {
                                revision: 1,
                                folders: realistic_folders(index),
                            },
                            cursor: format!("f-noop-{round}"),
                        }),
                    },
                    cx,
                );
                workspace.apply(
                    Feed::Pins {
                        project_id: project_id.clone(),
                        step: Ok(Step::Snapshot {
                            data: PinsView {
                                project_id: project_id.clone(),
                                session_ids: realistic_pins(index),
                            },
                            cursor: format!("pin-noop-{round}"),
                        }),
                    },
                    cx,
                );
            }
            workspace.apply(
                Feed::Sessions {
                    project_id: "proj-00".into(),
                    step: Ok(Step::Event {
                        data: SessionsListEvent::Upsert {
                            session: Box::new(realistic_row(0, 0, 1)),
                        },
                        cursor: format!("u-noop-{round}"),
                    }),
                },
                cx,
            );
            workspace.apply(
                Feed::Sessions {
                    project_id: "proj-00".into(),
                    step: Ok(Step::Event {
                        data: SessionsListEvent::Remove {
                            session_id: "nonexistent-session".into(),
                        },
                        cursor: format!("r-noop-{round}"),
                    }),
                },
                cx,
            );
            workspace.apply(
                Feed::Sessions {
                    project_id: "proj-00".into(),
                    step: Err("transient error".into()),
                },
                cx,
            );
        });
        cx.executor().advance_clock(DISK_WRITE_DELAY);
        cx.run_until_parked();
        let current = file_stamp(&saved).expect("saved file stays present");
        if current.0 != last.0 {
            writes += 1;
            bytes_dirtied += current.1;
            last = current;
        }
    }

    assert_eq!(
        writes, 0,
        "no-op reconnect/error rounds must perform 0 disk writes, got {writes} writes ({bytes_dirtied} bytes)"
    );
}

#[gpui::test]
fn cold_startup_restored_local_lists_followed_by_identical_live_lists_causes_zero_disk_rewrites(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = local_saved_path(cx);
    {
        let first = open_workspace(root.path(), cx);
        seed_local_workspace(&first, PROJECTS, SESSIONS_PER_PROJECT, cx);
        cx.executor().advance_clock(DISK_WRITE_DELAY);
        cx.run_until_parked();
    }
    let initial = file_stamp(&saved).expect("seed local cache written");

    let ahead = super::super::local_lists::read_ahead(root.path()).expect("read ahead");
    cx.update(|cx| cx.set_global(ahead));
    let restarted = open_workspace(root.path(), cx);
    cx.run_until_parked();

    let projects = realistic_projects(PROJECTS);
    restarted.update(cx, |workspace, cx| {
        workspace.environment_id = Some(LOCAL_ENV_ID.into());
        workspace.apply(
            Feed::Projects {
                env: None,
                step: Ok(Step::Snapshot {
                    data: projects,
                    cursor: "p-live".into(),
                }),
            },
            cx,
        );
        for index in 0..PROJECTS {
            let project_id = format!("proj-{index:02}");
            workspace.apply(
                Feed::Sessions {
                    project_id: project_id.clone(),
                    step: Ok(Step::Snapshot {
                        data: SessionsListSnapshot::Resume(SessionsListResume::Unchanged),
                        cursor: format!("s-live-{index}"),
                    }),
                },
                cx,
            );
            workspace.apply(
                Feed::Folders {
                    project_id: project_id.clone(),
                    step: Ok(Step::Snapshot {
                        data: FoldersState {
                            revision: 1,
                            folders: realistic_folders(index),
                        },
                        cursor: format!("f-live-{index}"),
                    }),
                },
                cx,
            );
            workspace.apply(
                Feed::Pins {
                    project_id: project_id.clone(),
                    step: Ok(Step::Snapshot {
                        data: PinsView {
                            project_id,
                            session_ids: realistic_pins(index),
                        },
                        cursor: format!("pin-live-{index}"),
                    }),
                },
                cx,
            );
        }
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY * 3);
    cx.run_until_parked();

    let after = file_stamp(&saved).expect("saved file stays present");
    assert_eq!(
        after.0, initial.0,
        "cold startup whose live lists match .local.json must not rewrite disk"
    );
}

#[gpui::test]
fn reverted_change_within_batch_window_causes_zero_disk_rewrites(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = local_saved_path(cx);
    let workspace = open_workspace(root.path(), cx);
    seed_local_workspace(&workspace, PROJECTS, SESSIONS_PER_PROJECT, cx);
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    let initial = file_stamp(&saved).expect("initial local cache written");

    let original = realistic_row(0, 0, 1);
    let mut temporary = original.clone();
    temporary.title = "Temporary title".into();
    workspace.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Sessions {
                project_id: "proj-00".into(),
                step: Ok(Step::Event {
                    data: SessionsListEvent::Upsert {
                        session: Box::new(temporary),
                    },
                    cursor: "temp".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(Duration::from_millis(200));
    workspace.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Sessions {
                project_id: "proj-00".into(),
                step: Ok(Step::Event {
                    data: SessionsListEvent::Upsert {
                        session: Box::new(original),
                    },
                    cursor: "revert".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY * 2);
    cx.run_until_parked();

    let after = file_stamp(&saved).expect("saved file stays present");
    assert_eq!(
        after.0, initial.0,
        "a change that reverts before the batch deadline must not dirty disk"
    );
}

#[gpui::test]
fn multiple_windows_sharing_one_cache_deduplicate_sustained_writes(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = local_saved_path(cx);
    let first = open_workspace(root.path(), cx);
    let second = open_workspace(root.path(), cx);
    seed_local_workspace(&first, PROJECTS, SESSIONS_PER_PROJECT, cx);
    seed_local_workspace(&second, PROJECTS, SESSIONS_PER_PROJECT, cx);
    cx.executor().advance_clock(DISK_WRITE_DELAY * 2);
    cx.run_until_parked();

    let mut last = file_stamp(&saved).expect("initial cache written");
    let mut writes = 0usize;
    let mut bytes_dirtied = 0u64;

    for revision in 2..=11 {
        let row = realistic_row(0, 0, revision);
        let event = || Feed::Sessions {
            project_id: "proj-00".into(),
            step: Ok(Step::Event {
                data: SessionsListEvent::Upsert {
                    session: Box::new(row.clone()),
                },
                cursor: format!("rev-{revision}"),
            }),
        };
        first.update(cx, |workspace, cx| workspace.apply(event(), cx));
        cx.executor().advance_clock(Duration::from_millis(100));
        second.update(cx, |workspace, cx| workspace.apply(event(), cx));
        cx.executor()
            .advance_clock(DISK_WRITE_DELAY - Duration::from_millis(100));
        cx.run_until_parked();
        let after_first = file_stamp(&saved).expect("saved file present");
        if after_first.0 != last.0 {
            writes += 1;
            bytes_dirtied += after_first.1;
            last = after_first;
        }
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        let after_second = file_stamp(&saved).expect("saved file present");
        if after_second.0 != last.0 {
            writes += 1;
            bytes_dirtied += after_second.1;
            last = after_second;
        }
    }

    let restored = read_kept(&saved)
        .expect("readable")
        .expect("present on disk");
    assert_eq!(restored.lists[0].rows[0].revision, 11);
    assert_eq!(
        writes, 10,
        "two windows seeing the same 10 changes must perform 10 disk writes, not {writes} ({bytes_dirtied} bytes)"
    );
}

#[gpui::test]
fn borrowed_encode_matches_owned_saved_lists_byte_for_byte(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let workspace = open_workspace(root.path(), cx);
    seed_local_workspace(&workspace, 3, 5, cx);
    workspace.update(cx, |workspace, cx| {
        workspace.remote_lists.held.insert(
            "proj-00".into(),
            HeldSessions::seeded(
                Some(LOCAL_ENV_ID.into()),
                Some("build-local-1".into()),
                [("sess-00-000".into(), 1)],
            ),
        );
        let remote_projects = realistic_projects(2);
        workspace.set_projects(Some("remote-a"), remote_projects, cx);
        let scoped_proj = workspace
            .sessions
            .projects()
            .iter()
            .find(|project| project.env.as_deref() == Some("remote-a"))
            .expect("remote project")
            .id
            .clone();
        workspace.remote_lists.held.insert(
            scoped_proj.clone(),
            HeldSessions::seeded(Some("remote-a".into()), Some("build-remote-1".into()), []),
        );
        workspace.apply(
            Feed::Sessions {
                project_id: scoped_proj.clone(),
                step: Ok(Step::Snapshot {
                    data: SessionsListSnapshot::List(vec![realistic_row(0, 0, 7)]),
                    cursor: "r-1".into(),
                }),
            },
            cx,
        );
        workspace.apply(
            Feed::Folders {
                project_id: scoped_proj.clone(),
                step: Ok(Step::Snapshot {
                    data: FoldersState {
                        revision: 1,
                        folders: realistic_folders(0),
                    },
                    cursor: "rf-1".into(),
                }),
            },
            cx,
        );
        workspace.apply(
            Feed::Pins {
                project_id: scoped_proj,
                step: Ok(Step::Snapshot {
                    data: PinsView {
                        project_id: "proj-00".into(),
                        session_ids: realistic_pins(0),
                    },
                    cursor: "rp-1".into(),
                }),
            },
            cx,
        );
    });

    for env in [LOCAL_KEY, "remote-a"] {
        workspace.read_with(cx, |workspace, _| {
            let saved = workspace.saved_lists(env);
            let owned = serde_json::to_vec(&saved).expect("owned json");
            let mut writer = index::HashingWriter::with_capacity(owned.len());
            serde_json::to_writer(&mut writer, &saved).expect("hashing json");
            let (hashed, fp) = writer.finish();
            assert_eq!(hashed, owned);
            assert_eq!(fp, fingerprint(&owned));
        });
    }
}

#[gpui::test]
fn a_committed_b_in_flight_then_latest_a_resaves_a_instead_of_stranding_b(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = local_saved_path(cx);
    let win_b = open_workspace(root.path(), cx);
    let win_a = open_workspace(root.path(), cx);
    seed_local_workspace(&win_b, 2, 4, cx);
    seed_local_workspace(&win_a, 2, 4, cx);
    cx.executor().advance_clock(DISK_WRITE_DELAY * 2);
    cx.run_until_parked();
    let fp_a = fingerprint(&std::fs::read(&saved).expect("committed A"));

    let mut row_b = realistic_row(0, 0, 2);
    row_b.title = "State B".into();
    win_b.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Sessions {
                project_id: "proj-00".into(),
                step: Ok(Step::Event {
                    data: SessionsListEvent::Upsert {
                        session: Box::new(row_b.clone()),
                    },
                    cursor: "b".into(),
                }),
            },
            cx,
        );
    });
    let bytes_b = win_b.read_with(cx, |workspace, _| {
        serde_json::to_vec(&workspace.saved_lists(LOCAL_KEY)).expect("encode B")
    });
    let fp_b = fingerprint(&bytes_b);
    assert_ne!(fp_a, fp_b);

    let write_id_b = cx.update(|cx| {
        match cx
            .default_global::<SavedListsIndex>()
            .claim_slot(saved.clone())
        {
            index::SlotClaim::Claimed { write_id, .. } => write_id,
            _ => panic!("B must claim in-flight slot"),
        }
    });

    win_a.update(cx, |workspace, cx| {
        workspace.save_remote_lists(LOCAL_KEY, cx);
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    assert!(
        win_a.read_with(cx, |workspace, _| workspace
            .remote_lists
            .due
            .contains_key(LOCAL_KEY)),
        "latest A arriving while B is in flight must defer instead of skipping on last_written==A"
    );

    let dir = saved.parent().expect("dir").to_path_buf();
    index::write_bytes(&dir, &saved, &bytes_b).expect("B finishes writing");
    cx.update(|cx| {
        assert!(cx.default_global::<SavedListsIndex>().finish_write(
            &saved,
            write_id_b,
            Some(fp_b),
            true
        ));
    });
    assert_eq!(
        read_kept(&saved).expect("read").expect("saved").lists[0].rows[0].revision,
        2
    );

    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    let final_saved = read_kept(&saved).expect("read").expect("saved");
    assert_eq!(
        final_saved.lists[0].rows[0].revision, 1,
        "deferred latest A must overwrite stale B once B finishes"
    );
}

#[gpui::test]
fn dropping_originating_workspace_during_in_flight_write_does_not_stick_index(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = local_saved_path(cx);
    {
        let ephemeral = open_workspace(root.path(), cx);
        seed_local_workspace(&ephemeral, 2, 4, cx);
        cx.executor().advance_clock(DISK_WRITE_DELAY);
        drop(ephemeral);
    }
    cx.run_until_parked();
    assert!(
        cx.read(|cx| {
            cx.try_global::<SavedListsIndex>()
                .is_none_or(|index| !index.has_in_flight(&saved))
        }),
        "dropping the originating workspace must never leave SavedListsIndex stuck in-flight"
    );

    let reopened = open_workspace(root.path(), cx);
    seed_local_workspace(&reopened, 2, 4, cx);
    reopened.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Sessions {
                project_id: "proj-00".into(),
                step: Ok(Step::Event {
                    data: SessionsListEvent::Upsert {
                        session: Box::new(realistic_row(0, 0, 9)),
                    },
                    cursor: "after-reopen".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    let parsed = read_kept(&saved).expect("read").expect("saved");
    assert_eq!(parsed.lists[0].rows[0].revision, 9);
}

#[gpui::test]
fn forgetting_machine_removes_index_entry_and_blocks_stale_write_resurrection(
    cx: &mut TestAppContext,
) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let dir = cx.update(|cx| directory(cx)).expect("dir");
    let path = file(&dir, "remote-gone").expect("path");
    let workspace = open_workspace(root.path(), cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_projects(Some("remote-gone"), realistic_projects(1), cx);
        let project_id = workspace.sessions.projects()[0].id.clone();
        workspace.apply(
            Feed::Sessions {
                project_id,
                step: Ok(Step::Snapshot {
                    data: SessionsListSnapshot::List(vec![realistic_row(0, 0, 1)]),
                    cursor: "g-1".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    assert!(path.exists());
    assert!(cx.read(|cx| cx.global::<SavedListsIndex>().has_entry(&path)));

    let stale_fp = fingerprint(b"stale-payload");
    let stale_id = cx.update(|cx| {
        match cx
            .default_global::<SavedListsIndex>()
            .claim_slot(path.clone())
        {
            index::SlotClaim::Claimed { write_id, .. } => write_id,
            _ => panic!("claim stale write"),
        }
    });
    workspace.update(cx, |workspace, cx| {
        workspace.forget_remote_lists("remote-gone", &dir, cx);
    });
    cx.run_until_parked();
    assert!(
        cx.read(|cx| !cx.global::<SavedListsIndex>().has_entry(&path)),
        "forgetting a machine must drop its path entry instead of retaining stale fingerprints"
    );
    assert!(
        cx.update(|cx| !cx.default_global::<SavedListsIndex>().finish_write(
            &path,
            stale_id,
            Some(stale_fp),
            true
        )),
        "a stale in-flight write completing after forget must be rejected"
    );
    assert!(!path.exists());
}

#[gpui::test]
fn build_and_environment_id_changes_still_trigger_disk_save(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = local_saved_path(cx);
    let workspace = open_workspace(root.path(), cx);
    seed_local_workspace(&workspace, 2, 2, cx);
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    let initial = file_stamp(&saved).expect("initial local cache");

    workspace.update(cx, |workspace, cx| {
        workspace.environment_id = Some("updated-local-env".into());
        workspace.apply(
            Feed::Projects {
                env: None,
                step: Ok(Step::Snapshot {
                    data: realistic_projects(2),
                    cursor: "env-change".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    let after_env = file_stamp(&saved).expect("updated cache after env change");
    assert_ne!(after_env.0, initial.0, "environment_id change must write");
    let parsed = read_kept(&saved).expect("readable").expect("saved");
    assert_eq!(parsed.environment_id.as_deref(), Some("updated-local-env"));

    workspace.update(cx, |workspace, cx| {
        let held = HeldSessions::default();
        let mut reopen = held.reopening(
            minicode_connection::minicode_protocol::sessions::SessionsListParams {
                project_id: "proj-00".into(),
                ..Default::default()
            },
        );
        let _ = minicode_connection::link::Reopen::params(
            &mut reopen,
            workspace.environment_id.as_deref(),
            Some("build-next"),
        );
        let snapshot = Step::Snapshot {
            data: SessionsListSnapshot::List(vec![realistic_row(0, 0, 1), realistic_row(0, 1, 1)]),
            cursor: "build-change".into(),
        };
        minicode_connection::link::Reopen::delivered(&mut reopen, &snapshot);
        workspace.remote_lists.held.insert("proj-00".into(), held);
        workspace.apply(
            Feed::Sessions {
                project_id: "proj-00".into(),
                step: Ok(snapshot),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    let after_build = file_stamp(&saved).expect("updated cache after build change");
    assert_ne!(
        after_build.0, after_env.0,
        "HeldSessions build change must write even when rows are unchanged"
    );
    let parsed = read_kept(&saved).expect("readable").expect("saved");
    assert_eq!(parsed.lists[0].build.as_deref(), Some("build-next"));
}

#[gpui::test]
fn failed_write_clears_cached_fingerprint_and_retries_only_on_next_change(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = local_saved_path(cx);
    let workspace = open_workspace(root.path(), cx);
    seed_local_workspace(&workspace, 1, 2, cx);
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    assert!(saved.exists());

    std::fs::remove_file(&saved).expect("remove saved file");
    std::fs::create_dir(&saved).expect("obstruct rename target with directory");
    workspace.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Sessions {
                project_id: "proj-00".into(),
                step: Ok(Step::Event {
                    data: SessionsListEvent::Upsert {
                        session: Box::new(realistic_row(0, 0, 2)),
                    },
                    cursor: "fail-write".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(
            workspace.cards.action_keys(cx),
            ["save-remote-lists-.local"]
        );
    });

    std::fs::remove_dir(&saved).expect("clear obstruction");
    cx.executor().advance_clock(DISK_WRITE_DELAY * 5);
    cx.run_until_parked();
    assert!(
        !saved.exists(),
        "a failed write must not spin-retry before the next change"
    );

    workspace.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Sessions {
                project_id: "proj-00".into(),
                step: Ok(Step::Event {
                    data: SessionsListEvent::Upsert {
                        session: Box::new(realistic_row(0, 0, 3)),
                    },
                    cursor: "recover-write".into(),
                }),
            },
            cx,
        );
    });
    cx.executor().advance_clock(DISK_WRITE_DELAY);
    cx.run_until_parked();
    assert!(saved.exists(), "next real change writes and recovers");
    workspace.read_with(cx, |workspace, cx| {
        assert!(workspace.cards.action_keys(cx).is_empty());
    });
    let parsed = read_kept(&saved).expect("readable").expect("saved");
    assert_eq!(parsed.lists[0].rows[0].revision, 3);
}

#[gpui::test]
#[ignore = "optimized saved-lists measurement probe; run with --release --ignored --nocapture"]
fn saved_lists_measurement_probe(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("isolated data root");
    cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
    let saved = local_saved_path(cx);
    let dir = saved.parent().expect("parent dir").to_path_buf();

    for (projects, per_project) in [(PROJECTS, SESSIONS_PER_PROJECT), (20, 60)] {
        let workspace = open_workspace(root.path(), cx);
        seed_local_workspace(&workspace, projects, per_project, cx);

        let mut ui_prepare_us = Vec::with_capacity(40);
        let mut old_bg_us = Vec::with_capacity(40);
        let mut new_bg_us = Vec::with_capacity(40);
        let mut payload_bytes = 0usize;

        let init = workspace.read_with(cx, |workspace, _| {
            serde_json::to_vec(&workspace.saved_lists(LOCAL_KEY)).expect("init")
        });
        index::write_bytes(&dir, &saved, &init).expect("seed disk");

        let mut patched_same_len = 0usize;
        for step in 0..40_u64 {
            let rev = 100 + step;
            workspace.update(cx, |workspace, cx| {
                workspace.apply(
                    Feed::Sessions {
                        project_id: "proj-00".into(),
                        step: Ok(Step::Event {
                            data: SessionsListEvent::Upsert {
                                session: Box::new(realistic_row(0, 0, rev)),
                            },
                            cursor: format!("bench-{rev}"),
                        }),
                    },
                    cx,
                );
            });

            let t_ui = Instant::now();
            let snapshot_old =
                workspace.read_with(cx, |workspace, _| workspace.saved_lists(LOCAL_KEY));
            ui_prepare_us.push(t_ui.elapsed().as_micros());

            let t_old = Instant::now();
            let old_path = dir.join(format!("old-{projects}.json"));
            let encoded = serde_json::to_vec(&snapshot_old).expect("owned encode");
            payload_bytes = encoded.len();
            let tmp = old_path.with_extension(format!("json.{rev}.tmp"));
            std::fs::write(&tmp, &encoded).expect("old write");
            std::fs::rename(&tmp, &old_path).expect("old rename");
            drop(snapshot_old);
            old_bg_us.push(t_old.elapsed().as_micros());

            let snapshot_new =
                workspace.read_with(cx, |workspace, _| workspace.saved_lists(LOCAL_KEY));
            let t_new = Instant::now();
            let mut writer = index::HashingWriter::with_capacity(payload_bytes + 1_024);
            serde_json::to_writer(&mut writer, &snapshot_new).expect("hashing encode");
            drop(snapshot_new);
            let (hashed, _fp) = writer.finish();
            let patched = index::write_bytes(&dir, &saved, &hashed).expect("clone patch write");
            new_bg_us.push(t_new.elapsed().as_micros());
            if step > 0 {
                patched_same_len += patched;
            }
            if step == 39 {
                assert_eq!(std::fs::read(&saved).expect("verify"), hashed);
            }
        }

        ui_prepare_us.sort_unstable();
        old_bg_us.sort_unstable();
        new_bg_us.sort_unstable();
        let avg_patched = patched_same_len / 39;
        eprintln!(
            "PROBE_PAIRED rows={} payload_bytes={payload_bytes} \
             ui_prepare_p50_us={} ui_prepare_p95_us={} \
             old_bg_p50_us={} new_bg_p50_us={} avg_patched_bytes={avg_patched}",
            projects * per_project,
            ui_prepare_us[20],
            ui_prepare_us[38],
            old_bg_us[20],
            new_bg_us[20],
        );
    }
}

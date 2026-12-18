use gpui::TestAppContext;

use super::*;
use crate::device::WriteFailure;
use crate::settings::flow_tests::{Fixture, until};

const GIB: u64 = 1 << 30;

fn storage(level: StorageLevel, available: u64) -> Option<MachineStorage> {
    Some(MachineStorage {
        level,
        available_bytes: available,
        total_bytes: 926 * GIB,
        low_bytes: 25 * GIB,
        critical_bytes: 2 * GIB,
    })
}

fn shown(fixture: &Fixture, cx: &mut TestAppContext) -> Vec<(StorageLevel, String, bool)> {
    fixture.workspace().read_with(cx, |workspace, cx| {
        workspace
            .storage_notices(cx)
            .into_iter()
            .map(|(_, _, notice)| (notice.level, notice.detail, notice.dismissible))
            .collect()
    })
}

fn local(fixture: &Fixture, cx: &mut TestAppContext) -> String {
    until(cx, "the local machine is identified", |cx| {
        fixture.workspace().read(cx).environment_id.is_some()
    });
    fixture.workspace().read_with(cx, |workspace, _| {
        workspace
            .environment_id
            .clone()
            .expect("a synthetic machine id")
    })
}

#[gpui::test]
fn a_low_disk_warns_until_dismissed_for_that_boot_and_a_full_one_cannot_be_dismissed(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let machine = local(&fixture, cx);
    let note = |boot: &str, storage: Option<MachineStorage>, cx: &mut TestAppContext| {
        fixture.workspace().update(cx, |workspace, cx| {
            workspace.note_storage(&machine, boot.into(), storage, cx)
        });
    };
    note("boot-1", storage(StorageLevel::Ok, 300 * GIB), cx);
    assert!(shown(&fixture, cx).is_empty());

    note("boot-1", storage(StorageLevel::Low, 18 * GIB), cx);
    assert_eq!(
        shown(&fixture, cx),
        [(
            StorageLevel::Low,
            "18 GB free of 926 GB. New worktrees and automation runs pause below 2 GB. Free space before then."
                .to_owned(),
            true
        )]
    );
    fixture.workspace().update(cx, |workspace, cx| {
        let (_, key, _) = workspace.storage_notices(cx).remove(0);
        cx.default_global::<DismissedDisks>().0.insert(key);
    });
    assert!(shown(&fixture, cx).is_empty(), "dismissed for this boot");
    note("boot-1", storage(StorageLevel::Low, 17 * GIB), cx);
    assert!(
        shown(&fixture, cx).is_empty(),
        "still dismissed for this boot"
    );

    note("boot-1", storage(StorageLevel::Critical, GIB), cx);
    assert_eq!(
        shown(&fixture, cx),
        [(
            StorageLevel::Critical,
            "1 GB free of 926 GB. New worktrees and automation runs are paused below 2 GB. Free space to continue."
                .to_owned(),
            false
        )]
    );
    note("boot-2", storage(StorageLevel::Low, 17 * GIB), cx);
    assert_eq!(shown(&fixture, cx).len(), 1, "a new boot warns again");
    note("boot-2", storage(StorageLevel::Ok, 40 * GIB), cx);
    assert!(shown(&fixture, cx).is_empty(), "cleared once space is free");
    note("boot-2", None, cx);
    assert!(
        shown(&fixture, cx).is_empty(),
        "an unknown level shows nothing"
    );
}

#[gpui::test]
fn a_storage_full_cache_write_raises_the_disk_notice_not_a_sidebar_problem(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let path = std::path::Path::new("/scratch/remote-lists/env.json");
    let full = WriteFailure::from(std::io::Error::from_raw_os_error(28));
    assert!(full.storage_full, "ENOSPC is known by its kind");
    fixture.workspace().update(cx, |workspace, cx| {
        workspace.wrote_remote_lists("env", path, Err(full), cx);
    });
    fixture.workspace().read_with(cx, |workspace, cx| {
        assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
        assert_eq!(workspace.cards.action_keys(cx), [STORAGE_DEVICE]);
    });
    fixture.workspace().update(cx, |workspace, cx| {
        workspace.wrote_remote_lists("env", path, Ok(()), cx);
    });
    fixture.workspace().read_with(cx, |workspace, cx| {
        assert!(workspace.cards.action_keys(cx).is_empty());
    });
}

#[gpui::test]
fn another_save_failure_is_a_keyed_notice_cleared_by_the_next_success(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let path = std::path::Path::new("/scratch/remote-lists/env.json");
    let denied = || WriteFailure::from(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    assert!(!denied().storage_full);
    fixture.workspace().update(cx, |workspace, cx| {
        workspace.wrote_remote_lists("env", path, Err(denied()), cx);
        workspace.wrote_remote_lists("env", path, Err(denied()), cx);
    });
    fixture.workspace().read_with(cx, |workspace, cx| {
        assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
        assert_eq!(workspace.cards.action_keys(cx), ["save-remote-lists-env"]);
    });
    fixture.workspace().update(cx, |workspace, cx| {
        workspace.wrote_remote_lists("env", path, Ok(()), cx);
    });
    fixture.workspace().read_with(cx, |workspace, cx| {
        assert!(workspace.cards.action_keys(cx).is_empty());
    });
}

#[gpui::test]
fn a_device_settings_save_failure_is_a_keyed_notice_cleared_by_the_next_save(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let root = tempfile::tempdir().expect("an isolated device settings folder");
    let blocked = root.path().join(crate::device::FILE);
    std::fs::create_dir(&blocked).expect("block the synthetic rename destination");
    fixture.workspace().update(cx, |workspace, cx| {
        workspace.settings = crate::device::DeviceSettings::load(root.path());
        workspace.toggle_project_rail(cx);
    });
    fixture.workspace().read_with(cx, |workspace, cx| {
        assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
        assert_eq!(workspace.cards.action_keys(cx), [DEVICE_SETTINGS]);
    });
    std::fs::remove_dir(&blocked).expect("unblock the synthetic destination");
    fixture.workspace().update(cx, |workspace, cx| {
        workspace.toggle_project_rail(cx);
    });
    fixture.workspace().read_with(cx, |workspace, cx| {
        assert!(workspace.cards.action_keys(cx).is_empty());
    });
}

#[gpui::test]
fn a_full_disk_on_a_device_settings_save_raises_the_one_disk_notice(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let full = WriteFailure::from(std::io::Error::from_raw_os_error(28));
    assert!(full.storage_full, "ENOSPC is known by its kind");
    fixture.workspace().update(cx, |workspace, cx| {
        workspace.device_saved(Err(full), cx);
    });
    fixture.workspace().read_with(cx, |workspace, cx| {
        assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
        assert_eq!(workspace.cards.action_keys(cx), [STORAGE_DEVICE]);
    });
    fixture.workspace().update(cx, |workspace, cx| {
        workspace.device_saved(Ok(()), cx);
    });
    fixture.workspace().read_with(cx, |workspace, cx| {
        assert!(workspace.cards.action_keys(cx).is_empty());
    });
}

#[gpui::test]
fn removing_a_machine_drops_its_full_save_from_the_disk_notice(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let directory = tempfile::tempdir().expect("an isolated saved lists folder");
    let path = directory.path().join("env.json");
    fixture.workspace().update(cx, |workspace, cx| {
        let full = WriteFailure::from(std::io::Error::from_raw_os_error(28));
        workspace.wrote_remote_lists("env", &path, Err(full), cx);
    });
    fixture.workspace().read_with(cx, |workspace, cx| {
        assert_eq!(workspace.cards.action_keys(cx), [STORAGE_DEVICE]);
    });
    fixture.workspace().update(cx, |workspace, cx| {
        workspace.forget_remote_lists("env", directory.path(), cx);
    });
    cx.run_until_parked();
    fixture.workspace().read_with(cx, |workspace, cx| {
        assert!(workspace.cards.action_keys(cx).is_empty());
        assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
    });
}

#[test]
fn a_new_reading_redraws_only_when_the_shown_notice_changes() {
    let mut disks = Disks::default();
    assert!(disks.note("m", "boot-1".into(), storage(StorageLevel::Ok, 300 * GIB)));
    assert!(!disks.note("m", "boot-1".into(), storage(StorageLevel::Ok, 299 * GIB)));
    assert!(disks.note("m", "boot-1".into(), storage(StorageLevel::Low, 18 * GIB)));
    assert!(disks.note("m", "boot-1".into(), storage(StorageLevel::Low, 17 * GIB)));
    assert!(disks.note("m", "boot-2".into(), storage(StorageLevel::Low, 17 * GIB)));
}

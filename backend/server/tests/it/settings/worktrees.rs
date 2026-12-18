use super::open_store;
use minicode_kernel::Clock;
use minicode_protocol::settings::{BranchNamingMode, SettingChange, WorktreeKeepWhen};
use minicode_runtime::settings::SettingsService;

#[tokio::test]
async fn worktree_policies_round_trip_across_restart_without_changing_another_machine() {
    let first_root = tempfile::tempdir().unwrap();
    let second_root = tempfile::tempdir().unwrap();
    let store = open_store(first_root.path());
    let first = SettingsService::new(store.clone(), Clock::system(), crate::support::known_ids());
    let second = SettingsService::new(
        open_store(second_root.path()),
        Clock::system(),
        crate::support::known_ids(),
    );
    let defaults = first.snapshot().await.unwrap();
    assert_eq!(
        defaults.worktrees_branch_naming_mode,
        BranchNamingMode::Static
    );
    assert_eq!(defaults.worktrees_branch_prefix, "mc");
    assert_eq!(
        defaults.worktrees_keep_local_changes,
        WorktreeKeepWhen::UncommittedChanges
    );
    assert!(defaults.worktrees_keep_unpushed);
    assert!(
        !defaults.worktrees_delete_with_session
            && !defaults.worktrees_delete_merged
            && !defaults.worktrees_delete_unchanged
    );
    assert_eq!(defaults.worktrees_inactive_days, None);
    assert_eq!(defaults.worktrees_settled_days, None);
    let (_, mut updates) = first.subscribe().await.unwrap();
    let changes = vec![
        SettingChange::WorktreesBranchNamingMode(BranchNamingMode::Custom),
        SettingChange::WorktreesBranchPrefix("team/mc/".into()),
        SettingChange::WorktreesBranchInstructions("Use ENG-42".into()),
        SettingChange::WorktreesDeleteWithSession(true),
        SettingChange::WorktreesDeleteMerged(true),
        SettingChange::WorktreesInactiveDays(Some(3650)),
        SettingChange::WorktreesSettledDays(Some(0)),
        SettingChange::WorktreesDeleteUnchanged(true),
        SettingChange::WorktreesKeepLocalChanges(WorktreeKeepWhen::AnyLocalFiles),
        SettingChange::WorktreesKeepUnpushed(false),
    ];
    for change in &changes {
        let saved = first.set(change.clone()).await.unwrap();
        assert_eq!(&saved.saved, change);
        assert_eq!(
            first.get(change.key()).await.unwrap(),
            change.value().unwrap()
        );
    }
    assert!(updates.has_changed().unwrap());
    let item = updates.borrow_and_update().clone();
    let state: minicode_protocol::settings::SettingsState =
        serde_json::from_value(item.data.to_value()).unwrap();
    assert_eq!(state.revision, 10);
    assert_eq!(second.snapshot().await.unwrap(), defaults);
    drop(first);
    store.close().await.unwrap();
    let reopened = SettingsService::new(
        open_store(first_root.path()),
        Clock::system(),
        crate::support::known_ids(),
    );
    for change in &changes {
        assert_eq!(
            reopened.get(change.key()).await.unwrap(),
            change.value().unwrap()
        );
    }
    assert!(
        reopened
            .set(SettingChange::WorktreesInactiveDays(Some(0)))
            .await
            .is_err()
    );
    assert!(
        reopened
            .set(SettingChange::WorktreesSettledDays(Some(3651)))
            .await
            .is_err()
    );
    assert!(
        reopened
            .set(SettingChange::WorktreesKeepLocalChanges(
                WorktreeKeepWhen::Unknown
            ))
            .await
            .is_err()
    );
}

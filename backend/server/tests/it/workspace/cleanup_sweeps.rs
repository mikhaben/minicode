use super::cleanup::{CLEANUP_WAITS, Lane, next_wake};
use crate::sessions::{fields, user};
use crate::support::logs::Captured;
use crate::support::pause::{reached, release, release_each, run_alone};
use minicode_kernel::SessionId;
use minicode_protocol::AppId;
use minicode_protocol::settings::{SettingChange, WorktreeKeepWhen};
use minicode_protocol::worktrees::WorktreeCleanup;
use minicode_sessions::metadata::SessionPatch;
use minicode_sessions::store::SaveEvent;
use std::path::Path;

const TRANSCRIPT_PROBE: &str = "MINICODE_CLEANUP_TRANSCRIPT_PROBE";
const BURST_PROBE: &str = "MINICODE_CLEANUP_BURST_PROBE";
const REFUSED_PROBE: &str = "MINICODE_CLEANUP_REFUSED_PROBE";
const AFTER_JOURNAL: &str = "workspace.remove.after_journal";

impl Lane {
    async fn idle_session(&self, id: &str) {
        let mut value = self.engine.fixture.session(id, vec![user("u", "Hello")]);
        value.project_id = self.project.clone();
        self.engine
            .fixture
            .save(&value, None, fields(), SaveEvent::Changed)
            .await;
    }

    async fn mark_seen(&self, id: &str, at: i64) {
        self.engine
            .module
            .api()
            .update_session(
                AppId::MINICODE,
                &SessionId(id.into()),
                SessionPatch {
                    seen_at: Some(at),
                    ..SessionPatch::default()
                },
            )
            .await
            .unwrap();
    }

    async fn unreadable_registration(&self) {
        self.engine
            .fixture
            .store
            .write(|tx| {
                tx.execute(
                    "INSERT INTO managed_worktrees (path, project_id, main, branch, identity, token, created_at) \
                     VALUES ('/unreadable', 'project', '/main', 'branch', 'not json', 'unreadable', 0)",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn has_ref(&self, name: &str) -> bool {
        let output = self
            .repo
            .runner
            .output(
                &self.repo.root,
                &["rev-parse", "--verify", "--quiet", name],
                self.repo.runner.options(),
            )
            .await
            .unwrap();
        output.code == Some(0)
    }

    async fn commit_in(&self, path: &Path, content: &str) {
        std::fs::write(path.join("file"), content).unwrap();
        self.repo.git_in(path, &["commit", "-qam", content]).await;
    }
}

struct Held(tokio_util::sync::CancellationToken);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.cancel();
        release(CLEANUP_WAITS);
    }
}

fn entry<'a>(result: &'a WorktreeCleanup, path: &Path) -> (&'a str, &'a str) {
    let entry = result
        .entries
        .iter()
        .find(|entry| entry.path == path.to_string_lossy())
        .unwrap_or_else(|| panic!("{path:?}: {result:?}"));
    (entry.outcome.as_str(), entry.reason.as_str())
}

#[tokio::test]
async fn an_idle_save_wakes_cleanup_without_reading_the_sessions_transcript() {
    if std::env::var_os(TRANSCRIPT_PROBE).is_none() {
        return run_alone(
            module_path!(),
            TRANSCRIPT_PROBE,
            "an_idle_save_wakes_cleanup_without_reading_the_sessions_transcript",
            CLEANUP_WAITS,
        );
    }
    let lane = Lane::new().await;
    lane.idle_session("idle").await;
    lane.set(SettingChange::WorktreesInactiveDays(Some(1)))
        .await;
    let (worker, stop) = lane.start_cleanup_job();
    let held = Held(stop);
    reached(CLEANUP_WAITS).await;
    lane.mark_seen("idle", 1).await;
    lane.engine
        .fixture
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE session_blocks SET body = 'not json' WHERE session_id = 'idle'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    release_each(CLEANUP_WAITS).await;
    reached(CLEANUP_WAITS).await;
    drop(held);
    tokio::time::timeout(std::time::Duration::from_secs(15), worker)
        .await
        .expect("cleanup job stops")
        .unwrap();
    lane.engine.stop().await;
}

#[tokio::test]
async fn queued_idle_saves_start_one_sweep_and_a_later_one_waits_its_spacing() {
    if std::env::var_os(BURST_PROBE).is_none() {
        return run_alone(
            module_path!(),
            BURST_PROBE,
            "queued_idle_saves_start_one_sweep_and_a_later_one_waits_its_spacing",
            CLEANUP_WAITS,
        );
    }
    let captured = Captured::install();
    let lane = Lane::new().await;
    lane.idle_session("idle").await;
    lane.unreadable_registration().await;
    lane.set(SettingChange::WorktreesInactiveDays(Some(1)))
        .await;
    let (worker, stop) = lane.start_cleanup_job();
    let held = Held(stop);
    reached(CLEANUP_WAITS).await;
    for at in 1..=3 {
        lane.mark_seen("idle", at).await;
    }
    release_each(CLEANUP_WAITS).await;
    let burst = next_wake(&captured).await;
    lane.set(SettingChange::WorktreesInactiveDays(None)).await;
    let after_burst = next_wake(&captured).await;
    lane.set(SettingChange::WorktreesInactiveDays(Some(1)))
        .await;
    let resumed = next_wake(&captured).await;
    lane.mark_seen("idle", 4).await;
    lane.set(SettingChange::WorktreesInactiveDays(None)).await;
    reached(CLEANUP_WAITS).await;
    let after_spaced = captured.of("worktrees.cleanup").len();
    drop(held);
    tokio::time::timeout(std::time::Duration::from_secs(15), worker)
        .await
        .expect("cleanup job stops")
        .unwrap();
    assert_eq!(
        after_burst, burst,
        "a queued idle save started a second sweep"
    );
    assert_eq!(
        after_spaced, resumed,
        "an idle save right after an idle sweep swept again"
    );
    lane.engine.stop().await;
}

#[tokio::test]
async fn a_worktree_no_rule_can_remove_is_kept_before_any_network_step() {
    let lane = Lane::new().await;
    let living = lane.tree("living").await;
    lane.owner(&living, "living-owner").await;
    let deleted = lane.tree("deleted").await;
    lane.owner(&deleted, "deleted-owner").await;
    lane.engine
        .fixture
        .store
        .write(|tx| {
            tx.execute("DELETE FROM sessions WHERE id = 'deleted-owner'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let unreachable = lane.repo.sandbox.root().join("unreachable.git");
    lane.repo
        .git(&["remote", "set-url", "origin", unreachable.to_str().unwrap()])
        .await;
    lane.set(SettingChange::WorktreesDeleteWithSession(true))
        .await;
    let result = lane.clean(true).await;
    assert_eq!(entry(&result, &living), ("kept", "No cleanup rule applies"));
    let (outcome, reason) = entry(&result, &deleted);
    assert_eq!(outcome, "kept", "{result:?}");
    assert_ne!(reason, "No cleanup rule applies", "{result:?}");
    assert!(deleted.exists());
    lane.engine.stop().await;
}

#[tokio::test]
async fn a_squash_merged_worktree_whose_remote_branch_is_gone_is_merged_and_remote_refs_stay() {
    for user_pruned in [false, true] {
        let lane = Lane::new().await;
        let squashed = lane.tree("squashed").await;
        lane.owner(&squashed, "squashed-owner").await;
        lane.commit_in(&squashed, "landed\n").await;
        lane.repo
            .git_in(&squashed, &["push", "-q", "origin", "squashed"])
            .await;
        lane.repo
            .git(&["merge", "-q", "--squash", "squashed"])
            .await;
        lane.repo.git(&["commit", "-qm", "squash"]).await;
        lane.repo.git(&["push", "-q", "origin", "main"]).await;
        lane.repo
            .git_in(&lane.repo.bare, &["branch", "-D", "squashed"])
            .await;
        if user_pruned {
            lane.repo
                .git(&["update-ref", "-d", "refs/remotes/origin/squashed"])
                .await;
        }
        let ahead = lane.tree("ahead").await;
        lane.owner(&ahead, "ahead-owner").await;
        lane.commit_in(&ahead, "unpushed\n").await;
        lane.set(SettingChange::WorktreesDeleteMerged(true)).await;
        let result = lane.clean(true).await;
        assert_eq!(entry(&result, &squashed).0, "removed", "{result:?}");
        assert!(!squashed.exists());
        assert_eq!(entry(&result, &ahead).0, "kept", "{result:?}");
        assert!(ahead.exists());
        assert_eq!(
            lane.has_ref("refs/remotes/origin/squashed").await,
            !user_pruned,
            "the sweep changed the user's remote-tracking refs"
        );
        lane.engine.stop().await;
    }
}

#[tokio::test]
async fn untracked_files_stay_when_git_refuses_a_tracked_changes_cleanup() {
    if std::env::var_os(REFUSED_PROBE).is_none() {
        return run_alone(
            module_path!(),
            REFUSED_PROBE,
            "untracked_files_stay_when_git_refuses_a_tracked_changes_cleanup",
            AFTER_JOURNAL,
        );
    }
    let lane = Lane::new().await;
    let path = lane.tree("refused").await;
    lane.owner(&path, "owner").await;
    std::fs::write(path.join("notes"), "important").unwrap();
    lane.set(SettingChange::WorktreesInactiveDays(Some(1)))
        .await;
    lane.set(SettingChange::WorktreesKeepLocalChanges(
        WorktreeKeepWhen::TrackedChanges,
    ))
    .await;
    let (result, ()) = tokio::join!(lane.clean(true), async {
        reached(AFTER_JOURNAL).await;
        lane.repo
            .git(&["worktree", "lock", path.to_str().unwrap()])
            .await;
        release(AFTER_JOURNAL);
    });
    assert_eq!(entry(&result, &path).0, "kept", "{result:?}");
    assert_eq!(
        std::fs::read_to_string(path.join("notes")).unwrap(),
        "important"
    );
    lane.engine.stop().await;
}

#[tokio::test]
async fn a_worktree_git_no_longer_lists_loses_its_registration_and_a_missing_one_keeps_it() {
    let lane = Lane::new().await;
    let gone = lane.tree("gone").await;
    let missing = lane.tree("missing").await;
    for path in [&gone, &missing] {
        lane.owner(
            path,
            &format!("owner-{}", path.file_name().unwrap().to_string_lossy()),
        )
        .await;
    }
    lane.set(SettingChange::WorktreesInactiveDays(Some(1)))
        .await;
    lane.repo
        .git(&["worktree", "remove", "--force", gone.to_str().unwrap()])
        .await;
    std::fs::remove_dir_all(&missing).unwrap();

    let swept = lane.clean(true).await;
    assert!(
        swept.entries.iter().all(|entry| entry.outcome == "kept"),
        "{swept:?}"
    );
    assert!(!lane.registered(&gone).await, "{swept:?}");
    assert!(lane.registered(&missing).await, "{swept:?}");
    let again = lane.clean(false).await;
    let paths: Vec<&str> = again
        .entries
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    assert_eq!(paths, [missing.to_str().unwrap()], "{again:?}");
    lane.engine.stop().await;
}

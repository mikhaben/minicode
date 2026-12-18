use super::fixtures::{Repository, Terminals};
use crate::sessions::{Engine, Fixture, Wiring, fields, user};
use minicode_git::module::GitModule;
use minicode_git::worktrees::WorktreeService;
use minicode_kernel::clock::ManualClock;
use minicode_protocol::sessions::{Block, HostSession, LatestTurn, TurnState};
use minicode_protocol::settings::{SettingChange, WorktreeKeepWhen};
use minicode_protocol::worktrees::{CleanupParams, WorktreesCreateParams, WorktreesRemoveParams};
use minicode_runtime::Module;
use minicode_testkit::ScriptedHarness;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub(super) struct Lane {
    pub(super) repo: Repository,
    pub(super) engine: Engine,
    pub(super) service: WorktreeService,
    pub(super) project: String,
    pub(super) clock: ManualClock,
    pub(super) settings: minicode_runtime::settings::SettingsService,
}

#[tokio::test]
async fn worktree_creation_time_is_recorded_not_guessed_for_external_or_replaced_checkouts() {
    let lane = Lane::new().await;
    let managed = lane.tree("managed-time").await;
    lane.clock.set_ms(11 * 86_400_000);
    let external = lane.repo.sandbox.root().join("external-time");
    lane.repo
        .git(&[
            "worktree",
            "add",
            "-qb",
            "external-time",
            external.to_str().unwrap(),
        ])
        .await;
    let listed = lane
        .service
        .list(&lane.project, &CancellationToken::new())
        .await
        .unwrap();
    let owned = listed
        .worktrees
        .iter()
        .find(|tree| Path::new(&tree.path) == managed)
        .unwrap();
    assert_eq!(owned.created_at, Some(10 * 86_400_000));
    for tree in listed
        .worktrees
        .iter()
        .filter(|tree| Path::new(&tree.path) != managed)
    {
        assert_eq!(tree.created_at, None);
        assert!(
            serde_json::to_value(tree)
                .unwrap()
                .get("createdAt")
                .is_none()
        );
    }
    lane.repo
        .git(&["worktree", "remove", managed.to_str().unwrap()])
        .await;
    lane.repo
        .git(&[
            "worktree",
            "add",
            "-qb",
            "replacement-time",
            managed.to_str().unwrap(),
        ])
        .await;
    let listed = lane
        .service
        .list(&lane.project, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        listed
            .worktrees
            .iter()
            .find(|tree| Path::new(&tree.path) == managed)
            .unwrap()
            .created_at,
        None
    );
}

impl Lane {
    pub(super) async fn new() -> Self {
        Self::with_harness(ScriptedHarness::new(Vec::new())).await
    }

    async fn with_harness(harness: ScriptedHarness) -> Self {
        let repo = Repository::new().await;
        repo.write("file", "initial\n");
        repo.write(".gitignore", ".env\ntarget/\n");
        repo.commit_all("initial").await;
        repo.git(&["branch", "-M", "main"]).await;
        repo.git(&["push", "-u", "origin", "main"]).await;
        repo.git_in(&repo.bare, &["symbolic-ref", "HEAD", "refs/heads/main"])
            .await;
        let fixture = Fixture::new().await;
        fixture
            .store
            .write(|tx| {
                tx.execute_batch(GitModule::SCHEMA)?;
                Ok(())
            })
            .await
            .unwrap();
        let clock = ManualClock::new(10 * 86_400_000);
        let settings = fixture.settings();
        let engine = Engine::wired(
            fixture,
            harness,
            clock.clock(),
            Wiring {
                git: Some(repo.runner.clone()),
                ..Wiring::default()
            },
        )
        .await;
        let project = engine
            .core()
            .open_project(repo.root.to_string_lossy().into_owned())
            .await
            .unwrap()
            .id;
        let service = engine
            .worktree_service(
                repo.runner.clone(),
                Some(repo.sandbox.home().to_owned()),
                Arc::new(Terminals::default()),
            )
            .with_cleanup(
                engine.fixture.store.clone(),
                settings.clone(),
                clock.clock(),
            );
        Self {
            repo,
            engine,
            service,
            project,
            clock,
            settings,
        }
    }

    pub(super) async fn tree(&self, branch: &str) -> PathBuf {
        PathBuf::from(
            self.service
                .create(
                    WorktreesCreateParams {
                        project_id: self.project.clone(),
                        branch: branch.into(),
                        base: None,
                        existing: None,
                        cwd: None,
                        app: None,
                    },
                    &CancellationToken::new(),
                )
                .await
                .unwrap()
                .worktree
                .path,
        )
    }

    pub(super) async fn owner(&self, path: &Path, id: &str) -> HostSession {
        let mut value = self
            .engine
            .fixture
            .session(id, vec![user("u", "Keep this conversation")]);
        value.project_id = self.project.clone();
        value.created_at = 1;
        value.updated_at = 20;
        value.session.cwd = path.to_string_lossy().into_owned();
        value.session.worktree_cwd = Some(value.session.cwd.clone());
        value.session.branch = Some(
            self.repo
                .git_in(path, &["branch", "--show-current"])
                .await
                .trim()
                .into(),
        );
        self.engine
            .fixture
            .save(
                &value,
                None,
                fields(),
                minicode_sessions::store::SaveEvent::Changed,
            )
            .await;
        value
    }

    pub(super) async fn set(&self, change: SettingChange) {
        self.settings.set(change).await.unwrap();
    }

    pub(super) async fn registered(&self, path: &Path) -> bool {
        let path = path.to_string_lossy().into_owned();
        self.engine
            .fixture
            .store
            .read(move |conn| {
                Ok(conn.query_row(
                    "SELECT count(*) FROM managed_worktrees WHERE path = ?1",
                    [path],
                    |row| row.get::<_, i64>(0),
                )? > 0)
            })
            .await
            .unwrap()
    }

    pub(super) fn start_cleanup_job(&self) -> (tokio::task::JoinHandle<()>, CancellationToken) {
        use minicode_protocol::Namespace;
        use minicode_runtime::backend::blobs::Blobs;
        use minicode_runtime::{ClientRequests, DesktopPresence, ModuleContext, Registry, Running};
        let module = GitModule::new(self.repo.service(), self.service.clone());
        let mut registry = Registry::new();
        module.bind(&mut registry);
        let job = registry.take_jobs().pop().expect("registered cleanup job");
        assert_eq!(job.name, "worktree-cleanup");
        let context = ModuleContext {
            store: self.engine.fixture.store.clone(),
            fence: self.engine.fence.clone(),
            clock: self.clock.clock(),
            data_dir: self.engine.fixture.sandbox.root().to_owned(),
            namespace: Namespace::Dev,
            desktops: DesktopPresence::watch(&self.engine.clients),
            requests: ClientRequests::new(self.engine.clients.clone(), self.clock.clock()),
            blobs: Blobs::new(
                self.engine.fixture.store.clone(),
                self.engine.fixture.sandbox.root(),
                self.clock.clock(),
            ),
        };
        let stop = CancellationToken::new();
        (tokio::spawn((job.run)(context, stop.clone())), stop)
    }

    pub(super) async fn clean(&self, apply: bool) -> minicode_protocol::worktrees::WorktreeCleanup {
        self.service
            .cleanup_worktrees(
                CleanupParams {
                    project_id: Some(self.project.clone()),
                    apply: Some(apply),
                },
                &CancellationToken::new(),
            )
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn inactive_cleanup_preserves_branch_and_transcript_and_forgets_the_worktree() {
    let lane = Lane::new().await;
    let path = lane.tree("inactive").await;
    lane.owner(&path, "owner").await;
    assert_eq!(lane.clean(true).await.entries[0].outcome, "kept");
    lane.set(SettingChange::WorktreesInactiveDays(Some(1)))
        .await;
    assert_eq!(lane.clean(false).await.entries[0].outcome, "wouldRemove");
    assert!(path.exists());
    let result = lane.clean(true).await;
    assert_eq!(result.entries[0].outcome, "removed", "{result:?}");
    assert!(!path.exists());
    assert!(
        !lane
            .repo
            .git(&["rev-parse", "refs/heads/inactive"])
            .await
            .trim()
            .is_empty()
    );
    let saved = lane.engine.fixture.find("owner").await.unwrap();
    assert!(saved.session.worktree_removed);
    assert!(!saved.session.blocks.is_empty());
    assert!(!lane.registered(&path).await);
    assert!(lane.clean(true).await.entries.is_empty());
    lane.engine.stop().await;
}

#[tokio::test]
async fn each_local_policy_keeps_tracked_edits_and_only_discards_its_named_file_classes() {
    for (mode, file, expected) in [
        (WorktreeKeepWhen::UncommittedChanges, ".env", "removed"),
        (WorktreeKeepWhen::UncommittedChanges, "notes", "kept"),
        (WorktreeKeepWhen::TrackedChanges, "notes", "removed"),
        (WorktreeKeepWhen::AnyLocalFiles, ".env", "kept"),
        (WorktreeKeepWhen::AnyLocalFiles, "target/cache", "kept"),
        (WorktreeKeepWhen::TrackedChanges, "file", "kept"),
    ] {
        let lane = Lane::new().await;
        let path = lane.tree("files").await;
        lane.owner(&path, "owner").await;
        if let Some(parent) = path.join(file).parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path.join(file), "important").unwrap();
        lane.repo
            .git_in(&path, &["config", "status.showUntrackedFiles", "no"])
            .await;
        lane.set(SettingChange::WorktreesInactiveDays(Some(1)))
            .await;
        lane.set(SettingChange::WorktreesKeepLocalChanges(mode))
            .await;
        let result = lane.clean(true).await;
        assert_eq!(
            result.entries[0].outcome, expected,
            "{mode:?} {file}: {result:?}"
        );
        if expected == "kept" {
            assert_eq!(
                std::fs::read_to_string(path.join(file)).unwrap(),
                "important"
            );
        }
        lane.engine.stop().await;
    }
}

#[tokio::test]
async fn unpushed_commits_keep_the_checkout_until_explicitly_allowed_but_always_keep_the_ref() {
    let lane = Lane::new().await;
    let path = lane.tree("local").await;
    lane.owner(&path, "owner").await;
    std::fs::write(path.join("file"), "local commit").unwrap();
    lane.repo.git_in(&path, &["add", "file"]).await;
    lane.repo.git_in(&path, &["commit", "-qm", "local"]).await;
    let head = lane.repo.git_in(&path, &["rev-parse", "HEAD"]).await;
    lane.set(SettingChange::WorktreesInactiveDays(Some(1)))
        .await;
    let kept = lane.clean(true).await;
    assert!(kept.entries[0].reason.contains("unpushed"), "{kept:?}");
    assert!(path.exists());
    lane.set(SettingChange::WorktreesKeepUnpushed(false)).await;
    assert_eq!(lane.clean(true).await.entries[0].outcome, "removed");
    assert_eq!(
        lane.repo.git(&["rev-parse", "refs/heads/local"]).await,
        head
    );
    lane.engine.stop().await;
}

#[tokio::test]
async fn deleted_session_evidence_is_atomic_and_never_means_an_unattached_or_shared_worktree() {
    let lane = Lane::new().await;
    let deleted = lane.tree("deleted").await;
    lane.owner(&deleted, "deleted-owner").await;
    let orphan = lane.tree("never-attached").await;
    let shared = lane.tree("shared").await;
    lane.owner(&shared, "shared-owner").await;
    lane.owner(&shared, "remaining-owner").await;
    lane.engine
        .fixture
        .store
        .write(|tx| {
            tx.execute(
                "DELETE FROM sessions WHERE id IN ('deleted-owner', 'shared-owner')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    lane.set(SettingChange::WorktreesDeleteWithSession(true))
        .await;
    let result = lane.clean(true).await;
    assert_eq!(
        result
            .entries
            .iter()
            .find(|entry| entry.path == deleted.to_string_lossy())
            .unwrap()
            .outcome,
        "removed",
        "{result:?}"
    );
    assert!(!deleted.exists());
    assert!(orphan.exists());
    assert!(shared.exists());
    lane.engine.stop().await;
}

#[tokio::test]
async fn settled_zero_requires_a_successful_real_turn_and_no_held_work() {
    let lane = Lane::new().await;
    let good = lane.tree("settled").await;
    let mut value = lane.owner(&good, "settled-owner").await;
    let previous = value.clone();
    let Block::User(user) = Arc::make_mut(&mut value.session.blocks[0]) else {
        panic!("user");
    };
    user.turn = Some(LatestTurn {
        run_id: "done".into(),
        state: TurnState::Settled,
        ended_at: Some(30),
        ..LatestTurn::default()
    });
    lane.engine
        .fixture
        .save(
            &value,
            Some(&previous),
            minicode_transcript::apply::ChangedBlocks {
                ids: vec!["u".into()],
                fields: true,
            },
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    let blank = lane.tree("blank").await;
    lane.owner(&blank, "blank-owner").await;
    lane.set(SettingChange::WorktreesSettledDays(Some(0))).await;
    let result = lane.clean(true).await;
    assert_eq!(
        result
            .entries
            .iter()
            .find(|entry| entry.path == good.to_string_lossy())
            .unwrap()
            .outcome,
        "removed",
        "{result:?}"
    );
    assert!(blank.exists());
    lane.engine.stop().await;
}

#[tokio::test]
async fn unchanged_and_merged_rules_use_the_default_branch_and_keep_ahead_work() {
    for merged in [false, true] {
        let lane = Lane::new().await;
        let same = lane.tree("same").await;
        lane.owner(&same, "same-owner").await;
        let deleted = lane.tree("deleted-landed").await;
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
        let ahead = lane.tree("ahead").await;
        lane.owner(&ahead, "ahead-owner").await;
        std::fs::write(ahead.join("file"), "unique").unwrap();
        lane.repo.git_in(&ahead, &["add", "file"]).await;
        lane.repo.git_in(&ahead, &["commit", "-qm", "unique"]).await;
        lane.set(SettingChange::WorktreesKeepUnpushed(false)).await;
        lane.set(if merged {
            SettingChange::WorktreesDeleteMerged(true)
        } else {
            SettingChange::WorktreesDeleteUnchanged(true)
        })
        .await;
        let result = lane.clean(true).await;
        assert_eq!(
            result
                .entries
                .iter()
                .find(|entry| entry.path == same.to_string_lossy())
                .unwrap()
                .outcome,
            "removed",
            "{result:?}"
        );
        assert!(ahead.exists());
        assert!(
            !deleted.exists(),
            "Merged/unchanged rules do not depend on deleted-session cleanup"
        );
        assert!(lane.repo.root.exists());
        lane.engine.stop().await;
    }
}

#[tokio::test]
async fn inactivity_boundary_and_pending_work_never_delete_early() {
    let lane = Lane::new().await;
    let path = lane.tree("boundary").await;
    lane.owner(&path, "owner").await;
    lane.set(SettingChange::WorktreesInactiveDays(Some(1)))
        .await;
    lane.clock.set_ms(20 + 86_400_000);
    assert_eq!(lane.clean(true).await.entries[0].outcome, "kept");
    let mut value = lane.engine.fixture.find("owner").await.unwrap();
    let previous = value.clone();
    value.session.busy = true;
    lane.engine
        .fixture
        .save(
            &value,
            Some(&previous),
            fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    lane.clock.set_ms(21 + 86_400_000);
    assert_eq!(lane.clean(true).await.entries[0].outcome, "kept");
    assert!(path.exists());
    lane.engine.stop().await;
}

#[tokio::test]
async fn locked_replaced_and_main_checkout_candidates_are_kept() {
    for mode in ["locked", "replaced", "main"] {
        let lane = Lane::new().await;
        let path = lane.tree("protected").await;
        lane.owner(&path, "owner").await;
        lane.set(SettingChange::WorktreesInactiveDays(Some(1)))
            .await;
        match mode {
            "locked" => {
                lane.repo
                    .git(&["worktree", "lock", path.to_str().unwrap()])
                    .await;
            }
            "replaced" => {
                lane.repo
                    .git(&["worktree", "remove", path.to_str().unwrap()])
                    .await;
                lane.repo
                    .git(&["worktree", "add", path.to_str().unwrap(), "protected"])
                    .await;
            }
            "main" => {
                let root = std::fs::canonicalize(&lane.repo.root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                lane.engine
                    .fixture
                    .store
                    .write(move |tx| {
                        tx.execute("UPDATE managed_worktrees SET path = ?1", [root])?;
                        Ok(())
                    })
                    .await
                    .unwrap();
            }
            _ => unreachable!(),
        }
        let result = lane.clean(true).await;
        assert_eq!(result.entries[0].outcome, "kept", "{mode}: {result:?}");
        assert!(lane.repo.root.join("file").exists());
        assert!(path.join("file").exists());
        lane.engine.stop().await;
    }
}

#[tokio::test]
async fn generated_names_suffix_collisions_without_overwriting_branches() {
    let lane = Lane::new().await;
    lane.repo.git(&["branch", "feat/task"]).await;
    lane.repo.git(&["branch", "feat/task-1"]).await;
    assert_eq!(
        minicode_git::worktree_git::generated_branch_name(
            &lane.repo.runner,
            &lane.repo.root,
            "feat/task"
        )
        .await
        .unwrap(),
        "feat/task-2"
    );
    lane.repo.git(&["branch", "blocked"]).await;
    assert!(
        minicode_git::worktree_git::generated_branch_name(
            &lane.repo.runner,
            &lane.repo.root,
            "blocked/task"
        )
        .await
        .is_err()
    );
    lane.engine.stop().await;
}

#[tokio::test]
async fn a_live_provider_is_not_stopped_or_removed_by_configured_cleanup() {
    use minicode_harness::api::{Admission, HarnessSignal, TurnOutcome};
    use minicode_protocol::Method;
    use minicode_protocol::sessions::{SessionStatus, SessionsCreate};
    use minicode_testkit::{Call, ScriptStep};
    let lane = Lane::with_harness(ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]))
    .await;
    let tree = lane.tree("live").await;
    let session = lane
        .engine
        .command(
            SessionsCreate::NAME,
            "create-live",
            serde_json::json!({
                "projectId": lane.project, "harness": "claude", "model": "claude:sonnet-5",
                "runtimeMode": "supervised", "worktreeCwd": tree.to_string_lossy(),
            }),
        )
        .await
        .unwrap()
        .session_id;
    lane.engine.send(&session, "run", "Work").await.unwrap();
    lane.engine
        .until(&session, "a provider owns the checkout", |value| {
            value.status == SessionStatus::Running
        })
        .await;
    lane.set(SettingChange::WorktreesSettledDays(Some(0))).await;
    lane.set(SettingChange::WorktreesDeleteUnchanged(true))
        .await;
    let result = lane.clean(true).await;
    assert_eq!(result.entries[0].outcome, "kept", "{result:?}");
    assert!(
        result.entries[0].reason.contains("live session"),
        "{result:?}"
    );
    assert!(tree.exists());
    assert!(!lane.engine.harness.calls().iter().any(|call| matches!(
        call,
        Call::Close { .. } | Call::Park { .. } | Call::Interrupt { .. }
    )));
    lane.engine.stop().await;
}

#[tokio::test]
async fn registered_cleanup_job_runs_at_startup_wakes_on_settings_logs_why_and_stops() {
    let captured = crate::support::logs::Captured::install();
    let lane = Lane::new().await;
    let first = lane.tree("startup").await;
    lane.owner(&first, "first-owner").await;
    lane.set(SettingChange::WorktreesInactiveDays(Some(1)))
        .await;
    let (worker, stop) = lane.start_cleanup_job();
    wait_for_cleanup(&lane, &first).await;
    lane.set(SettingChange::WorktreesInactiveDays(None)).await;
    let second = lane.tree("settings-wake").await;
    lane.owner(&second, "second-owner").await;
    lane.set(SettingChange::WorktreesInactiveDays(Some(1)))
        .await;
    wait_for_cleanup(&lane, &second).await;
    stop.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(15), worker)
        .await
        .expect("cleanup job stops")
        .unwrap();
    let removals: Vec<_> = captured
        .of("worktrees.remove")
        .iter()
        .map(|record| {
            (
                record["outcome"].clone(),
                record["trigger"].clone(),
                record["rule"].clone(),
            )
        })
        .collect();
    let removed = |trigger: &str| {
        (
            serde_json::json!("removed"),
            serde_json::json!(trigger),
            serde_json::json!("inactiveDays"),
        )
    };
    assert_eq!(removals, [removed("startup"), removed("settings")]);
    lane.engine.stop().await;
}

async fn wait_for_cleanup(lane: &Lane, path: &Path) {
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while path.exists() || lane.registered(path).await {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("cleanup removes the worktree and its registration");
}

#[tokio::test]
async fn a_manual_removal_through_another_spelling_unregisters_its_worktree() {
    let captured = crate::support::logs::Captured::install();
    let lane = Lane::new().await;
    let path = lane.tree("manual").await;
    assert!(lane.registered(&path).await);
    let removal = lane
        .service
        .remove(
            WorktreesRemoveParams {
                project_id: lane.project.clone(),
                path: format!("{}/", path.to_string_lossy()),
                force: None,
                keep_sessions: None,
                app: None,
            },
            minicode_git::removal::SessionsOf::App(minicode_protocol::AppId::MINICODE),
        )
        .await
        .unwrap();
    assert!(removal.removed, "{removal:?}");
    assert!(!path.exists());
    assert!(!lane.registered(&path).await);
    assert!(lane.clean(false).await.entries.is_empty());
    let record = &captured.of("worktrees.remove")[0];
    assert_eq!(
        (&record["outcome"], &record["trigger"], record.get("rule")),
        (
            &serde_json::json!("removed"),
            &serde_json::json!("manual"),
            None
        )
    );
    lane.engine.stop().await;
}

pub(super) const CLEANUP_WAITS: &str = "worktrees.cleanup.waits";

pub(super) async fn next_wake(captured: &crate::support::logs::Captured) -> usize {
    use crate::support::pause::{reached, release_each};
    reached(CLEANUP_WAITS).await;
    let evaluations = captured.of("worktrees.cleanup").len();
    release_each(CLEANUP_WAITS).await;
    evaluations
}

const RULES_OFF_PROBE: &str = "MINICODE_CLEANUP_RULES_OFF_PROBE";

#[tokio::test]
async fn with_every_rule_off_no_trigger_evaluates_a_worktree() {
    if std::env::var_os(RULES_OFF_PROBE).is_none() {
        return crate::support::pause::run_alone(
            module_path!(),
            RULES_OFF_PROBE,
            "with_every_rule_off_no_trigger_evaluates_a_worktree",
            CLEANUP_WAITS,
        );
    }
    use crate::support::pause::{reached, release};
    use minicode_kernel::SessionId;
    use minicode_protocol::AppId;
    use minicode_sessions::metadata::SessionPatch;
    let captured = crate::support::logs::Captured::install();
    let lane = Lane::new().await;
    for id in ["idle", "deleted"] {
        let mut value = lane.engine.fixture.session(id, vec![user("u", "Hello")]);
        value.project_id = lane.project.clone();
        lane.engine
            .fixture
            .save(
                &value,
                None,
                fields(),
                minicode_sessions::store::SaveEvent::Changed,
            )
            .await;
    }
    lane.engine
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
    let (worker, stop) = lane.start_cleanup_job();
    assert_eq!(next_wake(&captured).await, 0, "startup");
    lane.set(SettingChange::WorktreesKeepUnpushed(false)).await;
    assert_eq!(next_wake(&captured).await, 0, "settings");
    lane.engine
        .module
        .api()
        .update_session(
            AppId::MINICODE,
            &SessionId("idle".into()),
            SessionPatch {
                seen_at: Some(1),
                ..SessionPatch::default()
            },
        )
        .await
        .unwrap();
    lane.engine
        .core()
        .delete_session(&SessionId("deleted".into()))
        .await
        .unwrap();
    lane.set(SettingChange::WorktreesDeleteMerged(true)).await;
    reached(CLEANUP_WAITS).await;
    let evaluated = captured.of("worktrees.cleanup").len();
    stop.cancel();
    release(CLEANUP_WAITS);
    assert!(
        evaluated > 0,
        "the first wake after the startup and settings ones is the rule's: with every rule off, \
         session saves and deletions wake nothing"
    );
    tokio::time::timeout(std::time::Duration::from_secs(15), worker)
        .await
        .expect("cleanup job stops")
        .unwrap();
    lane.engine.stop().await;
}

#[tokio::test]
async fn wt9_wt10_cleanup_keeps_an_automations_worktrees_and_says_why() {
    use minicode_automations::targets::AutomationWorktrees;
    let lane = Lane::new().await;
    let store = lane.engine.fixture.store.clone();
    let target = lane.tree("target").await;
    lane.owner(&target, "target").await;
    let existing = lane.tree("existing").await;
    lane.owner(&existing, "past-run").await;
    let free = lane.tree("free").await;
    lane.owner(&free, "free").await;
    let existing_cwd = existing.to_string_lossy().into_owned();
    store
        .write(move |tx| {
            tx.execute_batch(minicode_automations::AutomationsModule::SCHEMA)?;
            let insert = "INSERT INTO automations \
                (id, definition, enabled, next_run_at, updated_at, app, target_session_id) \
                VALUES (?1, ?2, ?3, NULL, 1, 'minicode', ?4)";
            let delivers = serde_json::json!({ "targetSessionId": "target" }).to_string();
            tx.execute(insert, rusqlite::params!["delivers", delivers, 0, "target"])?;
            let named = serde_json::json!({ "workspaceMode": "existing",
                "worktreeCwd": existing_cwd })
            .to_string();
            tx.execute(insert, rusqlite::params!["named", named, 1, None::<String>])?;
            Ok(())
        })
        .await
        .unwrap();
    lane.set(SettingChange::WorktreesInactiveDays(Some(1)))
        .await;
    let service = lane
        .service
        .clone()
        .keeping(Arc::new(AutomationWorktrees::new(store)));
    let preview = service
        .cleanup_worktrees(
            CleanupParams {
                project_id: Some(lane.project.clone()),
                apply: Some(false),
            },
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    let entry = |path: &Path| {
        preview
            .entries
            .iter()
            .find(|entry| entry.path == path.to_string_lossy())
            .unwrap_or_else(|| panic!("{path:?}: {preview:?}"))
    };
    assert_eq!(
        (
            entry(&target).outcome.as_str(),
            entry(&target).reason.as_str()
        ),
        (
            "kept",
            "An automation delivers into a session in this worktree"
        )
    );
    assert_eq!(
        (
            entry(&existing).outcome.as_str(),
            entry(&existing).reason.as_str()
        ),
        ("kept", "An automation runs in this worktree")
    );
    assert_eq!(entry(&free).outcome, "wouldRemove", "{preview:?}");
    lane.engine.stop().await;
}

use super::*;
use crate::error::GitServiceError;
use minicode_platform::process::within_deadline;
use minicode_protocol::sessions::{Block, TurnState};
use minicode_protocol::settings::WorktreeKeepWhen;
use minicode_sessions::api::removal::{self, Instance};
use std::path::Path;

impl WorktreeService {
    pub(crate) async fn cleanup_git(
        &self,
        cwd: &Path,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<String, BackendError> {
        let deadline = cancel.child_token();
        let mut options = self.git.options();
        options.cancel = deadline.clone();
        let (result, timed_out) = within_deadline(
            self.git.checked(cwd, args, options),
            &deadline,
            Duration::from_secs(120),
        )
        .await;
        if timed_out {
            return Err(refused(
                "Git inspection timed out (worktree_cleanup_git_ms=120000); worktree kept",
            ));
        }
        result.map_err(|error| GitServiceError::from(error).into())
    }

    pub(crate) async fn check_local_policy(
        &self,
        path: &Path,
        mode: WorktreeKeepWhen,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, BackendError> {
        if mode == WorktreeKeepWhen::Unknown {
            return Err(refused("Unknown local changes policy"));
        }
        let status = self
            .cleanup_git(
                path,
                &[
                    "status",
                    "--porcelain=v1",
                    "-z",
                    "--ignore-submodules=none",
                    "--untracked-files=no",
                ],
                cancel,
            )
            .await?;
        if !status.is_empty() {
            return Err(refused("Worktree has tracked changes"));
        }
        let untracked = self
            .cleanup_git(
                path,
                &["ls-files", "--others", "--exclude-standard", "-z"],
                cancel,
            )
            .await?;
        if mode != WorktreeKeepWhen::TrackedChanges && !untracked.is_empty() {
            return Err(refused("Worktree has uncommitted or untracked files"));
        }
        if mode == WorktreeKeepWhen::AnyLocalFiles {
            let ignored = self
                .cleanup_git(
                    path,
                    &[
                        "ls-files",
                        "--others",
                        "--ignored",
                        "--exclude-standard",
                        "-z",
                    ],
                    cancel,
                )
                .await?;
            if !ignored.is_empty() {
                return Err(refused("Worktree has ignored local files"));
            }
        }
        let index = self
            .cleanup_git(path, &["ls-files", "--stage", "-z"], cancel)
            .await?;
        for item in index.split('\0').filter(|item| item.starts_with("160000 ")) {
            if let Some((_, relative)) = item.split_once('\t')
                && tokio::fs::try_exists(path.join(relative).join(".git"))
                    .await
                    .map_err(|error| refused(error.to_string()))?
            {
                return Err(refused("Populated submodules keep their worktree"));
            }
        }
        Ok(untracked
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_owned)
            .collect())
    }

    pub(super) async fn cleanup_candidate(
        &self,
        managed: &Managed,
        settings: &Settings,
        cancel: &CancellationToken,
    ) -> Result<Permit, BackendError> {
        if !any_cleanup_rule(settings) {
            return Err(refused("No cleanup rule applies"));
        }
        let path = Path::new(&managed.path);
        let (trees, root) = crate::worktree_git::host_worktrees(
            &self.git,
            Path::new(&managed.main),
            self.home.as_deref(),
            cancel,
        )
        .await?;
        let Some(tree) = trees.iter().find(|tree| tree.path == path) else {
            self.unregister(&managed.path).await?;
            return Err(refused("Worktree is no longer registered"));
        };
        if tree.is_main
            || tree.locked
            || tree.missing
            || tree.branch.as_deref() != Some(&managed.branch)
        {
            return Err(refused(
                "Main, locked, missing, detached or changed worktree kept",
            ));
        }
        let root = root.ok_or_else(|| refused("Managed worktree root is unavailable"))?;
        let root = tokio::fs::canonicalize(root)
            .await
            .map_err(|error| refused(error.to_string()))?;
        let real = tokio::fs::canonicalize(path)
            .await
            .map_err(|error| refused(error.to_string()))?;
        let parent = tokio::fs::canonicalize(
            path.parent()
                .ok_or_else(|| refused("Invalid worktree path"))?,
        )
        .await
        .map_err(|error| refused(error.to_string()))?;
        if real
            != parent.join(
                path.file_name()
                    .ok_or_else(|| refused("Invalid worktree path"))?,
            )
            || !real.starts_with(&root)
            || real == root
        {
            return Err(refused("Worktree is a link or outside its managed root"));
        }
        if removal::check(path, Some(&managed.identity)).await? != Instance::Same {
            return Err(refused("Worktree instance changed"));
        }
        if tokio::fs::try_exists(Path::new(&managed.identity.admin_dir).join("modules"))
            .await
            .map_err(|error| refused(error.to_string()))?
        {
            return Err(refused("Stored submodule history keeps its worktree"));
        }
        for project in self.sessions.projects().await? {
            if Path::new(&project.cwd).starts_with(path) {
                return Err(refused("Worktree contains a project checkout"));
            }
        }
        if !self.sessions.providers_in_path(path).await?.is_empty() {
            return Err(refused("A live session keeps its worktree"));
        }
        self.check_local_policy(path, settings.worktrees_keep_local_changes, cancel)
            .await?;
        let owners = self.owners(managed).await?;
        if owners.is_empty() {
            return Err(refused("Worktree has never belonged to a session"));
        }
        let occupants = self
            .sessions
            .session_ids_in_path(path, self.home.as_deref())
            .await?;
        if let Some(keeps) = &self.keeps
            && let Some(reason) = keeps.kept(&managed.path, &occupants).await?
        {
            return Err(refused(reason));
        }
        if occupants.iter().any(|id| {
            !owners
                .iter()
                .any(|(owner, app, deleted)| owner == id && app == "minicode" && !deleted)
        }) {
            return Err(refused("A new or another app's session uses this worktree"));
        }
        let mut active_at = 0;
        let mut settled_at = Some(0);
        let mut living = 0;
        let mut all_deleted = true;
        for (id, app, deleted) in owners {
            if app != "minicode" {
                return Err(refused("Another app owns this worktree"));
            }
            all_deleted &= deleted;
            if deleted {
                continue;
            }
            if !occupants.contains(&id) {
                settled_at = None;
                continue;
            }
            let value = self
                .sessions
                .session_any_app(&SessionId(id.clone()))
                .await?
                .ok_or_else(|| refused("Session ownership is unavailable"))?;
            let summary = self
                .sessions
                .summary_any_app(&SessionId(id.clone()))
                .await?
                .ok_or_else(|| refused("Session summary is unavailable"))?;
            if !idle(&value)
                || summary.needs_input
                || !self.sessions.cleanup_subtree_settled(&id).await?
            {
                return Err(refused("A session or its descendants have pending work"));
            }
            living += 1;
            active_at = active_at.max(value.updated_at);
            let ended = value
                .session
                .blocks
                .iter()
                .rev()
                .find_map(|block| match &**block {
                    Block::User(user) if !user.draft && user.turn.is_some() => {
                        Some(user.turn.as_ref())
                    }
                    _ => None,
                })
                .flatten()
                .filter(|turn| turn.state == TurnState::Settled)
                .and_then(|turn| turn.ended_at);
            settled_at = settled_at
                .zip(ended)
                .map(|(left, right)| left.max(right).max(value.updated_at));
        }
        let now = self
            .cleanup
            .as_ref()
            .ok_or_else(|| refused("Cleanup unavailable"))?
            .clock
            .now_ms();
        let day = 86_400_000;
        let rule = if all_deleted && settings.worktrees_delete_with_session {
            Some(Rule::DeleteWithSession)
        } else if living > 0
            && settings
                .worktrees_inactive_days
                .is_some_and(|days| active_at < now.saturating_sub(i64::from(days) * day))
        {
            Some(Rule::InactiveDays)
        } else if living > 0
            && settings
                .worktrees_settled_days
                .zip(settled_at)
                .is_some_and(|(days, settled)| settled <= now.saturating_sub(i64::from(days) * day))
        {
            Some(Rule::SettledDays)
        } else {
            None
        };
        if rule.is_none()
            && !settings.worktrees_delete_merged
            && !settings.worktrees_delete_unchanged
        {
            return Err(refused("No cleanup rule applies"));
        }
        let remotes = self.cleanup_git(path, &["remote"], cancel).await?;
        let remotes: Vec<_> = remotes
            .lines()
            .filter(|remote| !remote.is_empty())
            .collect();
        let mut target = None;
        if settings.worktrees_keep_unpushed {
            let unpushed = self.unpushed(path, &remotes, cancel).await?;
            if unpushed != "0" {
                let landed = if remotes.is_empty() {
                    false
                } else {
                    match self
                        .integration_target(path, &trees, &remotes, cancel)
                        .await
                    {
                        Ok(commit) => {
                            let landed = self
                                .landed(
                                    path,
                                    &[crate::worktrees::Integration {
                                        commit: commit.clone(),
                                    }],
                                    cancel,
                                )
                                .await?
                                == Some(true);
                            target = Some(commit);
                            landed
                        }
                        Err(_) => false,
                    }
                };
                if !landed {
                    return Err(refused(format!("Worktree has {unpushed} unpushed commits")));
                }
            }
        }
        let rule = match rule {
            Some(rule) => rule,
            None => {
                let target = match target {
                    Some(target) => target,
                    None => {
                        self.integration_target(path, &trees, &remotes, cancel)
                            .await?
                    }
                };
                if settings.worktrees_delete_unchanged {
                    let unique = self
                        .cleanup_git(
                            path,
                            &["rev-list", "--count", "HEAD", "--not", &target],
                            cancel,
                        )
                        .await?;
                    if unique.trim() == "0" {
                        Rule::DeleteUnchanged
                    } else if settings.worktrees_delete_merged
                        && self
                            .landed(
                                path,
                                &[crate::worktrees::Integration { commit: target }],
                                cancel,
                            )
                            .await?
                            == Some(true)
                    {
                        Rule::DeleteMerged
                    } else {
                        return Err(refused("Work has not landed"));
                    }
                } else if self
                    .landed(
                        path,
                        &[crate::worktrees::Integration { commit: target }],
                        cancel,
                    )
                    .await?
                    == Some(true)
                {
                    Rule::DeleteMerged
                } else {
                    return Err(refused("Work has not landed"));
                }
            }
        };
        Ok(Permit {
            settings: settings.clone(),
            managed: managed.clone(),
            head: tree.head.clone(),
            rule,
            trigger: "manual",
        })
    }

    async fn unpushed(
        &self,
        path: &Path,
        remotes: &[&str],
        cancel: &CancellationToken,
    ) -> Result<String, BackendError> {
        let mut heads = Vec::new();
        for remote in remotes {
            let listed = self
                .cleanup_git(path, &["ls-remote", "--heads", "--", remote], cancel)
                .await?;
            heads.extend(
                listed
                    .lines()
                    .filter_map(|line| line.split('\t').next())
                    .filter(|commit| !commit.is_empty())
                    .map(str::to_owned),
            );
        }
        let mut args = vec![
            "rev-list",
            "--count",
            "HEAD",
            "--not",
            "--remotes",
            "--ignore-missing",
        ];
        args.extend(heads.iter().map(String::as_str));
        Ok(self
            .cleanup_git(path, &args, cancel)
            .await?
            .trim()
            .to_owned())
    }

    async fn integration_target(
        &self,
        path: &Path,
        trees: &[HostWorktree],
        remotes: &[&str],
        cancel: &CancellationToken,
    ) -> Result<String, BackendError> {
        if remotes.is_empty() {
            let main = trees
                .first()
                .filter(|tree| !tree.missing && tree.branch.is_some())
                .ok_or_else(|| refused("Local integration branch is unavailable"))?;
            return Ok(main.head.clone());
        }
        let remote = if remotes.contains(&"origin") {
            "origin"
        } else if remotes.len() == 1 {
            remotes[0]
        } else {
            return Err(refused("Default remote is ambiguous"));
        };
        let symbolic = self
            .cleanup_git(
                path,
                &["ls-remote", "--symref", "--", remote, "HEAD"],
                cancel,
            )
            .await?;
        let branch = symbolic
            .lines()
            .find_map(|line| {
                line.strip_prefix("ref: refs/heads/")
                    .and_then(|line| line.strip_suffix("\tHEAD"))
            })
            .ok_or_else(|| refused("Remote default branch is unavailable"))?;
        self.cleanup_git(
            path,
            &[
                "fetch",
                "--no-tags",
                "--refmap=",
                "--",
                remote,
                &format!("refs/heads/{branch}"),
            ],
            cancel,
        )
        .await?;
        Ok(self
            .cleanup_git(
                path,
                &["rev-parse", "--verify", "FETCH_HEAD^{commit}"],
                cancel,
            )
            .await?
            .trim()
            .to_owned())
    }

    pub(crate) async fn recheck_cleanup(&self, permit: &Permit) -> Result<(), BackendError> {
        let state = self
            .cleanup
            .as_ref()
            .ok_or_else(|| refused("Cleanup unavailable"))?;
        let settings = state.policy().await?;
        if settings != permit.settings {
            return Err(refused("Settings changed since cleanup inspection"));
        }
        let latest = self
            .cleanup_candidate(&permit.managed, &settings, &CancellationToken::new())
            .await?;
        if latest.head != permit.head || latest.rule != permit.rule {
            return Err(refused("Worktree changed since cleanup inspection"));
        }
        Ok(())
    }

    pub(crate) async fn recheck_cleanup_files(&self, permit: &Permit) -> Result<(), BackendError> {
        let state = self
            .cleanup
            .as_ref()
            .ok_or_else(|| refused("Cleanup unavailable"))?;
        if state.policy().await? != permit.settings {
            return Err(refused("Settings changed since cleanup inspection"));
        }
        let path = Path::new(&permit.managed.path);
        if removal::check(path, Some(&permit.managed.identity)).await? != Instance::Same {
            return Err(refused("Worktree instance changed"));
        }
        self.check_local_policy(
            path,
            permit.settings.worktrees_keep_local_changes,
            &CancellationToken::new(),
        )
        .await?;
        let head = self
            .cleanup_git(path, &["rev-parse", "HEAD"], &CancellationToken::new())
            .await?;
        if head.trim() != permit.head {
            return Err(refused("Worktree HEAD changed"));
        }
        Ok(())
    }
}

use std::fs::{self, Metadata};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use minicode_platform::user_files::{rename_no_replace, same_file};
use minicode_protocol::worktrees::{RemovalReason, WorktreeRemovalReview};
use minicode_sessions::api::removal::WorktreeIdentity;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::registration_removal::{find_registration, forget_registration, require_absent};
use super::removal::{Blocker, Target, confirm_missing, pause, processes_blocker};
use super::worktree_git::host_worktrees;
use super::worktrees::{UNPUSHED, WorktreeService};

pub(crate) async fn identity(path: &Path) -> io::Result<String> {
    let checkout = read_checkout(path).await?;
    Ok(fingerprint(&checkout))
}

async fn read_checkout(path: &Path) -> io::Result<[Metadata; 2]> {
    let (folder, link) = tokio::try_join!(
        tokio::fs::symlink_metadata(path),
        tokio::fs::symlink_metadata(path.join(".git")),
    )?;
    if !folder.is_dir() || !link.is_file() {
        return Err(io::Error::other(
            "The checkout is not a linked worktree directory",
        ));
    }
    Ok([folder, link])
}

fn fingerprint(checkout: &[Metadata; 2]) -> String {
    let mut hash = Sha256::new();
    for metadata in checkout {
        hash.update(metadata.dev().to_le_bytes());
        hash.update(metadata.ino().to_le_bytes());
        hash.update(metadata.ctime().to_le_bytes());
        hash.update(metadata.ctime_nsec().to_le_bytes());
    }
    hex::encode(hash.finalize())
}

fn refused(reason: impl Into<String>) -> Blocker {
    (RemovalReason::GitRefused, reason.into())
}

async fn filesystem<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, Blocker> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| refused(error.to_string()))?
        .map_err(|error| refused(error.to_string()))
}

impl WorktreeService {
    pub(crate) async fn validate_removal_review(
        &self,
        target: &Target,
        review: &WorktreeRemovalReview,
    ) -> Result<(), Blocker> {
        let path = &target.tree.path;
        let (branch, head) = match review {
            WorktreeRemovalReview::Missing { branch, head } => {
                if !target.tree.missing {
                    return Err(refused(
                        "The working folder is present. Refresh and review it again.",
                    ));
                }
                (branch, head)
            }
            WorktreeRemovalReview::Clean { branch, head, .. } => (branch, head),
        };
        if target.tree.branch.as_ref() != Some(branch) || target.tree.head != *head {
            return Err(refused(
                "The worktree branch or commit changed. Refresh and review it again.",
            ));
        }
        let WorktreeRemovalReview::Clean {
            identity: approved, ..
        } = review
        else {
            return confirm_missing(path)
                .await
                .map_err(|error| refused(error.message));
        };
        let (observed, now, unpushed) = tokio::join!(
            identity(path),
            self.git
                .checked(path, &["symbolic-ref", "HEAD"], self.git.options()),
            self.git.checked(path, UNPUSHED, self.git.options()),
        );
        if !observed.is_ok_and(|observed| observed == *approved) {
            return Err(refused(
                "The worktree folder changed or could not be verified. Refresh and review it again.",
            ));
        }
        if !now.is_ok_and(|now| now.trim().strip_prefix("refs/heads/") == Some(branch.as_str())) {
            return Err(refused(
                "The worktree branch changed. Refresh and review it again.",
            ));
        }
        if !unpushed.is_ok_and(|count| count.trim() == "0") {
            return Err(refused(
                "The worktree has unpushed commits or its pushes could not be verified.",
            ));
        }
        let now = self
            .git
            .checked(path, &["rev-parse", "HEAD"], self.git.options())
            .await;
        if !now.is_ok_and(|now| now.trim() == head) {
            return Err(refused(
                "The worktree commit changed. Refresh and review it again.",
            ));
        }
        Ok(())
    }

    pub(super) async fn discard_reviewed(
        &self,
        target: &Target,
        review: &WorktreeRemovalReview,
        journal_identity: Option<&WorktreeIdentity>,
    ) -> Result<(), Blocker> {
        let path = &target.tree.path;
        let common = self
            .git
            .checked(
                &target.main,
                &["rev-parse", "--git-common-dir"],
                self.git.options(),
            )
            .await
            .map_err(|error| refused(error.to_string()))?;
        let registry =
            tokio::fs::canonicalize(target.main.join(common.trim_end()).join("worktrees"))
                .await
                .map_err(|error| refused(error.to_string()))?;
        match review {
            WorktreeRemovalReview::Missing { branch, head } => {
                if confirm_missing(path).await.is_err() {
                    return Err(refused(
                        "The working folder is present or its absence could not be verified.",
                    ));
                }
                let branch_ref = format!("refs/heads/{branch}");
                let current = self
                    .git
                    .checked(
                        &target.main,
                        &["rev-parse", "--verify", &branch_ref],
                        self.git.options(),
                    )
                    .await;
                if !current.is_ok_and(|value| value.trim() == head) {
                    return Err(refused(
                        "The worktree commit changed. Refresh and review it again.",
                    ));
                }
                let path = path.clone();
                filesystem(move || {
                    let record = find_registration(&registry, &path)?;
                    forget_registration(&record, &path, &branch_ref, None)
                })
                .await
            }
            WorktreeRemovalReview::Clean {
                identity: approved,
                branch,
                head,
            } => {
                let journal_identity = journal_identity
                    .ok_or_else(|| refused("The checkout has no removal journal identity"))?;
                let record = Path::new(&journal_identity.admin_dir);
                if record.parent() != Some(registry.as_path()) {
                    return Err(refused(
                        "The checkout's Git record is outside the worktree registry",
                    ));
                }
                let checkout = read_checkout(path)
                    .await
                    .map_err(|error| refused(error.to_string()))?;
                if fingerprint(&checkout) != *approved {
                    return Err(refused(
                        "The worktree folder changed. Refresh and review it again.",
                    ));
                }
                let staged = journal_identity
                    .staged_checkout(path)
                    .map_err(|error| refused(error.message))?;
                let root = staged
                    .parent()
                    .ok_or_else(|| refused("The staged worktree has no parent"))?
                    .to_owned();
                let (from, to, holding) = (path.clone(), staged.clone(), root.clone());
                filesystem(move || {
                    fs::DirBuilder::new().mode(0o700).create(&holding)?;
                    if let Err(error) = rename_no_replace(&from, &to) {
                        let _ = fs::remove_dir(&holding);
                        return Err(error);
                    }
                    Ok(())
                })
                .await?;
                pause("workspace.remove.after_checkout_claim").await;
                let branch_ref = format!("refs/heads/{branch}");
                let deletion = async {
                    self.validate_claim(
                        target,
                        &staged,
                        &checkout,
                        journal_identity,
                        &branch_ref,
                        head,
                    )
                    .await?;
                    let staged = staged.clone();
                    filesystem(move || fs::remove_dir_all(staged)).await
                }
                .await;
                if let Err(blocker) = deletion {
                    let (from, to) = (staged.clone(), path.clone());
                    if let Err((_, detail)) =
                        filesystem(move || rename_no_replace(&from, &to)).await
                    {
                        return Err(refused(format!(
                            "{}. Checkout retained at {}: {detail}",
                            blocker.1,
                            staged.display()
                        )));
                    }
                    let _ = tokio::fs::remove_dir(&root).await;
                    return Err(blocker);
                }
                let _ = tokio::fs::remove_dir(&root).await;
                let (path, record, marker) = (
                    path.clone(),
                    record.to_owned(),
                    journal_identity.token.clone(),
                );
                filesystem(move || forget_registration(&record, &path, &branch_ref, Some(&marker)))
                    .await
                    .map_err(|(_, detail)| {
                        refused(format!(
                            "The working folder was removed. Its Git record remains: {detail}"
                        ))
                    })
            }
        }
    }

    async fn validate_claim(
        &self,
        target: &Target,
        staged: &Path,
        checkout: &[Metadata; 2],
        journal_identity: &WorktreeIdentity,
        branch_ref: &str,
        head: &str,
    ) -> Result<(), Blocker> {
        let path = &target.tree.path;
        let actual = read_checkout(staged)
            .await
            .map_err(|error| refused(error.to_string()))?;
        if !actual
            .iter()
            .zip(checkout)
            .all(|(moved, seen)| same_file(moved, seen))
            || !journal_identity
                .matches_staged(path)
                .await
                .map_err(|error| refused(error.message))?
        {
            return Err(refused(
                "The staged checkout is not the worktree that was reviewed.",
            ));
        }
        if let Some(blocker) = processes_blocker(staged).await {
            return Err(blocker);
        }
        let (trees, _) = host_worktrees(&self.git, &target.main, None, &CancellationToken::new())
            .await
            .map_err(|error| refused(error.to_string()))?;
        if trees
            .iter()
            .any(|tree| tree.path != *path && tree.path.starts_with(path))
        {
            return Err((
                RemovalReason::ContainsWorktree,
                "The staged checkout contains another registered worktree.".to_owned(),
            ));
        }
        let admin = PathBuf::from(&journal_identity.admin_dir);
        filesystem(move || {
            require_absent(&admin.join("locked"), "The Git worktree record is locked")?;
            require_absent(
                &admin.join("modules"),
                "This worktree contains initialized submodules",
            )
        })
        .await?;
        let git = |args| {
            let mut options = self.git.options();
            options
                .env
                .0
                .insert("GIT_DIR".into(), journal_identity.admin_dir.clone().into());
            options
                .env
                .0
                .insert("GIT_WORK_TREE".into(), staged.as_os_str().to_owned());
            self.git.checked(staged, args, options)
        };
        let (branch, unpushed, status) = tokio::join!(
            git(&["symbolic-ref", "HEAD"]),
            git(UNPUSHED),
            git(&[
                "status",
                "--porcelain",
                "--untracked-files=normal",
                "--ignore-submodules=none"
            ]),
        );
        if !branch.is_ok_and(|branch| branch.trim() == branch_ref) {
            return Err(refused(
                "The worktree branch changed. Refresh and review it again.",
            ));
        }
        if !unpushed.is_ok_and(|count| count.trim() == "0") {
            return Err(refused(
                "The worktree has unpushed commits or its pushes could not be verified.",
            ));
        }
        if !status.is_ok_and(|status| status.is_empty()) {
            return Err((
                RemovalReason::Dirty,
                "The worktree has local changes or its Git status could not be verified."
                    .to_owned(),
            ));
        }
        if !git(&["rev-parse", "HEAD"])
            .await
            .is_ok_and(|value| value.trim() == head)
        {
            return Err(refused(
                "The worktree commit changed. Refresh and review it again.",
            ));
        }
        Ok(())
    }
}

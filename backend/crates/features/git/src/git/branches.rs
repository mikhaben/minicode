use super::*;

impl GitService {
    pub async fn branches(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<GitBranches, GitServiceError> {
        if !self.is_repo(root, cancel).await? {
            return Ok(GitBranches {
                current: None,
                detached: false,
                branches: Vec::new(),
            });
        }
        let local = self
            .value(root, &["symbolic-ref", "--short", "HEAD"], cancel)
            .await?;
        let sha = self
            .value(root, &["rev-parse", "--short", "HEAD"], cancel)
            .await?;
        let heads = self
            .text(
                root,
                &[
                    "for-each-ref",
                    "--format=%(refname:short)%09%(worktreepath)",
                    "refs/heads",
                ],
                cancel,
            )
            .await?
            .unwrap_or_default();
        let mut worktrees: BTreeMap<String, Option<String>> = heads
            .lines()
            .filter_map(|line| {
                let (name, worktree) = line.split_once('\t').unwrap_or((line, ""));
                (!name.is_empty()).then(|| {
                    let worktree = (!worktree.is_empty()).then(|| worktree.to_owned());
                    (name.to_owned(), worktree)
                })
            })
            .collect();
        if let Some(local) = &local {
            worktrees.entry(local.clone()).or_default();
        }
        let names: BTreeSet<String> = worktrees.keys().cloned().collect();
        let mut branches: Vec<GitBranch> = worktrees
            .into_iter()
            .map(|(name, worktree)| {
                let current = local.as_ref() == Some(&name);
                GitBranch {
                    current,
                    remote: None,
                    worktree: worktree.filter(|_| !current),
                    name,
                }
            })
            .collect();
        let remotes = self
            .text(
                root,
                &["for-each-ref", "--format=%(refname:short)", "refs/remotes"],
                cancel,
            )
            .await?
            .unwrap_or_default();
        for reference in remotes.lines() {
            if let Some((remote, name)) = reference.split_once('/')
                && !remote.is_empty()
                && !name.is_empty()
                && name != "HEAD"
                && !name.ends_with("/HEAD")
                && !names.contains(name)
            {
                branches.push(GitBranch {
                    name: name.to_owned(),
                    current: false,
                    remote: Some(remote.to_owned()),
                    worktree: None,
                });
            }
        }
        branches.sort_by(|a, b| {
            b.current
                .cmp(&a.current)
                .then_with(|| a.remote.is_some().cmp(&b.remote.is_some()))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.remote.cmp(&b.remote))
        });
        Ok(GitBranches {
            detached: local.is_none() && sha.is_some(),
            current: local.or(sha),
            branches,
        })
    }

    pub(super) async fn branch_name(
        &self,
        root: &Path,
        input: &str,
    ) -> Result<String, GitServiceError> {
        let name = input.trim();
        if name.is_empty() {
            return Err(GitServiceError::refused(
                "branch_name_empty",
                "Branch name cannot be empty",
            ));
        }
        self.value(
            root,
            &["check-ref-format", "--branch", name],
            &CancellationToken::new(),
        )
        .await?
        .ok_or_else(|| {
            GitServiceError::refused(
                "branch_name_invalid",
                format!("'{name}' is not a valid branch name"),
            )
        })
    }

    pub(super) async fn hold(&self, root: &Path) -> Result<Option<Box<dyn Send>>, GitServiceError> {
        match &self.checkout {
            Some(fence) => Ok(Some(fence.begin(root).await?)),
            None => Ok(None),
        }
    }

    pub(super) async fn local_changes_block(
        &self,
        root: &Path,
        target: &str,
    ) -> Result<bool, GitServiceError> {
        let cancel = CancellationToken::new();
        let between_args = ["diff", "--name-only", "-z", "HEAD", target, "--"];
        let (between, changed, untracked) = tokio::join!(
            self.text(root, &between_args, &cancel),
            self.text(root, &["diff", "--name-only", "-z", "HEAD", "--"], &cancel),
            self.text(
                root,
                &["ls-files", "-o", "--exclude-standard", "--full-name", "-z"],
                &cancel
            ),
        );
        let between: HashSet<String> = nul_paths(&between?.unwrap_or_default())
            .into_iter()
            .collect();
        let mut local = nul_paths(&changed?.unwrap_or_default())
            .into_iter()
            .chain(nul_paths(&untracked?.unwrap_or_default()));
        Ok(local.any(|path| between.contains(&path)))
    }

    pub(super) async fn switch(
        &self,
        root: &Path,
        args: &[&str],
        target: &str,
    ) -> Result<(), GitServiceError> {
        match self.run(root, args, false).await {
            Ok(_) => Ok(()),
            Err(GitServiceError::Failed(message)) => {
                if self.local_changes_block(root, target).await? {
                    Err(GitServiceError::conflict("local_changes", LOCAL_CHANGES))
                } else {
                    Err(GitServiceError::Failed(message))
                }
            }
            Err(error) => Err(error),
        }
    }

    pub async fn checkout(
        &self,
        root: &Path,
        input: &str,
        remote: Option<&str>,
    ) -> Result<String, GitServiceError> {
        let cancel = CancellationToken::new();
        self.require_repo(root, &cancel).await?;
        let _hold = self.hold(root).await?;
        let name = self.branch_name(root, input).await?;
        let current = self
            .value(root, &["symbolic-ref", "--short", "HEAD"], &cancel)
            .await?;
        if current.as_deref() == Some(name.as_str()) {
            return Ok(name);
        }
        let not_found =
            || GitServiceError::not_found("branch_not_found", format!("Branch {name} not found"));
        let local = format!("refs/heads/{name}");
        let tracking = match remote.map(str::trim).filter(|remote| !remote.is_empty()) {
            Some(remote) => Some(remote.to_owned()),
            None if self.ref_exists(root, &local, &cancel).await? => None,
            None => Some(self.remote(root, &cancel).await?.ok_or_else(not_found)?),
        };
        match tracking {
            Some(remote) => {
                let tracked = format!("refs/remotes/{remote}/{name}");
                if !self.ref_exists(root, &tracked, &cancel).await? {
                    return Err(not_found());
                }
                self.switch(root, &["checkout", "--track", &tracked, "--"], &tracked)
                    .await?;
            }
            None => {
                self.switch(root, &["checkout", name.as_str(), "--"], &name)
                    .await?;
            }
        }
        Ok(name)
    }

    pub async fn create_branch(&self, root: &Path, input: &str) -> Result<String, GitServiceError> {
        let cancel = CancellationToken::new();
        self.require_repo(root, &cancel).await?;
        let _hold = self.hold(root).await?;
        let name = self.branch_name(root, input).await?;
        let current = self
            .value(root, &["symbolic-ref", "--short", "HEAD"], &cancel)
            .await?;
        if current.as_deref() == Some(name.as_str())
            || self
                .ref_exists(root, &format!("refs/heads/{name}"), &cancel)
                .await?
        {
            return Err(GitServiceError::conflict(
                "branch_exists",
                format!("Branch {name} already exists"),
            ));
        }
        self.run(root, &["checkout", "-b", &name], false).await?;
        Ok(name)
    }

    pub async fn stash(&self, root: &Path, message: Option<&str>) -> Result<(), GitServiceError> {
        self.require_repo(root, &CancellationToken::new()).await?;
        let mut args = vec!["stash", "push", "--include-untracked"];
        if let Some(message) = message.map(str::trim).filter(|message| !message.is_empty()) {
            args.extend(["-m", message]);
        }
        self.run(root, &args, false).await.map(drop)
    }
}

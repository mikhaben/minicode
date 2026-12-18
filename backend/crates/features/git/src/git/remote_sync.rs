use super::*;

impl GitService {
    pub(super) async fn strict_read(
        &self,
        root: &Path,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitServiceError> {
        let output = self
            .runner
            .output(root, args, self.options(cancel, false))
            .await?;
        if output.truncated {
            return Err(output_limit(output.stdout_bytes));
        }
        let stderr = output.stderr.trim();
        match output.code {
            Some(0) => String::from_utf8(output.stdout).map(Some).map_err(|_| {
                GitServiceError::Failed(format!("git {} printed non-UTF-8 text", args.join(" ")))
            }),
            Some(1) if stderr.is_empty() => Ok(None),
            _ if stderr.is_empty() => Err(GitServiceError::Failed(format!(
                "git {} failed",
                args.join(" ")
            ))),
            _ => Err(GitServiceError::Failed(stderr.to_owned())),
        }
    }

    pub(super) async fn config_values(
        &self,
        root: &Path,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, GitServiceError> {
        let args: Vec<&str> = ["config", "-z"]
            .into_iter()
            .chain(args.iter().copied())
            .collect();
        Ok(self
            .strict_read(root, &args, cancel)
            .await?
            .map(|text| text.split_terminator('\0').map(str::to_owned).collect())
            .unwrap_or_default())
    }

    pub(super) async fn refuse_mirror(
        &self,
        root: &Path,
        remote: &str,
        cancel: &CancellationToken,
    ) -> Result<(), GitServiceError> {
        let key = format!("remote.{remote}.mirror");
        let mirror = self
            .config_values(root, &["--bool", "--get", &key], cancel)
            .await?
            .pop();
        if mirror.as_deref() == Some("true") {
            return Err(GitServiceError::refused(
                "mirror_remote",
                format!("Remote {remote} is a mirror; Minicode doesn't push to mirrors."),
            ));
        }
        Ok(())
    }

    pub(super) async fn push_target(&self, root: &Path) -> Result<PushTarget, GitServiceError> {
        let cancel = CancellationToken::new();
        self.require_repo(root, &cancel).await?;
        let head = self
            .strict_read(root, &["symbolic-ref", "-q", "HEAD"], &cancel)
            .await?
            .map(|head| head.trim_end_matches('\n').to_owned())
            .unwrap_or_default();
        let Some(branch) = head.strip_prefix("refs/heads/") else {
            return Err(GitServiceError::refused("detached_head", "Not on a branch"));
        };
        let config = |key: &str| format!("branch.{branch}.{key}");
        let mode = self
            .config_values(root, &["--get", "push.default"], &cancel)
            .await?
            .pop();
        let mode = match mode.as_deref() {
            None | Some("simple") => PushMode::Simple,
            Some("nothing") => {
                return Err(GitServiceError::refused(
                    "push_disabled",
                    "push.default is nothing, so this repository pushes no branch by default.",
                ));
            }
            Some("current") => PushMode::Current,
            Some("upstream" | "tracking") => PushMode::Upstream,
            Some("matching") => PushMode::Matching,
            Some(other) => {
                return Err(GitServiceError::refused(
                    "invalid_push_default",
                    format!("push.default is {other:?}, which isn't a mode Git knows."),
                ));
            }
        };
        let fetch_remote = self
            .config_values(root, &["--get", &config("remote")], &cancel)
            .await?
            .pop();
        let merges = self
            .config_values(root, &["--get-all", &config("merge")], &cancel)
            .await?;
        let upstream = match (fetch_remote, merges.as_slice()) {
            (_, [_, _, ..]) => {
                return Err(GitServiceError::refused(
                    "ambiguous_upstream",
                    format!(
                        "Branch {branch} has {} values for branch.{branch}.merge; Minicode pushes \
                         one branch, so keep only the upstream you mean.",
                        merges.len()
                    ),
                ));
            }
            (None, []) => None,
            (Some(remote), [merge]) => Some(Upstream {
                remote,
                merge: merge.clone(),
            }),
            _ => {
                return Err(GitServiceError::refused(
                    "no_upstream",
                    format!(
                        "Branch {branch} has only half an upstream; set both \
                         branch.{branch}.remote and branch.{branch}.merge, or neither."
                    ),
                ));
            }
        };
        if let Some(upstream) = &upstream {
            let branch_ref = upstream.merge.starts_with("refs/heads/")
                && self
                    .strict_read(root, &["check-ref-format", &upstream.merge], &cancel)
                    .await?
                    .is_some();
            if !branch_ref {
                return Err(GitServiceError::Failed(format!(
                    "branch {branch} tracks {}, which isn't a branch Minicode can push to",
                    upstream.merge
                )));
            }
        }
        let mut remote = self
            .config_values(root, &["--get", &config("pushRemote")], &cancel)
            .await?
            .pop();
        if remote.is_none() {
            remote = self
                .config_values(root, &["--get", "remote.pushDefault"], &cancel)
                .await?
                .pop();
        }
        let remote = match remote.or_else(|| upstream.as_ref().map(|up| up.remote.clone())) {
            Some(remote) => remote,
            None => self
                .remote(root, &cancel)
                .await?
                .ok_or_else(|| GitServiceError::refused("no_remote", "No git remote to push to"))?,
        };
        if remote.is_empty() || remote.contains('\n') {
            return Err(GitServiceError::refused(
                "invalid_push_remote",
                format!("Branch {branch} is set to push to {remote:?}, which isn't a remote."),
            ));
        }
        if remote == "." {
            return Err(GitServiceError::refused(
                "local_push_remote",
                format!(
                    "Branch {branch} pushes to \".\", this repository itself; set \
                     branch.{branch}.pushRemote or remote.pushDefault to the remote you mean."
                ),
            ));
        }
        self.refuse_mirror(root, &remote, &cancel).await?;
        let (destination, set_upstream) =
            push_destination(&head, mode, &remote, upstream.as_ref())?;
        Ok(PushTarget {
            remote,
            destination,
            set_upstream,
        })
    }

    pub(super) async fn push_to(
        &self,
        root: &Path,
        target: &PushTarget,
    ) -> Result<(), GitServiceError> {
        let refspec = format!("HEAD:{}", target.destination);
        let mut args = vec!["push"];
        if target.set_upstream {
            args.push("-u");
        }
        args.extend(["--", target.remote.as_str(), refspec.as_str()]);
        self.run(root, &args, false).await.map(drop)
    }

    pub async fn push(&self, root: &Path) -> Result<(), GitServiceError> {
        let target = self.push_target(root).await?;
        self.push_to(root, &target).await
    }

    pub async fn pull(&self, root: &Path) -> Result<(), GitServiceError> {
        if self
            .upstream(root, &CancellationToken::new())
            .await?
            .is_none()
        {
            return Err(GitServiceError::refused(
                "no_upstream",
                "The branch has no upstream to pull from",
            ));
        }
        self.run(root, &["pull", "--ff-only"], false)
            .await
            .map(drop)
    }

    pub async fn sync(&self, root: &Path) -> Result<(), GitServiceError> {
        let target = self.push_target(root).await?;
        if self
            .upstream(root, &CancellationToken::new())
            .await?
            .is_some()
        {
            self.run(root, &["pull", "--no-edit", "--ff"], false)
                .await
                .map_err(with_signing_hint)?;
        }
        self.push_to(root, &target).await
    }
}

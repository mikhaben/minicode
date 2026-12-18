use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::error::GitServiceError;
use minicode_kernel::LimitExceeded;
use minicode_platform::fs::paths::{absolute_path, text};
use minicode_platform::process::command::{CommandError, RunOptions};
use minicode_platform::process::git::{GIT_OUTPUT_BYTES, GitRunner, timed_out};
use minicode_protocol::git::{
    GitBranch, GitBranches, GitChangedFile, GitDiffIndex, GitDiffStats, GitFileDiff, GitFileStatus,
    GitRangeContext, GitStagedContext, GitSync,
};
use minicode_runtime::paths::CheckoutFence;

mod branches;
mod diff_records;
mod diffs;
#[path = "history.rs"]
mod history;
mod remote_sync;
#[cfg(test)]
mod tests;

use self::diff_records::*;

pub(crate) const MAX_CHANGED_FILES: usize = 1000;

const MAX_UNTRACKED_BYTES: u64 = 1024 * 1024;

const MAX_TEXT_BYTES: u64 = 8 * 1024 * 1024;

const TRUNCATED_MARKER: &str = "\n\n[truncated]";
const STAGED_PATCH_BYTES: usize = 49_000;
const RANGE_COMMIT_SUMMARY_BYTES: usize = 19_000;
const DIFF_SUMMARY_BYTES: usize = 19_000;
const RANGE_PATCH_BYTES: usize = 59_000;

const SIGNING_HINT: &str = "Git couldn't sign this commit. Minicode runs git without a terminal, \
     so your signer needs a GUI passphrase prompt (e.g. pinentry-mac) or an unlocked agent.";

const LOCAL_CHANGES: &str = "Your local changes would be overwritten. Commit or stash them first.";

#[derive(Clone)]
pub struct GitService {
    pub runner: GitRunner,
    home: PathBuf,
    checkout: Option<Arc<dyn CheckoutFence>>,
}

enum Side {
    Missing,
    Bytes(Vec<u8>),
    TooLarge,
}

#[derive(Default)]
struct Acc {
    additions: u64,
    deletions: u64,
    staged: bool,
    unstaged: bool,
    untracked: bool,
    status: Option<GitFileStatus>,
}

#[derive(Debug, Clone)]
pub(crate) struct ChangedPath {
    pub relative: String,
    pub status: GitFileStatus,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Clone, Copy)]
enum PushMode {
    Current,
    Upstream,
    Simple,
    Matching,
}

struct Upstream {
    remote: String,
    merge: String,
}

struct PushTarget {
    remote: String,
    destination: String,
    set_upstream: bool,
}

impl GitService {
    pub fn new(runner: GitRunner, home: PathBuf) -> Self {
        Self {
            runner,
            home,
            checkout: None,
        }
    }

    #[must_use]
    pub fn with_checkout_fence(mut self, fence: Arc<dyn CheckoutFence>) -> Self {
        self.checkout = Some(fence);
        self
    }

    pub fn root(&self, cwd: &str) -> Result<PathBuf, GitServiceError> {
        absolute_path(cwd, &self.home)
            .map_err(|error| GitServiceError::refused(error.reason, error.message))
    }

    fn options(&self, cancel: &CancellationToken, literal: bool) -> RunOptions {
        let mut options = self.runner.options();
        options.cancel = cancel.clone();
        if literal {
            options
                .env
                .0
                .insert("GIT_LITERAL_PATHSPECS".into(), "1".into());
        }
        options
    }

    async fn read(
        &self,
        root: &Path,
        args: &[&str],
        options: RunOptions,
    ) -> Result<Option<Vec<u8>>, GitServiceError> {
        match self.runner.output(root, args, options).await {
            Ok(output) if output.truncated => Err(output_limit(output.stdout_bytes)),
            Ok(output) if output.code == Some(0) && !output.truncated => Ok(Some(output.stdout)),
            Ok(_) => Ok(None),
            Err(error @ CommandError::Cancelled) => Err(error.into()),
            Err(error) if timed_out(&error) => Err(error.into()),
            Err(_) => Ok(None),
        }
    }

    async fn text(
        &self,
        root: &Path,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitServiceError> {
        let read = self.read(root, args, self.options(cancel, false)).await?;
        Ok(read.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    }

    async fn literal_text(
        &self,
        root: &Path,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitServiceError> {
        let read = self.read(root, args, self.options(cancel, true)).await?;
        Ok(read.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    }

    async fn read_or_empty(
        &self,
        root: &Path,
        args: &[&str],
        cancel: &CancellationToken,
        literal: bool,
    ) -> Result<String, GitServiceError> {
        let read = self.read(root, args, self.options(cancel, literal)).await?;
        Ok(read
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default())
    }

    async fn capped(
        &self,
        root: &Path,
        args: &[&str],
        cap: usize,
        cancel: &CancellationToken,
    ) -> Result<String, GitServiceError> {
        let mut options = self.options(cancel, false);
        options.max_bytes = cap;
        match self.runner.output(root, args, options).await {
            Ok(output) if output.truncated => {
                let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
                if text.ends_with('\u{FFFD}') {
                    text.pop();
                }
                text.push_str(TRUNCATED_MARKER);
                Ok(text)
            }
            Ok(output) if output.code == Some(0) => {
                Ok(String::from_utf8_lossy(&output.stdout).into_owned())
            }
            Ok(_) => Ok(String::new()),
            Err(error @ CommandError::Cancelled) => Err(error.into()),
            Err(error) if timed_out(&error) => Err(error.into()),
            Err(_) => Ok(String::new()),
        }
    }

    async fn text_or_empty(
        &self,
        root: &Path,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<String, GitServiceError> {
        Ok(self.text(root, args, cancel).await?.unwrap_or_default())
    }

    async fn value(
        &self,
        root: &Path,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitServiceError> {
        Ok(self
            .text(root, args, cancel)
            .await?
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty()))
    }

    async fn folder_prefix(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, GitServiceError> {
        let prefix = self
            .text(root, &["rev-parse", "--show-prefix"], cancel)
            .await?
            .unwrap_or_default();
        Ok(prefix.strip_suffix('\n').unwrap_or(&prefix).to_owned())
    }

    async fn run(
        &self,
        root: &Path,
        args: &[&str],
        literal: bool,
    ) -> Result<String, GitServiceError> {
        let options = self.options(&CancellationToken::new(), literal);
        Ok(self.runner.checked(root, args, options).await?)
    }

    async fn branch_of(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitServiceError> {
        Ok(
            match self
                .value(root, &["symbolic-ref", "--short", "HEAD"], cancel)
                .await?
            {
                Some(branch) => Some(branch),
                None => {
                    self.value(root, &["rev-parse", "--short", "HEAD"], cancel)
                        .await?
                }
            },
        )
    }

    async fn is_repo(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<bool, GitServiceError> {
        Ok(self
            .value(root, &["rev-parse", "--is-inside-work-tree"], cancel)
            .await?
            .as_deref()
            == Some("true"))
    }

    async fn require_repo(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<(), GitServiceError> {
        if self.is_repo(root, cancel).await? {
            Ok(())
        } else {
            Err(GitServiceError::refused(
                "not_a_repository",
                "Not a git repository",
            ))
        }
    }

    async fn remote(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitServiceError> {
        let names = self
            .text(root, &["remote"], cancel)
            .await?
            .unwrap_or_default();
        let names: Vec<&str> = names.split_whitespace().collect();
        Ok(if names.contains(&"origin") {
            Some("origin".to_owned())
        } else {
            names.first().map(|name| (*name).to_owned())
        })
    }

    async fn ref_exists(
        &self,
        root: &Path,
        reference: &str,
        cancel: &CancellationToken,
    ) -> Result<bool, GitServiceError> {
        Ok(self
            .read(
                root,
                &["show-ref", "--verify", "--quiet", reference],
                self.options(cancel, false),
            )
            .await?
            .is_some())
    }

    async fn default_branch(
        &self,
        root: &Path,
        remote: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitServiceError> {
        if let Some(remote) = remote {
            let head = format!("refs/remotes/{remote}/HEAD");
            if let Some(head) = self
                .value(root, &["symbolic-ref", "--short", &head], cancel)
                .await?
            {
                return Ok(Some(match head.split_once('/') {
                    Some((_, branch)) => branch.to_owned(),
                    None => head,
                }));
            }
            for name in ["main", "master"] {
                let reference = format!("refs/remotes/{remote}/{name}");
                if self.ref_exists(root, &reference, cancel).await? {
                    return Ok(Some(name.to_owned()));
                }
            }
        }
        for name in ["main", "master"] {
            let reference = format!("refs/heads/{name}");
            if self.ref_exists(root, &reference, cancel).await? {
                return Ok(Some(name.to_owned()));
            }
        }
        Ok(None)
    }

    async fn counts(
        &self,
        root: &Path,
        base: &str,
        cancel: &CancellationToken,
    ) -> Result<(u64, u64), GitServiceError> {
        let range = format!("{base}...HEAD");
        let counted = self
            .value(
                root,
                &["rev-list", "--left-right", "--count", &range],
                cancel,
            )
            .await?
            .unwrap_or_default();
        let mut numbers = counted
            .split_whitespace()
            .map(|number| number.parse::<u64>().unwrap_or(0));
        let behind = numbers.next().unwrap_or(0);
        let ahead = numbers.next().unwrap_or(0);
        Ok((ahead, behind))
    }

    async fn upstream(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, GitServiceError> {
        self.value(root, &["rev-parse", "--abbrev-ref", "@{upstream}"], cancel)
            .await
    }

    async fn sync_info(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<GitSync, GitServiceError> {
        let remote = self.remote(root, cancel).await?;
        let upstream = self.upstream(root, cancel).await?;
        let default_branch = self.default_branch(root, remote.as_deref(), cancel).await?;
        let base = match (&remote, &default_branch) {
            (Some(remote), Some(branch)) => Some(format!("{remote}/{branch}")),
            _ => None,
        };
        let (ahead, behind) = match (&upstream, &base) {
            (Some(_), _) => self.counts(root, "@{upstream}", cancel).await?,
            (None, Some(base)) => self.counts(root, base, cancel).await?,
            (None, None) => (0, 0),
        };
        let ahead_of_default = match &base {
            Some(base) => self.counts(root, base, cancel).await?.0,
            None => ahead,
        };
        let head_pushed = self
            .value(
                root,
                &[
                    "for-each-ref",
                    "--count=1",
                    "--contains",
                    "HEAD",
                    "refs/remotes",
                ],
                cancel,
            )
            .await?
            .is_some();
        Ok(GitSync {
            remote,
            upstream,
            default_branch,
            ahead,
            behind,
            ahead_of_default,
            head_pushed,
        })
    }

    pub async fn stage_file(&self, root: &Path, relative: &str) -> Result<(), GitServiceError> {
        let relative = resolve_repo_path(relative)?;
        self.run(root, &["add", "--", &relative], true)
            .await
            .map(drop)
    }

    pub async fn unstage_file(&self, root: &Path, relative: &str) -> Result<(), GitServiceError> {
        let relative = resolve_repo_path(relative)?;
        self.run(root, &["restore", "--staged", "--", &relative], true)
            .await
            .map(drop)
    }

    pub async fn stage_contents(
        &self,
        root: &Path,
        relative: &str,
        contents: &str,
    ) -> Result<(), GitServiceError> {
        let relative = resolve_repo_path(relative)?;
        let size = contents.len() as u64;
        if size > MAX_TEXT_BYTES {
            return Err(GitServiceError::Limit {
                limit: LimitExceeded {
                    name: "max_text_file_bytes",
                    limit: MAX_TEXT_BYTES,
                    actual: size,
                },
                sentence: "The staged contents are too large (maximum 8 MB).".to_owned(),
            });
        }
        let mut options = self.options(&CancellationToken::new(), false);
        options.input = Some(contents.as_bytes().to_vec());
        let hash = self
            .runner
            .checked(
                root,
                &["hash-object", "-w", "--path", &relative, "--stdin"],
                options,
            )
            .await?;
        let hash = hash.trim();
        if !matches!(hash.len(), 40 | 64) || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(GitServiceError::Failed(
                "git hash-object returned an invalid hash".to_owned(),
            ));
        }
        let staged = self
            .literal_text(
                root,
                &["ls-files", "--stage", "--", &relative],
                &CancellationToken::new(),
            )
            .await?
            .unwrap_or_default();
        let mode = staged
            .split_whitespace()
            .next()
            .filter(|mode| {
                mode.len() == 6 && mode.bytes().all(|byte| (b'0'..=b'7').contains(&byte))
            })
            .unwrap_or("100644");
        self.run(
            root,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                mode,
                hash,
                &relative,
            ],
            false,
        )
        .await
        .map(drop)
    }

    pub async fn stage_all(&self, root: &Path) -> Result<(), GitServiceError> {
        self.run(root, &["add", "-A", "--", "."], true)
            .await
            .map(drop)
    }

    pub async fn unstage_all(&self, root: &Path) -> Result<(), GitServiceError> {
        self.run(root, &["restore", "--staged", "--", "."], true)
            .await
            .map(drop)
    }

    pub async fn discard_file(&self, root: &Path, relative: &str) -> Result<(), GitServiceError> {
        let relative = resolve_repo_path(relative)?;
        let cancel = CancellationToken::new();
        let tracked = self
            .read(
                root,
                &["ls-files", "--error-unmatch", "--", &relative],
                self.options(&cancel, true),
            )
            .await?
            .is_some();
        if tracked {
            return self
                .run(root, &["restore", "--worktree", "--", &relative], true)
                .await
                .map(drop);
        }
        let listed = self
            .literal_text(root, &["ls-files", "-o", "-z", "--", &relative], &cancel)
            .await?
            .unwrap_or_default();
        if nul_paths(&listed).is_empty() {
            return Ok(());
        }
        let path = root.join(&relative);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => self
                .run(root, &["clean", "-fd", "--", &relative], true)
                .await
                .map(drop),
            Ok(_) => std::fs::remove_file(&path)
                .map_err(|source| GitServiceError::io("discard", &path, source)),
            Err(_) => Ok(()),
        }
    }

    pub async fn discard_all(&self, root: &Path) -> Result<(), GitServiceError> {
        let cancel = CancellationToken::new();
        let (unstaged, untracked) = tokio::join!(
            self.text(root, &["diff", "--name-only", "-z", "--", "."], &cancel),
            self.text(
                root,
                &["ls-files", "-o", "--exclude-standard", "-z", "--", "."],
                &cancel
            ),
        );
        if !nul_paths(&unstaged?.unwrap_or_default()).is_empty() {
            self.run(root, &["restore", "--worktree", "--", "."], true)
                .await?;
        }
        let files: Vec<String> = nul_paths(&untracked?.unwrap_or_default())
            .into_iter()
            .filter(|path| !path.ends_with('/'))
            .collect();
        let mut folders = BTreeSet::new();
        for file in &files {
            let path = root.join(file);
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => return Err(GitServiceError::io("discard", &path, source)),
            }
            let mut folder = Path::new(file).parent();
            while let Some(dir) = folder.filter(|dir| !dir.as_os_str().is_empty()) {
                folders.insert(dir.to_owned());
                folder = dir.parent();
            }
        }
        let mut folders: Vec<PathBuf> = folders.into_iter().collect();
        folders.sort_by_key(|dir| std::cmp::Reverse(dir.as_os_str().len()));
        for dir in folders {
            let _ = std::fs::remove_dir(root.join(dir));
        }
        Ok(())
    }

    pub async fn commit(
        &self,
        root: &Path,
        message: &str,
        amend: bool,
    ) -> Result<(), GitServiceError> {
        let message = message.trim();
        if message.is_empty() {
            return Err(GitServiceError::refused(
                "message_empty",
                "Commit message cannot be empty",
            ));
        }
        let mut args = vec!["commit"];
        if amend {
            args.push("--amend");
        }
        args.extend(["--cleanup=strip", "-m", message]);
        self.run(root, &args, false)
            .await
            .map(drop)
            .map_err(with_signing_hint)
    }

    pub async fn head_message(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, GitServiceError> {
        self.value(
            root,
            &["log", "--no-show-signature", "-1", "--pretty=%B"],
            cancel,
        )
        .await?
        .ok_or_else(|| GitServiceError::refused("no_commits", "No commits yet"))
    }

    pub async fn staged_context(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<GitStagedContext, GitServiceError> {
        let mut summary = self
            .text_or_empty(root, &["diff", "--cached", "--stat", "--", "."], cancel)
            .await?;
        let mut patch = self
            .capped(
                root,
                &["diff", "--cached", "--no-ext-diff", "--", "."],
                STAGED_PATCH_BYTES,
                cancel,
            )
            .await?;
        if summary.trim().is_empty() && patch.trim().is_empty() {
            summary = self
                .text_or_empty(root, &["diff", "HEAD", "--stat", "--", "."], cancel)
                .await?;
            patch = self
                .capped(
                    root,
                    &["diff", "HEAD", "--no-ext-diff", "--", "."],
                    STAGED_PATCH_BYTES,
                    cancel,
                )
                .await?;
            let untracked = self
                .text_or_empty(
                    root,
                    &["ls-files", "--others", "--exclude-standard", "-z"],
                    cancel,
                )
                .await?;
            let untracked = nul_paths(&untracked).join("\n");
            if !untracked.is_empty() {
                if !summary.trim().is_empty() {
                    summary.push('\n');
                }
                summary.push_str("Untracked files:\n");
                summary.push_str(&untracked);
            }
        }
        if summary.trim().is_empty() && patch.trim().is_empty() {
            return Err(GitServiceError::refused(
                "nothing_to_summarize",
                "No changes to summarize",
            ));
        }
        if summary.len() > DIFF_SUMMARY_BYTES {
            let end = (0..=DIFF_SUMMARY_BYTES)
                .rev()
                .find(|end| summary.is_char_boundary(*end))
                .unwrap_or(0);
            summary.truncate(end);
            summary.push_str(TRUNCATED_MARKER);
        }
        Ok(GitStagedContext {
            branch: self.branch_of(root, cancel).await?,
            summary,
            patch,
        })
    }

    pub async fn range_context(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<GitRangeContext, GitServiceError> {
        let head = self
            .value(root, &["symbolic-ref", "--short", "HEAD"], cancel)
            .await?;
        let remote = self.remote(root, cancel).await?;
        let base = self.default_branch(root, remote.as_deref(), cancel).await?;
        let head =
            head.ok_or_else(|| GitServiceError::refused("detached_head", "Not on a branch"))?;
        let base = base.ok_or_else(|| {
            GitServiceError::refused("no_default_branch", "Could not resolve the default branch")
        })?;
        let reference = match &remote {
            Some(remote)
                if self
                    .ref_exists(root, &format!("refs/remotes/{remote}/{base}"), cancel)
                    .await? =>
            {
                format!("{remote}/{base}")
            }
            _ => base.clone(),
        };
        let (commits, merged) = (format!("{reference}..HEAD"), format!("{reference}...HEAD"));
        let commit_summary = self
            .capped(
                root,
                &["log", "--no-show-signature", "--format=%s", &commits],
                RANGE_COMMIT_SUMMARY_BYTES,
                cancel,
            )
            .await?;
        let diff_summary = self
            .capped(
                root,
                &["diff", "--stat", &merged],
                DIFF_SUMMARY_BYTES,
                cancel,
            )
            .await?;
        let diff_patch = self
            .capped(
                root,
                &["diff", "--no-ext-diff", &merged],
                RANGE_PATCH_BYTES,
                cancel,
            )
            .await?;
        if commit_summary.trim().is_empty() && diff_patch.trim().is_empty() {
            return Err(GitServiceError::refused(
                "nothing_to_summarize",
                "No commits to include in a pull request",
            ));
        }
        Ok(GitRangeContext {
            base,
            head,
            commit_summary,
            diff_summary,
            diff_patch,
        })
    }
}

fn diff_args(first: &[&'static str], then: &[&'static str]) -> Vec<&'static str> {
    let mut args = vec!["diff", "--relative"];
    args.extend_from_slice(first);
    args.extend_from_slice(then);
    args.extend(["--", "."]);
    args
}

pub(crate) fn resolve_repo_path(relative: &str) -> Result<String, GitServiceError> {
    let value = relative;
    if !valid_repo_path(value) {
        return Err(GitServiceError::refused("path_invalid", "Invalid path"));
    }
    Ok(value.to_owned())
}

pub(crate) fn valid_repo_path(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('/')
        && !value.contains('\0')
        && !value
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
}

pub(crate) fn output_limit(actual: u64) -> GitServiceError {
    GitServiceError::Limit {
        limit: LimitExceeded {
            name: "git_output_bytes",
            limit: GIT_OUTPUT_BYTES as u64,
            actual,
        },
        sentence: "Git output exceeded its limit".to_owned(),
    }
}

fn missing_blob(code: Option<i32>, stderr: &str) -> bool {
    code == Some(128)
        && (stderr.starts_with("fatal: Not a valid object name ")
            || stderr.starts_with("fatal: invalid object name ")
            || (stderr.starts_with("fatal: path ")
                && (stderr.contains(" does not exist in ")
                    || stderr.contains(" exists on disk, but not in ")
                    || stderr.contains(" does not exist (neither on disk nor in the index)"))))
}

fn with_signing_hint(error: GitServiceError) -> GitServiceError {
    match error {
        GitServiceError::Failed(message)
            if message.contains("failed to sign") || message.contains("ssh-keygen") =>
        {
            GitServiceError::Failed(format!("{message}\n\n{SIGNING_HINT}"))
        }
        other => other,
    }
}

fn push_destination(
    head: &str,
    mode: PushMode,
    remote: &str,
    upstream: Option<&Upstream>,
) -> Result<(String, bool), GitServiceError> {
    let Some(upstream) = upstream else {
        return Ok((head.to_owned(), true));
    };
    let branch = head.strip_prefix("refs/heads/").unwrap_or(head);
    let same_remote = upstream.remote == remote;
    match mode {
        PushMode::Simple if same_remote && upstream.merge != head => Err(GitServiceError::refused(
            "upstream_name_mismatch",
            format!(
                "Branch {head} tracks {} on {remote}, a branch with another name, and \
                     push.default=simple pushes only to the same name. Set the upstream you mean \
                     (git branch --set-upstream-to) or a push remote (branch.{branch}.pushRemote \
                     or remote.pushDefault).",
                upstream.merge
            ),
        )),
        PushMode::Upstream if same_remote => Ok((upstream.merge.clone(), false)),
        PushMode::Upstream => Err(GitServiceError::refused(
            "upstream_remote_mismatch",
            format!(
                "push.default pushes to the upstream, but branch {branch} fetches from {} and \
                 pushes to {remote}.",
                upstream.remote
            ),
        )),
        PushMode::Current | PushMode::Matching | PushMode::Simple => Ok((head.to_owned(), false)),
    }
}

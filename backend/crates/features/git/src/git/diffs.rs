use super::*;

impl GitService {
    pub async fn diff_index(
        &self,
        root: &Path,
        include_sync: bool,
        limit: Option<usize>,
        cancel: &CancellationToken,
    ) -> Result<GitDiffIndex, GitServiceError> {
        const NUMSTAT: [&str; 4] = ["--no-ext-diff", "--numstat", "--no-renames", "-z"];
        const NAME_STATUS: [&str; 4] = ["--no-ext-diff", "--name-status", "--no-renames", "-z"];
        let stats_args = diff_args(&NUMSTAT, &["HEAD"]);
        let names_args = diff_args(&NAME_STATUS, &["HEAD"]);
        let staged_args = diff_args(&["--cached", "--name-only", "--no-renames", "-z"], &[]);
        let unstaged_args = diff_args(&["--name-only", "--no-renames", "-z"], &[]);
        let untracked_args = ["ls-files", "-o", "--exclude-standard", "-z", "--", "."];
        let sync = async {
            if include_sync {
                self.sync_info(root, cancel).await
            } else {
                Ok(GitSync::default())
            }
        };
        let (stats, names, untracked, staged_names, unstaged_names, branch, head, sync) = tokio::join!(
            self.text(root, &stats_args, cancel),
            self.text(root, &names_args, cancel),
            self.text(root, &untracked_args, cancel),
            self.text(root, &staged_args, cancel),
            self.text(root, &unstaged_args, cancel),
            self.branch_of(root, cancel),
            self.value(root, &["rev-parse", "--verify", "HEAD"], cancel),
            sync,
        );
        let stats = stats?;
        let names = names?;
        let untracked = untracked?;
        let head = head?;
        let mut files: BTreeMap<String, Acc> = BTreeMap::new();
        match stats {
            Some(stats) => {
                add_stats(&mut files, &stats);
                add_names(&mut files, &names.unwrap_or_default());
            }
            None => {
                for cached in [&[][..], &["--cached"][..]] {
                    let stats = diff_args(cached, &NUMSTAT);
                    let names = diff_args(cached, &NAME_STATUS);
                    let (stats, names) = tokio::join!(
                        self.text(root, &stats, cancel),
                        self.text(root, &names, cancel)
                    );
                    add_stats(&mut files, &stats?.unwrap_or_default());
                    add_names(&mut files, &names?.unwrap_or_default());
                }
            }
        }
        for relative in nul_paths(&untracked.unwrap_or_default()) {
            files.entry(relative).or_default().untracked = true;
        }
        for relative in nul_paths(&staged_names?.unwrap_or_default()) {
            files.entry(relative).or_default().staged = true;
        }
        for relative in nul_paths(&unstaged_names?.unwrap_or_default()) {
            files.entry(relative).or_default().unstaged = true;
        }
        let (branch, sync) = (branch?, sync?);
        let staged: Vec<&String> = files
            .iter()
            .filter(|(_, value)| value.staged)
            .map(|(path, _)| path)
            .collect();
        let mut unstaged: Vec<(&String, bool)> = files
            .iter()
            .filter(|(_, value)| value.unstaged || value.untracked)
            .map(|(path, value)| (path, value.untracked))
            .collect();
        unstaged.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(b.0)));
        let (staged_total, unstaged_total, total) = (
            staged.len() as u64,
            unstaged.len() as u64,
            files.len() as u64,
        );
        let truncated = limit.is_some_and(|limit| staged.len() > limit || unstaged.len() > limit);
        let shown: Option<HashSet<String>> = match limit {
            Some(limit) if truncated => Some(
                staged
                    .iter()
                    .take(limit)
                    .map(|path| (*path).clone())
                    .chain(unstaged.iter().take(limit).map(|(path, _)| (*path).clone()))
                    .collect(),
            ),
            _ => None,
        };
        let mut out = Vec::new();
        for (relative, value) in files {
            if shown
                .as_ref()
                .is_some_and(|shown| !shown.contains(&relative))
            {
                continue;
            }
            let path = root.join(&relative);
            let additions = if value.untracked {
                untracked_lines(&path).await.unwrap_or(value.additions)
            } else {
                value.additions
            };
            out.push(GitChangedFile {
                path: text(&path),
                status: if value.untracked {
                    GitFileStatus::Untracked
                } else {
                    value.status.unwrap_or(GitFileStatus::Modified)
                },
                additions,
                deletions: value.deletions,
                staged: value.staged,
                unstaged: value.unstaged || value.untracked,
                relative,
            });
        }
        Ok(GitDiffIndex {
            branch,
            head,
            additions: out.iter().map(|file| file.additions).sum(),
            deletions: out.iter().map(|file| file.deletions).sum(),
            files: out,
            truncated,
            total,
            staged_total,
            unstaged_total,
            sync,
        })
    }

    pub(crate) async fn changed_paths(
        &self,
        root: &Path,
        paths: Option<&[String]>,
        cancel: &CancellationToken,
    ) -> Result<(Vec<ChangedPath>, bool, bool), GitServiceError> {
        const NUMSTAT: [&str; 4] = ["--no-ext-diff", "--numstat", "--no-renames", "-z"];
        const NAME_STATUS: [&str; 4] = ["--no-ext-diff", "--name-status", "--no-renames", "-z"];
        let literal = paths.is_some();
        let spec: Vec<&str> = match paths {
            Some(paths) => paths.iter().map(String::as_str).collect(),
            None => vec!["."],
        };
        let diff = |first: &[&'static str], then: &[&'static str]| {
            let mut args = vec!["diff", "--relative"];
            args.extend_from_slice(first);
            args.extend_from_slice(then);
            args.push("--");
            args.extend(spec.iter().copied());
            args
        };
        let mut untracked_args = vec!["ls-files", "-o", "--exclude-standard", "-z", "--"];
        untracked_args.extend(spec.iter().copied());
        let stats_args = diff(&NUMSTAT, &["HEAD"]);
        let names_args = diff(&NAME_STATUS, &["HEAD"]);
        let (stats, names, untracked, head) = tokio::join!(
            self.read(root, &stats_args, self.options(cancel, literal)),
            self.read_or_empty(root, &names_args, cancel, literal),
            self.read(root, &untracked_args, self.options(cancel, literal)),
            self.value(root, &["rev-parse", "--verify", "HEAD"], cancel),
        );
        let (stats, names, untracked, head) = (stats?, names?, untracked?, head?);
        let complete = untracked.is_some() && (stats.is_some() || head.is_none());
        let untracked = untracked
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        let mut files: BTreeMap<String, Acc> = BTreeMap::new();
        match stats {
            Some(stats) => {
                add_stats(&mut files, &String::from_utf8_lossy(&stats));
                add_names(&mut files, &names);
            }
            None => {
                for cached in [&[][..], &["--cached"][..]] {
                    let (stats, names) = (diff(cached, &NUMSTAT), diff(cached, &NAME_STATUS));
                    let (stats, names) = tokio::join!(
                        self.read_or_empty(root, &stats, cancel, literal),
                        self.read_or_empty(root, &names, cancel, literal)
                    );
                    add_stats(&mut files, &stats?);
                    add_names(&mut files, &names?);
                }
            }
        }
        for relative in nul_paths(&untracked) {
            files.entry(relative).or_default().untracked = true;
        }
        let has_head = head.is_some();
        let changed = files
            .into_iter()
            .map(|(relative, value)| ChangedPath {
                relative,
                status: if value.untracked {
                    GitFileStatus::Untracked
                } else {
                    value.status.unwrap_or(GitFileStatus::Modified)
                },
                additions: if value.untracked { 0 } else { value.additions },
                deletions: value.deletions,
            })
            .collect();
        Ok((changed, has_head, complete))
    }

    pub async fn diff_stats(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<GitDiffStats, GitServiceError> {
        if !self.is_repo(root, cancel).await? {
            return Ok(GitDiffStats {
                files: 0,
                additions: 0,
                deletions: 0,
            });
        }
        let mut files: BTreeMap<String, Acc> = BTreeMap::new();
        let net = [
            "diff",
            "--no-ext-diff",
            "--numstat",
            "--no-renames",
            "-z",
            "HEAD",
            "--",
            ".",
        ];
        match self.text(root, &net, cancel).await? {
            Some(net) => add_stats(&mut files, &net),
            None => {
                for cached in [&[][..], &["--cached"][..]] {
                    let mut args = vec!["diff", "--no-ext-diff", "--numstat", "--no-renames", "-z"];
                    args.extend_from_slice(cached);
                    args.extend(["--", "."]);
                    add_stats(
                        &mut files,
                        &self.text(root, &args, cancel).await?.unwrap_or_default(),
                    );
                }
            }
        }
        let untracked = self
            .text(
                root,
                &["ls-files", "-o", "--exclude-standard", "-z", "--", "."],
                cancel,
            )
            .await?
            .unwrap_or_default();
        for relative in nul_paths(&untracked) {
            let path = root.join(&relative);
            let counts = files.entry(relative).or_default();
            if counts.additions == 0
                && let Some(lines) = untracked_lines(&path).await
            {
                counts.additions = lines;
            }
        }
        Ok(GitDiffStats {
            files: files.len() as u64,
            additions: files.values().map(|file| file.additions).sum(),
            deletions: files.values().map(|file| file.deletions).sum(),
        })
    }

    pub(super) async fn blob(
        &self,
        root: &Path,
        spec: &str,
        cancel: &CancellationToken,
    ) -> Result<Side, GitServiceError> {
        let mut options = self.options(cancel, false);
        options.max_bytes = MAX_TEXT_BYTES as usize + 1;
        match self
            .runner
            .output(root, &["cat-file", "-p", spec], options)
            .await
        {
            Ok(output) if output.truncated || output.stdout.len() as u64 > MAX_TEXT_BYTES => {
                Ok(Side::TooLarge)
            }
            Ok(output) if output.code == Some(0) => Ok(Side::Bytes(output.stdout)),
            Ok(output) if missing_blob(output.code, &output.stderr) => Ok(Side::Missing),
            Ok(output) => Err(GitServiceError::Failed(
                if output.stderr.trim().is_empty() {
                    format!("git cat-file failed with exit {:?}", output.code)
                } else {
                    output.stderr.trim().to_owned()
                },
            )),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn file_diff(
        &self,
        root: &Path,
        relative: &str,
        staged: bool,
        cancel: &CancellationToken,
    ) -> Result<GitFileDiff, GitServiceError> {
        let relative = resolve_repo_path(relative)?;
        self.require_repo(root, cancel).await?;
        let prefix = self.folder_prefix(root, cancel).await?;
        let base = if staged { "HEAD" } else { "" };
        let original = self
            .blob(root, &format!("{base}:{prefix}{relative}"), cancel)
            .await?;
        let current = if staged {
            self.blob(root, &format!(":{prefix}{relative}"), cancel)
                .await?
        } else {
            working_side(root, &relative).await?
        };
        Ok(diff_sides(root, relative, original, current, staged, false))
    }

    pub(super) async fn peel(
        &self,
        root: &Path,
        spec: &str,
        cancel: &CancellationToken,
    ) -> Result<String, GitServiceError> {
        let sha = spec.trim();
        if !(4..=40).contains(&sha.len()) || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(GitServiceError::refused("commit_invalid", "Invalid commit"));
        }
        let peeled = format!("{sha}^{{commit}}");
        self.value(root, &["rev-parse", "--verify", &peeled], cancel)
            .await?
            .ok_or_else(|| GitServiceError::not_found("commit_not_found", "Unknown commit"))
    }

    pub(super) async fn commit_range(
        &self,
        root: &Path,
        spec: &str,
        cancel: &CancellationToken,
    ) -> Result<(String, Option<String>), GitServiceError> {
        self.require_repo(root, cancel).await?;
        let sha = self.peel(root, spec, cancel).await?;
        let parent = format!("{sha}^");
        let parent = self
            .value(root, &["rev-parse", "--verify", &parent], cancel)
            .await?;
        Ok((sha, parent))
    }

    pub async fn commit_files(
        &self,
        root: &Path,
        spec: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<GitChangedFile>, GitServiceError> {
        let (sha, parent) = self.commit_range(root, spec, cancel).await?;
        let range: Vec<&str> = match &parent {
            Some(parent) => vec!["diff", parent.as_str(), sha.as_str()],
            None => vec!["diff-tree", "--root", "--no-commit-id", "-r", sha.as_str()],
        };
        let mut stats = range.clone();
        stats.extend(["--relative", "--no-renames", "--numstat", "-z", "--", "."]);
        let mut names = range;
        names.extend([
            "--relative",
            "--no-renames",
            "--name-status",
            "-z",
            "--",
            ".",
        ]);
        let mut counts: BTreeMap<String, Acc> = BTreeMap::new();
        add_stats(
            &mut counts,
            &self.text(root, &stats, cancel).await?.unwrap_or_default(),
        );
        let names = self.text(root, &names, cancel).await?.unwrap_or_default();
        let mut files: Vec<GitChangedFile> = name_status_records(&names)
            .into_iter()
            .map(|(code, relative)| {
                let counted = counts.get(&relative);
                GitChangedFile {
                    path: text(&root.join(&relative)),
                    status: match code.as_str() {
                        "A" => GitFileStatus::Added,
                        "D" => GitFileStatus::Deleted,
                        _ => GitFileStatus::Modified,
                    },
                    additions: counted.map_or(0, |counted| counted.additions),
                    deletions: counted.map_or(0, |counted| counted.deletions),
                    staged: false,
                    unstaged: false,
                    relative,
                }
            })
            .collect();
        files.sort_by(|a, b| a.relative.cmp(&b.relative));
        Ok(files)
    }

    pub async fn commit_file_diff(
        &self,
        root: &Path,
        spec: &str,
        relative: &str,
        cancel: &CancellationToken,
    ) -> Result<GitFileDiff, GitServiceError> {
        let relative = resolve_repo_path(relative)?;
        let (sha, parent) = self.commit_range(root, spec, cancel).await?;
        let prefix = self.folder_prefix(root, cancel).await?;
        let original = match parent {
            Some(parent) => {
                self.blob(root, &format!("{parent}:{prefix}{relative}"), cancel)
                    .await?
            }
            None => Side::Missing,
        };
        let current = self
            .blob(root, &format!("{sha}:{prefix}{relative}"), cancel)
            .await?;
        Ok(diff_sides(root, relative, original, current, true, true))
    }
}

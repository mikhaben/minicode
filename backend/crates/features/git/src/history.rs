use std::path::Path;

use tokio_util::sync::CancellationToken;

use super::GitService;
use crate::error::GitServiceError;
use minicode_kernel::LimitExceeded;
use minicode_platform::process::git::checked_text;
use minicode_protocol::git::{
    GitCommit, GitCommitDetails, GitCommitter, GitHistory, GitHistoryCursor, GitRef, GitRefKind,
};

const DEFAULT_HISTORY: u32 = 200;
const MAX_HISTORY: u32 = 500;
const MAX_TIPS: usize = 3;
const COMMIT_ID_LENGTHS: [usize; 2] = [40, 64];
const ABBREVIATED_ID_LENGTHS: std::ops::RangeInclusive<usize> = 4..=40;
const BODY_BYTES: usize = super::RANGE_COMMIT_SUMMARY_BYTES;
const BODY_READ_SLACK: usize = 8;

impl GitService {
    pub async fn history(
        &self,
        root: &Path,
        limit: Option<u32>,
        after: Option<&GitHistoryCursor>,
        cancel: &CancellationToken,
    ) -> Result<GitHistory, GitServiceError> {
        let limit = limit.unwrap_or(DEFAULT_HISTORY);
        if limit > MAX_HISTORY {
            return Err(GitServiceError::Limit {
                limit: LimitExceeded {
                    name: "git_history_commits",
                    limit: u64::from(MAX_HISTORY),
                    actual: u64::from(limit),
                },
                sentence: "Too many commits asked for.".to_owned(),
            });
        }
        if let Some(after) = after
            && !listed_tips(&after.tips)
        {
            return Err(GitServiceError::refused("commit_invalid", "Invalid commit"));
        }
        let empty = GitHistory {
            head: None,
            commits: Vec::new(),
            next: None,
        };
        if !self.is_repo(root, cancel).await? {
            return Ok(empty);
        }
        let head = self
            .value(root, &["rev-parse", "--verify", "HEAD"], cancel)
            .await?;
        let tips = match after {
            Some(after) => after.tips.clone(),
            None => match &head {
                Some(head) => self.tips(root, head, cancel).await?,
                None => return Ok(empty),
            },
        };
        let skip = after.map_or(0, |after| after.skip);
        let remotes: Vec<String> = self
            .text(root, &["remote"], cancel)
            .await?
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        let count = format!("--max-count={}", limit.max(1) + 1);
        let skipped = format!("--skip={skip}");
        let mut args = vec![
            "log",
            "--no-show-signature",
            "--topo-order",
            "--decorate=short",
            count.as_str(),
            skipped.as_str(),
            "--format=%H%x00%h%x00%P%x00%an%x00%ae%x00%at%x00%D%x00%s%x1e",
        ];
        args.push("--end-of-options");
        args.extend(tips.iter().map(String::as_str));
        args.push("--");
        let output = match self.text(root, &args, cancel).await? {
            Some(output) => output,
            None if after.is_some() => {
                return Err(GitServiceError::not_found(
                    "commit_not_found",
                    "Unknown commit",
                ));
            }
            None => String::new(),
        };
        let mut commits: Vec<GitCommit> = output
            .split('\x1e')
            .filter_map(|record| {
                let fields: Vec<&str> = record.trim().split('\0').collect();
                if fields.len() < 7 {
                    return None;
                }
                let (sha, decorations) = (fields[0], fields[6]);
                Some(GitCommit {
                    sha: sha.to_owned(),
                    short_sha: if fields[1].is_empty() {
                        sha.chars().take(7).collect()
                    } else {
                        fields[1].to_owned()
                    },
                    parents: fields[2].split_whitespace().map(str::to_owned).collect(),
                    author: fields[3].to_owned(),
                    author_email: fields[4].to_owned(),
                    timestamp: fields[5].parse().unwrap_or(0),
                    subject: fields.get(7).copied().unwrap_or_default().to_owned(),
                    refs: parse_decorations(decorations, &remotes),
                    head: head.as_deref() == Some(sha)
                        || decorations.contains("HEAD -> ")
                        || decorations.split(',').any(|part| part.trim() == "HEAD"),
                })
            })
            .collect();
        let page = limit.max(1) as usize;
        let next = (commits.len() > page).then(|| GitHistoryCursor {
            tips,
            skip: skip.saturating_add(page as u32),
        });
        commits.truncate(page);
        Ok(GitHistory {
            head,
            commits,
            next,
        })
    }

    pub async fn commit_details(
        &self,
        root: &Path,
        spec: &str,
        cancel: &CancellationToken,
    ) -> Result<GitCommitDetails, GitServiceError> {
        let sha = spec.trim();
        if !named_commit(sha) {
            return Err(GitServiceError::refused("commit_invalid", "Invalid commit"));
        }
        self.require_repo(root, cancel).await?;
        let unknown = || GitServiceError::not_found("commit_not_found", "Unknown commit");
        let peeled = format!("{sha}^{{commit}}");
        let id = self
            .value(root, &["rev-parse", "--verify", "--quiet", &peeled], cancel)
            .await?
            .ok_or_else(unknown)?;
        let who = self
            .runner
            .checked(
                root,
                &one_commit("--format=%cn%x00%ce%x00%ct", &id),
                self.options(cancel, false),
            )
            .await?;
        let mut fields = who.trim_end_matches('\n').split('\0');
        let committer = GitCommitter {
            name: fields.next().unwrap_or_default().to_owned(),
            email: fields.next().unwrap_or_default().to_owned(),
            timestamp: fields
                .next()
                .and_then(|time| time.parse().ok())
                .unwrap_or(0),
        };
        let (mut text, mut stopped) = self
            .body(root, &id, BODY_BYTES + BODY_READ_SLACK, cancel)
            .await?;
        if stopped && text.trim_end().len() <= BODY_BYTES {
            let size = self
                .runner
                .checked(root, &["cat-file", "-s", &id], self.options(cancel, false))
                .await?;
            let size = size.trim().parse::<usize>().map_err(|_| {
                GitServiceError::Failed(format!("git cat-file -s {id} printed {size:?}"))
            })?;
            (text, stopped) = self.body(root, &id, size, cancel).await?;
        }
        let whole = text.trim_end();
        let truncated = stopped || whole.len() > BODY_BYTES;
        let mut cut = whole.len().min(BODY_BYTES);
        while !whole.is_char_boundary(cut) {
            cut -= 1;
        }
        Ok(GitCommitDetails {
            body: whole[..cut].trim_end().to_owned(),
            truncated,
            committer,
        })
    }

    async fn body(
        &self,
        root: &Path,
        id: &str,
        cap: usize,
        cancel: &CancellationToken,
    ) -> Result<(String, bool), GitServiceError> {
        let args = one_commit("--format=%b", id);
        let mut options = self.options(cancel, false);
        options.max_bytes = cap;
        let read = self.runner.output(root, &args, options).await?;
        if read.truncated {
            return Ok((String::from_utf8_lossy(&read.stdout).into_owned(), true));
        }
        Ok((checked_text(read, &args, cap)?, false))
    }

    async fn tips(
        &self,
        root: &Path,
        head: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, GitServiceError> {
        let mut names = Vec::new();
        if self.upstream(root, cancel).await?.is_some() {
            names.push("@{upstream}".to_owned());
        }
        let remote = self.remote(root, cancel).await?;
        let branch = self.default_branch(root, remote.as_deref(), cancel).await?;
        if let (Some(remote), Some(branch)) = (&remote, &branch)
            && self
                .ref_exists(root, &format!("refs/remotes/{remote}/{branch}"), cancel)
                .await?
        {
            names.push(format!("{remote}/{branch}"));
        }
        let mut tips = vec![head.to_owned()];
        for name in names {
            let peeled = format!("{name}^{{commit}}");
            if let Some(sha) = self
                .value(root, &["rev-parse", "--verify", &peeled], cancel)
                .await?
                && !tips.contains(&sha)
            {
                tips.push(sha);
            }
        }
        Ok(tips)
    }
}

fn one_commit<'a>(format: &'a str, id: &'a str) -> [&'a str; 7] {
    [
        "log",
        "-1",
        "--no-show-signature",
        format,
        "--end-of-options",
        id,
        "--",
    ]
}

fn named_commit(sha: &str) -> bool {
    (ABBREVIATED_ID_LENGTHS.contains(&sha.len()) || COMMIT_ID_LENGTHS.contains(&sha.len()))
        && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn listed_tips(tips: &[String]) -> bool {
    (1..=MAX_TIPS).contains(&tips.len())
        && tips.iter().all(|tip| {
            COMMIT_ID_LENGTHS.contains(&tip.len())
                && tip
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}

pub(crate) fn parse_decorations(raw: &str, remotes: &[String]) -> Vec<GitRef> {
    raw.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty() && *part != "HEAD" && !part.ends_with("/HEAD"))
        .map(|part| {
            if let Some(name) = part.strip_prefix("HEAD -> ") {
                GitRef {
                    name: name.to_owned(),
                    kind: GitRefKind::Local,
                }
            } else if let Some(name) = part.strip_prefix("tag: ") {
                GitRef {
                    name: name.to_owned(),
                    kind: GitRefKind::Tag,
                }
            } else {
                let remote = remotes
                    .iter()
                    .any(|remote| part == remote || part.starts_with(&format!("{remote}/")));
                GitRef {
                    name: part.to_owned(),
                    kind: if remote {
                        GitRefKind::Remote
                    } else {
                        GitRefKind::Local
                    },
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decorations_name_their_kind() {
        let remotes = vec!["origin".to_owned()];
        let refs = parse_decorations(
            "HEAD -> main, origin/main, origin/HEAD, tag: v1.0, feature",
            &remotes,
        );
        let refs: Vec<(&str, GitRefKind)> = refs
            .iter()
            .map(|reference| (reference.name.as_str(), reference.kind))
            .collect();
        assert_eq!(
            refs,
            [
                ("main", GitRefKind::Local),
                ("origin/main", GitRefKind::Remote),
                ("v1.0", GitRefKind::Tag),
                ("feature", GitRefKind::Local),
            ]
        );
    }
}

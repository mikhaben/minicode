use minicode_kernel::LogCause;
use std::io::Write;
use std::path::Path;

use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use super::{Call, Github, READ};
use crate::git_remote::{Capped, GH_OUTPUT};
use crate::helpers::redact;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::fs::{create_private_file, ensure_private_dir};
use minicode_protocol::git::GitPr;

const PR_LIST_LIMIT: &str = "20";

const PULLS: Call = Call {
    allow_empty: true,
    ..READ
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrRow {
    number: u64,
    title: String,
    url: String,
    state: String,
    head_repository_owner: Option<PrOwner>,
}

#[derive(Deserialize)]
struct PrOwner {
    login: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoView {
    name_with_owner: String,
}

impl Github {
    async fn pull_gh(
        &self,
        root: &Path,
        args: &[&str],
        call: Call,
        cancel: Option<&CancellationToken>,
    ) -> Result<String, BackendError> {
        let output = self.gh(root, args, call, cancel).await?;
        if output.truncated {
            let cut = Capped::TooLong {
                observed: output.stdout_bytes,
            };
            cut.within(GH_OUTPUT, call.mutation)?;
        }
        let secrets = &self.git.secrets;
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if output.code != Some(0) {
            let stderr = output.stderr.trim();
            let message = if !stderr.is_empty() {
                stderr.to_owned()
            } else if !stdout.is_empty() {
                stdout
            } else {
                format!("gh {} failed", args.join(" "))
            };
            let mut error = BackendError::new(ErrorCode::Internal, redact(&message, secrets));
            error.uncertain = call.mutation;
            return Err(error);
        }
        if stdout.is_empty() {
            let mut error = BackendError::new(ErrorCode::Internal, "gh returned no output");
            error.uncertain = call.mutation;
            return Err(error);
        }
        Ok(redact(&stdout, secrets))
    }

    pub(crate) async fn repo(
        &self,
        root: &Path,
        cancel: Option<&CancellationToken>,
    ) -> Result<String, BackendError> {
        let json = self
            .pull_gh(
                root,
                &["repo", "view", "--json", "nameWithOwner"],
                PULLS,
                cancel,
            )
            .await?;
        let view: RepoView = serde_json::from_str(&json).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("gh repo view answered unreadable JSON: {error}"),
            )
        })?;
        Ok(view.name_with_owner)
    }

    async fn branch(&self, root: &Path) -> Result<Option<String>, BackendError> {
        let Ok(exit) = self
            .git
            .exit(
                root,
                &["symbolic-ref", "--short", "-q", "HEAD"],
                GH_OUTPUT,
                &[],
            )
            .await
        else {
            return Ok(None);
        };
        match (exit.code, exit.stdout) {
            (Some(0), Capped::Output(text)) if !text.trim().is_empty() => {
                Ok(Some(text.trim().to_owned()))
            }
            (Some(1), _) => Err(BackendError::new(ErrorCode::BadRequest, "Not on a branch")
                .with_reason("detached_head")),
            _ => Ok(None),
        }
    }

    pub(crate) async fn pr_status(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<Option<GitPr>, BackendError> {
        let Some(branch) = self.branch(root).await? else {
            return Ok(None);
        };
        Ok(self.branch_pr(root, &branch, cancel).await)
    }

    async fn branch_pr(
        &self,
        root: &Path,
        branch: &str,
        cancel: &CancellationToken,
    ) -> Option<GitPr> {
        let repo = self.repo(root, Some(cancel)).await.ok()?;
        let owner = pr_head_owner(&repo)?;
        let list = self
            .pull_gh(
                root,
                &[
                    "pr",
                    "list",
                    "--head",
                    branch,
                    "--json",
                    "number,title,url,state,headRepositoryOwner",
                    "--limit",
                    PR_LIST_LIMIT,
                    "--state",
                    "all",
                ],
                PULLS,
                Some(cancel),
            )
            .await
            .ok()?;
        parse_pr_list(&list, owner)
    }

    pub(crate) async fn pr_create(
        &self,
        root: &Path,
        title: &str,
        body: &str,
        base: &str,
        head: &str,
    ) -> Result<String, BackendError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "Pull request title cannot be empty",
            )
            .with_reason("title_empty"));
        }
        ensure_private_dir(&self.run_dir)
            .map_err(|source| io_failure("create", &self.run_dir, &source))?;
        let path = self
            .run_dir
            .join(format!("pr-body-{}.md", uuid::Uuid::new_v4()));
        let written = create_private_file(&path).and_then(|mut file| {
            file.write_all(body.trim().as_bytes())?;
            file.sync_all()
        });
        let output = match written {
            Ok(()) => {
                let body_file = path.to_string_lossy();
                self.pull_gh(
                    root,
                    &[
                        "pr",
                        "create",
                        "--title",
                        title,
                        "--body-file",
                        &body_file,
                        "--base",
                        base.trim(),
                        "--head",
                        head.trim(),
                    ],
                    Call {
                        mutation: true,
                        ..PULLS
                    },
                    None,
                )
                .await
            }
            Err(source) => Err(io_failure("write", &path, &source)),
        };
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!(
                error_kind = %error.cause(),
                event = "github.pr_body",
                subsystem = "forges",
                outcome = "error",
                "cannot remove {}: {error}",
                path.display()
            ),
        }
        let output = output?;
        output
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| line.starts_with("http://") || line.starts_with("https://"))
            .map(str::to_owned)
            .ok_or_else(|| BackendError::new(ErrorCode::Internal, output.clone()).uncertain())
    }
}

fn io_failure(op: &str, path: &Path, source: &std::io::Error) -> BackendError {
    let code = match source.kind() {
        std::io::ErrorKind::NotFound => ErrorCode::NotFound,
        std::io::ErrorKind::PermissionDenied => ErrorCode::Forbidden,
        std::io::ErrorKind::AlreadyExists => ErrorCode::Conflict,
        _ => ErrorCode::Internal,
    };
    BackendError::new(code, format!("{op} {}: {source}", path.display()))
}

pub(crate) fn pr_head_owner(repo: &str) -> Option<&str> {
    match repo.split('/').collect::<Vec<_>>().as_slice() {
        [owner, name] if !owner.trim().is_empty() && !name.trim().is_empty() => Some(owner),
        _ => None,
    }
}

pub(crate) fn parse_pr_list(json: &str, owner: &str) -> Option<GitPr> {
    let rows: Vec<PrRow> = serde_json::from_str(json).ok()?;
    let rows: Vec<GitPr> = rows
        .into_iter()
        .filter(|row| {
            row.head_repository_owner
                .as_ref()
                .is_some_and(|head| head.login.eq_ignore_ascii_case(owner))
        })
        .map(|row| GitPr {
            number: row.number,
            title: row.title,
            url: row.url,
            state: row.state.to_lowercase(),
        })
        .collect();
    rows.iter()
        .find(|pr| pr.state == "open")
        .or(rows.first())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_open_pull_request_comes_first() {
        let json = r#"[{"number":1,"title":"Old","url":"u1","state":"CLOSED","headRepositoryOwner":{"login":"acme"}},
            {"number":2,"title":"New","url":"u2","state":"OPEN","headRepositoryOwner":{"login":"acme"}}]"#;
        let pr = parse_pr_list(json, "acme").unwrap();
        assert_eq!((pr.number, pr.state.as_str()), (2, "open"));
        let first = parse_pr_list(
            r#"[{"number":3,"title":"T","url":"u","state":"MERGED","headRepositoryOwner":{"login":"acme"}}]"#,
            "acme",
        );
        assert_eq!(first.map(|pr| pr.state), Some("merged".to_owned()));
        assert_eq!(parse_pr_list("[]", "acme"), None);
        assert_eq!(parse_pr_list("not json", "acme"), None);
        assert_eq!(parse_pr_list(r#"[{"number":"x"}]"#, "acme"), None);
    }

    #[test]
    fn a_fork_pull_request_from_the_same_branch_name_is_not_the_branchs() {
        let json = r#"[{"number":7,"title":"Fork","url":"u7","state":"OPEN","headRepositoryOwner":{"login":"someone"}},
            {"number":8,"title":"Own","url":"u8","state":"CLOSED","headRepositoryOwner":{"login":"Acme"}}]"#;
        assert_eq!(parse_pr_list(json, "acme").map(|pr| pr.number), Some(8));
    }

    #[test]
    fn the_head_filter_needs_owner_and_name() {
        assert_eq!(pr_head_owner("acme/app"), Some("acme"));
        for bad in ["app", "a/b/c", "/app", "acme/ "] {
            assert_eq!(pr_head_owner(bad), None, "{bad}");
        }
    }
}

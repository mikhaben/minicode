use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::forge::{ForgeError, ForgeResult, stopped};
use super::helpers::redact;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{EnvMap, LimitExceeded};
use minicode_platform::fs::paths::expand_home;
use minicode_platform::process::command::{CommandError, CommandOutput};
use minicode_platform::process::git::GitRunner;
use minicode_platform::process::within_deadline;

pub(super) const DEADLINE: Duration = Duration::from_secs(30);
pub(crate) const GH_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_DIFF_BYTES: usize = 2 * 1024 * 1024;
const TOKEN_VARIABLES: [&str; 4] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
];

#[derive(Clone, Copy)]
pub(crate) struct Cap {
    name: &'static str,
    pub(super) bytes: usize,
}

pub(crate) const GH_OUTPUT: Cap = Cap {
    name: "max_gh_output_bytes",
    bytes: GH_OUTPUT_BYTES,
};

pub(crate) const DIFF: Cap = Cap {
    name: "max_diff_bytes",
    bytes: MAX_DIFF_BYTES,
};

pub(crate) enum Capped {
    Output(String),
    TooLong { observed: u64 },
}

impl Capped {
    pub(super) fn within(self, cap: Cap, mutation: bool) -> ForgeResult<String> {
        match self {
            Capped::Output(output) => Ok(output),
            Capped::TooLong { observed } => {
                let exceeded = LimitExceeded {
                    name: cap.name,
                    limit: cap.bytes as u64,
                    actual: observed,
                };
                Err(if mutation {
                    BackendError::limit(
                        exceeded,
                        "The answer to the change was too long, so its outcome is unknown:",
                    )
                    .uncertain()
                } else {
                    BackendError::limit(exceeded, "The answer was too long:")
                }
                .into())
            }
        }
    }
}

#[derive(Clone)]
pub struct ForgeGit {
    pub(super) runner: GitRunner,
    pub(super) home: PathBuf,
    pub(super) secrets: std::sync::Arc<[String]>,
    pub(super) stop: CancellationToken,
}

pub(crate) struct GitExit {
    pub stdout: Capped,
    pub code: Option<i32>,
}

impl ForgeGit {
    pub fn new(
        runner: GitRunner,
        home: PathBuf,
        inherited: &EnvMap,
        stop: CancellationToken,
    ) -> ForgeGit {
        let secrets = TOKEN_VARIABLES
            .iter()
            .filter_map(|key| inherited.0.get(std::ffi::OsStr::new(key)))
            .map(|value| value.to_string_lossy().into_owned())
            .filter(|value| !value.is_empty())
            .collect();
        ForgeGit {
            runner,
            home,
            secrets,
            stop,
        }
    }

    pub(super) fn cwd(&self, cwd: &str) -> PathBuf {
        expand_home(cwd, &self.home)
    }

    async fn command(
        &self,
        root: &Path,
        args: &[&str],
        cap: Cap,
        env: &[(&str, &str)],
    ) -> ForgeResult<CommandOutput> {
        let mut options = self.runner.options();
        let cancel = self.stop.child_token();
        options.cancel = cancel.clone();
        options.max_bytes = cap.bytes;
        for (key, value) in env {
            options.env.0.insert((*key).into(), (*value).into());
        }
        let (result, timed_out) =
            within_deadline(self.runner.output(root, args, options), &cancel, DEADLINE).await;
        result.map_err(|error| match error {
            CommandError::Cancelled if timed_out => ForgeError::from(BackendError::new(
                ErrorCode::Timeout,
                format!(
                    "git {} exceeded its deadline: execution_timeout_ms={}",
                    args.first().copied().unwrap_or(""),
                    DEADLINE.as_millis()
                ),
            )),
            CommandError::Cancelled => stopped().into(),
            CommandError::Limit(exceeded) => {
                BackendError::limit(exceeded, "git wrote too much to stderr:").into()
            }
            CommandError::Refused(error) => error.into(),
            CommandError::Missing(error) | CommandError::Io(error) => {
                BackendError::new(ErrorCode::Unavailable, format!("git failed: {error}")).into()
            }
        })
    }

    pub(crate) async fn exit(
        &self,
        root: &Path,
        args: &[&str],
        cap: Cap,
        env: &[(&str, &str)],
    ) -> ForgeResult<GitExit> {
        let output = self.command(root, args, cap, env).await?;
        Ok(GitExit {
            stdout: if output.truncated {
                Capped::TooLong {
                    observed: output.stdout_bytes,
                }
            } else {
                Capped::Output(String::from_utf8_lossy(&output.stdout).into_owned())
            },
            code: output.code,
        })
    }

    pub(crate) async fn text(
        &self,
        cwd: &str,
        args: &[&str],
        raw: bool,
        cap: Cap,
    ) -> ForgeResult<Capped> {
        let output = self.command(&self.cwd(cwd), args, cap, &[]).await?;
        if output.truncated {
            return Ok(Capped::TooLong {
                observed: output.stdout_bytes,
            });
        }
        if output.code != Some(0) {
            let stderr = output.stderr.trim();
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                if stderr.is_empty() {
                    format!("git {} failed", args.join(" "))
                } else {
                    redact(stderr, &self.secrets)
                },
            )
            .into());
        }
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        Ok(Capped::Output(if raw {
            stdout
        } else {
            stdout.trim().to_owned()
        }))
    }

    pub(crate) async fn repository_for(
        &self,
        cwd: &str,
        name: &str,
        matches: impl Fn(&str) -> Option<String>,
    ) -> ForgeResult<String> {
        let listed = match self
            .text(
                cwd,
                &["config", "--get-regexp", "^remote\\..*\\.url$"],
                false,
                GH_OUTPUT,
            )
            .await
        {
            Ok(Capped::Output(listed)) => listed,
            Err(failure) if failure.error().reason.as_deref() == Some("stopping") => {
                return Err(failure);
            }
            _ => {
                return Err(BackendError::new(
                    ErrorCode::Unavailable,
                    format!("Could not read {name} git remotes"),
                )
                .into());
            }
        };
        minicode_platform::process::repository::remote_repository(&listed, matches).ok_or_else(
            || {
                BackendError::new(
                    ErrorCode::Unavailable,
                    format!("No {name} remote matches the configured host"),
                )
                .into()
            },
        )
    }
}

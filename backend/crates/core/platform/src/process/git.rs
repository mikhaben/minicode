use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::LoginEnvironment;
use super::command::{CommandError, CommandOutput, RunOptions, run_command};
use super::within_deadline;
use minicode_kernel::{EnvMap, GuardConfig, testing};

pub const GIT_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

const GIT_READ_DEADLINE: Duration = Duration::from_secs(120);

const REPOSITORY_VARIABLES: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_PREFIX",
];

pub fn timed_out(error: &CommandError) -> bool {
    matches!(error, CommandError::Io(error) if error.kind() == io::ErrorKind::TimedOut)
}

fn read_only(args: &[&str]) -> bool {
    let Some((action, rest)) = args.split_first() else {
        return false;
    };
    let operands = || rest.iter().filter(|arg| !arg.starts_with('-')).count();
    match *action {
        "blame" | "cat-file" | "check-ignore" | "check-ref-format" | "describe" | "diff"
        | "diff-files" | "diff-index" | "diff-tree" | "for-each-ref" | "grep" | "log"
        | "ls-files" | "ls-tree" | "merge-base" | "name-rev" | "rev-list" | "rev-parse"
        | "show" | "show-ref" | "status" => true,
        "symbolic-ref" => operands() <= 1,
        "config" => rest.iter().any(|arg| {
            matches!(
                *arg,
                "--get" | "--get-all" | "--get-regexp" | "--list" | "-l"
            )
        }),
        "remote" => rest
            .first()
            .is_none_or(|arg| matches!(*arg, "-v" | "get-url" | "show")),
        "worktree" => rest.first() == Some(&"list"),
        _ => false,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error(transparent)]
    Command(#[from] CommandError),
    #[error("Git output exceeded its limit {0}")]
    Truncated(minicode_kernel::LimitExceeded),
    #[error("{0}")]
    Failed(String),
}

#[derive(Clone)]
pub struct GitRunner {
    login: Arc<LoginEnvironment>,
    guard: GuardConfig,
    user_umask: u32,
    refresh_missing_path: bool,
}

impl GitRunner {
    pub fn new(login: Arc<LoginEnvironment>, guard: GuardConfig) -> Result<Self, CommandError> {
        let mask = super::user_umask().ok_or_else(|| {
            CommandError::Io(io::Error::other(
                "user umask was not captured before daemon threads started",
            ))
        })?;
        Self::with_user_umask(login, guard, mask)
    }

    pub fn with_user_umask(
        login: Arc<LoginEnvironment>,
        guard: GuardConfig,
        user_umask: u32,
    ) -> Result<Self, CommandError> {
        if user_umask > 0o777 {
            return Err(CommandError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "user_umask must be within 0777",
            )));
        }
        Ok(Self {
            login,
            guard,
            user_umask,
            refresh_missing_path: true,
        })
    }

    pub fn without_path_refresh(mut self) -> Self {
        self.refresh_missing_path = false;
        self
    }

    pub fn options(&self) -> RunOptions {
        RunOptions {
            input: None,
            max_bytes: GIT_OUTPUT_BYTES,
            env: EnvMap::default(),
            cancel: CancellationToken::new(),
            guard: None,
            user_umask: self.user_umask,
            on_chunk: None,
        }
    }

    pub async fn output(
        &self,
        cwd: &Path,
        args: &[&str],
        mut o: RunOptions,
    ) -> Result<CommandOutput, CommandError> {
        let action = args.first().copied().unwrap_or("");
        let gui = ["commit", "push", "pull", "fetch", "clone"].contains(&action);
        let supervised = [
            "commit", "push", "pull", "fetch", "clone", "checkout", "stash", "worktree", "grep",
        ]
        .contains(&action);
        let mut env = self.inherited();
        for (key, value) in [
            ("GIT_OPTIONAL_LOCKS", "0"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("LANGUAGE", "en"),
            ("LC_ALL", "en_US.UTF-8"),
            ("LANG", "en_US.UTF-8"),
        ] {
            env.0.insert(key.into(), value.into());
        }
        env.0.extend(o.env.0);
        o.env = env;
        let read = read_only(args);
        let args: Vec<OsString> = std::iter::once(OsString::from("--no-pager"))
            .chain(args.iter().map(OsString::from))
            .collect();
        if !read {
            return self.run("git", cwd, &args, &mut o, gui, supervised).await;
        }
        let caller = o.cancel.clone();
        let deadline = caller.child_token();
        o.cancel = deadline.clone();
        let run = self.run("git", cwd, &args, &mut o, gui, supervised);
        match within_deadline(run, &deadline, GIT_READ_DEADLINE).await {
            (Err(CommandError::Cancelled), true) if !caller.is_cancelled() => {
                Err(CommandError::Io(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "git {} ran past its deadline git_read_ms={}",
                        action,
                        GIT_READ_DEADLINE.as_millis()
                    ),
                )))
            }
            (result, _) => result,
        }
    }

    fn inherited(&self) -> EnvMap {
        let mut env = self.login.inherited().clone();
        for key in REPOSITORY_VARIABLES {
            env.0.remove(OsStr::new(key));
        }
        env
    }

    pub async fn with_login_path(
        &self,
        program: &str,
        cwd: &Path,
        args: &[&str],
        mut o: RunOptions,
    ) -> Result<CommandOutput, CommandError> {
        let mut env = self.inherited();
        env.0.extend(o.env.0);
        o.env = env;
        self.run(
            program,
            cwd,
            &args.iter().map(OsString::from).collect::<Vec<_>>(),
            &mut o,
            true,
            true,
        )
        .await
    }

    async fn run(
        &self,
        program: &str,
        cwd: &Path,
        args: &[OsString],
        o: &mut RunOptions,
        gui: bool,
        supervised: bool,
    ) -> Result<CommandOutput, CommandError> {
        if o.cancel.is_cancelled() {
            return Err(CommandError::Cancelled);
        }
        o.guard = supervised.then(|| self.guard.clone());
        o.user_umask = self.user_umask;
        if gui {
            self.set_path(o, false).await?;
        }
        if o.cancel.is_cancelled() {
            return Err(CommandError::Cancelled);
        }
        let executable = testing::external_tool_in(program, &o.env, self.login.test_mode())
            .map_err(|error| CommandError::Io(io::Error::other(error)))?;
        match run_command(executable.as_os_str(), cwd, args, o).await {
            Err(CommandError::Missing(_)) if self.refresh_missing_path => {
                self.set_path(o, true).await?;
                if o.cancel.is_cancelled() {
                    return Err(CommandError::Cancelled);
                }
                run_command(executable.as_os_str(), cwd, args, o).await
            }
            result => result,
        }
    }

    async fn set_path(&self, o: &mut RunOptions, force: bool) -> Result<(), CommandError> {
        let env = if force {
            self.login.refresh_cancellable(&o.cancel).await
        } else {
            self.login.get_cancellable(&o.cancel).await
        }
        .map_err(|_| CommandError::Cancelled)?;
        if let Some(path) = env.0.get(OsStr::new("PATH")) {
            o.env.0.insert("PATH".into(), path.clone());
        }
        Ok(())
    }

    pub async fn text(&self, cwd: &Path, args: &[&str]) -> Option<String> {
        let output = self.output(cwd, args, self.options()).await.ok()?;
        if output.truncated || output.code != Some(0) {
            return None;
        }
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    pub async fn checked(
        &self,
        cwd: &Path,
        args: &[&str],
        o: RunOptions,
    ) -> Result<String, GitError> {
        let max_bytes = o.max_bytes;
        let output = self.output(cwd, args, o).await?;
        checked_text(output, args, max_bytes)
    }
}

pub fn checked_text(
    output: CommandOutput,
    args: &[&str],
    max_bytes: usize,
) -> Result<String, GitError> {
    if output.truncated {
        return Err(GitError::Truncated(minicode_kernel::LimitExceeded {
            name: "git_output_bytes",
            limit: max_bytes as u64,
            actual: output.stdout_bytes,
        }));
    }
    if output.code != Some(0) {
        let stderr = output.stderr.trim();
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(GitError::Failed(if !stderr.is_empty() {
            stderr.to_owned()
        } else if !stdout.trim().is_empty() {
            stdout.trim().to_owned()
        } else {
            format!("git {} failed", args.join(" "))
        }));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(code: Option<i32>, stdout: &str, stderr: &str, truncated: bool) -> CommandOutput {
        CommandOutput {
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.to_owned(),
            code,
            truncated,
            stdout_bytes: stdout.len() as u64,
        }
    }

    #[test]
    fn checked_text_reads_success_and_names_each_failure() {
        let args = ["status"];
        assert_eq!(
            checked_text(output(Some(0), "clean\n", "", false), &args, 10).unwrap(),
            "clean\n"
        );
        let stderr = checked_text(output(Some(1), "out", " bad\n", false), &args, 10);
        assert!(matches!(stderr, Err(GitError::Failed(message)) if message == "bad"));
        let stdout = checked_text(output(Some(1), " out\n", "", false), &args, 10);
        assert!(matches!(stdout, Err(GitError::Failed(message)) if message == "out"));
        let neither = checked_text(output(None, "", "", false), &args, 10);
        assert!(
            matches!(neither, Err(GitError::Failed(message)) if message == "git status failed")
        );
        let cut = checked_text(output(Some(0), "abcdefghijk", "", true), &args, 10);
        assert!(matches!(
            cut,
            Err(GitError::Truncated(limit))
                if limit.name == "git_output_bytes" && limit.limit == 10 && limit.actual == 11
        ));
    }
}

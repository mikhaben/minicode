mod authors;
mod code_host;
mod github_forge;
pub(crate) mod links;
pub(crate) mod parse;
pub(crate) mod pulls;

pub use self::github_forge::GithubForge;
use minicode_kernel::LogCause;
use std::io::Write;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use futures::FutureExt;
use futures::future::{BoxFuture, join_all};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use self::parse::{
    GithubWorkItem, ISSUE_THREAD_QUERY, PR_THREAD_QUERY, REVIEW_REPLY_MUTATION, bad_input, invalid,
    repo_name, split_repo,
};
use super::forge::{
    ASSIGNED_TO_ME, CodeHost, EventWords, Forge, ForgeCaps, ForgeDescriptor, ForgeError,
    ForgeResult, ItemLinks, ItemPage, REVIEW_REQUESTED, UnreadThread, WorkItemSource,
    repo_item_ref, repo_pr_ref, stopped,
};
use super::git_remote::{Cap, Capped, DEADLINE, DIFF, ForgeGit, GH_OUTPUT};
use super::helpers::{redact, redact_value, text};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::fs::{create_private_file, ensure_private_dir};
use minicode_platform::process::command::{CommandError, CommandOutput};
use minicode_platform::process::within_deadline;
use minicode_protocol::ForgeId;
use minicode_protocol::automations::AutomationTriggerKind;
use minicode_protocol::inbox::{
    GithubCheckDetails, GithubChecks, InboxDiff, InboxItem, InboxQuery, InboxThread, ItemDetails,
    ItemRef, PrAction, ProviderStatus, WorkItemKind,
};
use minicode_protocol::sessions::{LinkedWorkItem, WorkItemKind as LinkedKind};
use minicode_transcript::session_title::WorkItemHint;

pub(crate) const GITHUB: ForgeId = ForgeId::new("github");

pub const DESCRIPTOR: ForgeDescriptor = ForgeDescriptor {
    id: GITHUB,
    label: "GitHub",
    short_label: "GitHub",
    caps: ForgeCaps {
        configure: false,
        diff: true,
        item: true,
        cached_views: true,
        search_lists: true,
        notifications: true,
        poll_on_configure: false,
    },
    events: EventWords {
        trigger: AutomationTriggerKind::Github,
        issue: Some("issue_opened"),
        pr: Some("pull_request_opened"),
        draft_pr: Some("draft_opened"),
        review_requested: Some(REVIEW_REQUESTED),
        assigned_to_me: Some(ASSIGNED_TO_ME),
        pr_noun: "pull request",
    },
};

const DEEPEN: [&str; 3] = ["50", "200", "800"];
#[derive(Clone, Copy)]
struct Call {
    allow_empty: bool,
    mutation: bool,
    cap: Cap,
    credential: bool,
}

const READ: Call = Call {
    allow_empty: false,
    mutation: false,
    cap: GH_OUTPUT,
    credential: false,
};

pub struct GhToken(String);

impl GhToken {
    pub fn authorization(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

impl std::fmt::Debug for GhToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GhToken([redacted])")
    }
}

#[derive(Clone)]
pub struct Github {
    git: ForgeGit,
    run_dir: PathBuf,
}

impl Github {
    pub fn new(git: ForgeGit, data_dir: &Path) -> Github {
        Github {
            git,
            run_dir: data_dir.join("run"),
        }
    }

    async fn gh(
        &self,
        root: &Path,
        args: &[&str],
        call: Call,
        cancel: Option<&CancellationToken>,
    ) -> ForgeResult<CommandOutput> {
        let mut options = self.git.runner.options();
        let token = self.git.stop.child_token();
        options.cancel = token.clone();
        options.max_bytes = call.cap.bytes;
        for (key, value) in [
            ("GH_DEBUG", ""),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GH_PROMPT_DISABLED", "1"),
            ("GH_PAGER", "cat"),
            ("GIT_PAGER", "cat"),
        ] {
            options.env.0.insert(key.into(), value.into());
        }
        let started = tokio::time::Instant::now();
        let run = within_deadline(
            self.git.runner.with_login_path("gh", root, args, options),
            &token,
            DEADLINE,
        );
        tokio::pin!(run);
        let (result, timed_out) = match cancel {
            None => run.await,
            Some(cancel) => tokio::select! {
                done = &mut run => done,
                () = cancel.cancelled() => {
                    token.cancel();
                    run.await
                }
            },
        };
        let op = args.first().copied().unwrap_or_default();
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let outcome = match &result {
            Ok(output) if output.truncated => "truncated",
            Ok(output) if output.code == Some(0) => "ok",
            Ok(_) => "exit",
            Err(_) if timed_out => "timeout",
            Err(CommandError::Missing(_)) => "missing",
            Err(CommandError::Cancelled) => "cancelled",
            Err(CommandError::Limit(_)) => "limit_exceeded",
            Err(CommandError::Refused(_)) => "refused",
            Err(CommandError::Io(_)) => "io",
        };
        let exit_code = result.as_ref().ok().and_then(|output| output.code);
        let stdout_bytes = result.as_ref().ok().map(|output| output.stdout_bytes);
        if call.mutation || outcome != "ok" {
            tracing::info!(
                event = "forge.call.completed",
                outcome,
                forge = "github",
                op,
                mutation = call.mutation,
                exit_code,
                stdout_bytes,
                duration_ms
            );
        } else {
            tracing::debug!(
                event = "forge.call.completed",
                outcome,
                forge = "github",
                op,
                mutation = call.mutation,
                exit_code,
                stdout_bytes,
                duration_ms
            );
        }
        result.map_err(|error| self.gh_failure(error, timed_out, call))
    }

    async fn run_capped(&self, cwd: &str, args: &[String], call: Call) -> ForgeResult<Capped> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let root = if cwd.trim().is_empty() {
            self.git.home.clone()
        } else {
            self.git.cwd(cwd)
        };
        let output = self.gh(&root, &args, call, None).await?;
        if output.truncated {
            return Ok(Capped::TooLong {
                observed: output.stdout_bytes,
            });
        }
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if output.code != Some(0) {
            let stderr = output.stderr.trim();
            let message = if stderr.is_empty() {
                "GitHub CLI command failed".to_owned()
            } else {
                redact(stderr, &self.git.secrets)
            };
            let error = BackendError::new(ErrorCode::Unavailable, message);
            if call.mutation {
                return Err(error.uncertain().into());
            }
            if rate_limited(stderr) {
                return Err(ForgeError::RateLimited {
                    retry_at: None,
                    error: error.with_reason("rate_limited").retryable(),
                });
            }
            return Err(error.into());
        }
        if stdout.is_empty() && !call.allow_empty {
            let error = BackendError::new(ErrorCode::Unavailable, "gh returned no output");
            return Err(if call.mutation {
                error.uncertain()
            } else {
                error
            }
            .into());
        }
        if call.credential {
            return Ok(Capped::Output(stdout));
        }
        Ok(Capped::Output(redact(&stdout, &self.git.secrets)))
    }

    fn gh_failure(&self, error: CommandError, timed_out: bool, call: Call) -> ForgeError {
        let error = match error {
            CommandError::Missing(_) => BackendError::new(
                ErrorCode::Unavailable,
                "GitHub CLI (`gh`) is not installed.",
            )
            .with_reason("gh_not_installed"),
            CommandError::Cancelled if timed_out => BackendError::new(
                ErrorCode::Timeout,
                format!(
                    "GitHub CLI exceeded its deadline: execution_timeout_ms={}",
                    DEADLINE.as_millis()
                ),
            ),
            CommandError::Cancelled => stopped(),
            CommandError::Limit(exceeded) => {
                BackendError::limit(exceeded, "GitHub CLI wrote too much to stderr:")
            }
            CommandError::Refused(error) => return error.into(),
            CommandError::Io(error) => BackendError::new(
                ErrorCode::Unavailable,
                redact(&format!("GitHub CLI failed: {error}"), &self.git.secrets),
            ),
        };
        if call.mutation {
            error.uncertain().into()
        } else {
            error.into()
        }
    }

    async fn run(&self, cwd: &str, args: &[String], call: Call) -> ForgeResult<String> {
        self.run_capped(cwd, args, call)
            .await?
            .within(call.cap, call.mutation)
    }

    async fn json(&self, cwd: &str, args: &[String]) -> ForgeResult<Value> {
        let output = self.run(cwd, args, READ).await?;
        let value: Value = serde_json::from_str(&output)
            .map_err(|_| ForgeError::from(invalid("GitHub returned invalid JSON")))?;
        Ok(redact_value(value, &self.git.secrets))
    }

    async fn git_ok(&self, cwd: &str, args: &[&str]) -> bool {
        matches!(
            self.git.text(cwd, args, false, GH_OUTPUT).await,
            Ok(Capped::Output(_))
        )
    }

    async fn git_text(&self, cwd: &str, args: &[&str]) -> ForgeResult<String> {
        self.git
            .text(cwd, args, false, GH_OUTPUT)
            .await?
            .within(GH_OUTPUT, false)
    }

    pub(crate) async fn repositories(&self, cwd: &str) -> ForgeResult<Vec<String>> {
        let args = strings(&["repo", "view", "--json", "nameWithOwner,parent"]);
        Ok(parse::parse_repositories(&self.json(cwd, &args).await?)?)
    }

    pub(crate) async fn status(&self) -> ProviderStatus {
        let home = self.git.home.to_string_lossy().into_owned();
        let installed = self
            .run(&home, &strings(&["--version"]), READ)
            .await
            .is_ok();
        let authenticated = installed
            && self
                .run(
                    &home,
                    &strings(&["auth", "status"]),
                    Call {
                        allow_empty: true,
                        ..READ
                    },
                )
                .await
                .is_ok();
        ProviderStatus {
            connected: authenticated,
            installed: Some(installed),
            authenticated: Some(authenticated),
            ..ProviderStatus::default()
        }
    }

    pub async fn auth_token(&self) -> Result<Option<GhToken>, BackendError> {
        let home = self.git.home.to_string_lossy().into_owned();
        let call = Call {
            allow_empty: true,
            credential: true,
            ..READ
        };
        match self
            .run_capped(&home, &strings(&["auth", "token"]), call)
            .await
        {
            Ok(Capped::Output(token)) if !token.is_empty() => Ok(Some(GhToken(token))),
            Ok(_) => Ok(None),
            Err(failure) if failure.error().reason.as_deref() == Some("stopping") => {
                Err(failure.into_error())
            }
            Err(_) => Ok(None),
        }
    }

    pub(crate) async fn search_items(
        &self,
        repos: &[String],
        query: &InboxQuery,
        cursor: Option<&str>,
    ) -> ForgeResult<ItemPage> {
        let repos = repos
            .iter()
            .map(|repo| repo_name(repo))
            .collect::<Result<Vec<_>, _>>()?;
        let home = self.git.home.to_string_lossy().into_owned();
        let searches = parse::repo_searches(query);
        let cursor = match cursor {
            Some(text) => parse::SearchCursor::parse(text, searches.len())?,
            None => parse::SearchCursor {
                page: 1,
                searches: (0..searches.len()).collect(),
            },
        };
        let args: Vec<Vec<String>> = cursor
            .searches
            .iter()
            .map(|&index| parse::search_args(&searches[index], &repos, query, cursor.page))
            .collect();
        let pages = join_all(args.iter().map(|args| self.json(&home, args))).await;
        let mut answers = Vec::with_capacity(pages.len());
        let mut failure: Option<ForgeError> = None;
        for result in pages {
            match result {
                Ok(value) => answers.push(value),
                Err(error) => {
                    if failure
                        .as_ref()
                        .is_none_or(|first| first.limited().is_none() && error.limited().is_some())
                    {
                        failure = Some(error);
                    }
                }
            }
        }
        if let Some(failure) = failure {
            return Err(failure);
        }
        let mut listed = ItemPage::default();
        let mut more = Vec::new();
        for (&at, page) in cursor.searches.iter().zip(answers) {
            let search = &searches[at];
            let (items, total) = parse::parse_search(page)?;
            listed.capped.extend(parse::search_capped(search, total));
            if parse::search_has_more(total, cursor.page) {
                more.push(at);
            }
            listed.items.extend(items);
        }
        listed.next = (!more.is_empty()).then(|| {
            parse::SearchCursor {
                page: cursor.page + 1,
                searches: more,
            }
            .text()
        });
        Ok(listed)
    }

    pub(crate) async fn unread_threads(&self) -> ForgeResult<Vec<UnreadThread>> {
        let home = self.git.home.to_string_lossy().into_owned();
        let mut threads = Vec::new();
        for page in 1..=parse::NOTIFICATION_PAGES {
            let value = self.json(&home, &parse::notification_args(page)).await?;
            let (found, rows) = parse::parse_notifications(value)?;
            threads.extend(found);
            if rows < parse::NOTIFICATION_PAGE {
                return Ok(threads);
            }
        }
        tracing::info!(
            event = "inbox.notifications",
            subsystem = "inbox",
            outcome = "capped",
            "GitHub has more unread notifications than the Inbox reads: {}={}",
            parse::NOTIFICATION_CAP,
            parse::NOTIFICATION_PAGE * parse::NOTIFICATION_PAGES as usize
        );
        Ok(threads)
    }

    pub(crate) async fn mark_thread_read(&self, id: &str) -> ForgeResult<()> {
        if !parse::valid_thread_id(id) {
            return Err(bad_input(format!("Invalid notification thread: {id}")).into());
        }
        let home = self.git.home.to_string_lossy().into_owned();
        let call = Call {
            allow_empty: true,
            mutation: true,
            ..READ
        };
        self.run(&home, &parse::mark_read_args(id), call).await?;
        Ok(())
    }

    pub(crate) async fn work_item(
        &self,
        cwd: &str,
        repo: &str,
        kind: WorkItemKind,
        number: u64,
    ) -> ForgeResult<GithubWorkItem> {
        let repo = repo_name(repo)?;
        let args = vec![
            kind.as_str().to_owned(),
            "view".to_owned(),
            number.to_string(),
            "--repo".to_owned(),
            repo.clone(),
            "--json".to_owned(),
            parse::list_fields(kind),
        ];
        let value = self.json(cwd, &args).await?;
        parse::parse_work_items(Value::Array(vec![value]), kind, &repo)?
            .into_iter()
            .next()
            .ok_or_else(|| invalid("GitHub returned invalid work items").into())
    }

    pub(crate) async fn work_item_details(
        &self,
        cwd: &str,
        repo: &str,
        kind: WorkItemKind,
        number: u64,
    ) -> ForgeResult<ItemDetails> {
        let args = vec![
            kind.as_str().to_owned(),
            "view".to_owned(),
            number.to_string(),
            "--repo".to_owned(),
            repo_name(repo)?,
            "--json".to_owned(),
            if kind == WorkItemKind::Pr {
                "body,author,baseRefName,headRefName,reviewDecision"
            } else {
                "body,author"
            }
            .to_owned(),
        ];
        Ok(parse::parse_details(&self.json(cwd, &args).await?))
    }

    pub(crate) async fn work_item_thread(
        &self,
        cwd: &str,
        repo: &str,
        kind: WorkItemKind,
        number: u64,
    ) -> ForgeResult<InboxThread> {
        let (owner, name) = split_repo(repo)?;
        let query = if kind == WorkItemKind::Pr {
            PR_THREAD_QUERY
        } else {
            ISSUE_THREAD_QUERY
        };
        let args = vec![
            "api".to_owned(),
            "graphql".to_owned(),
            "-f".to_owned(),
            format!("query={query}"),
            "-F".to_owned(),
            format!("owner={owner}"),
            "-F".to_owned(),
            format!("name={name}"),
            "-F".to_owned(),
            format!("number={number}"),
        ];
        Ok(parse::parse_thread(&self.json(cwd, &args).await?, kind)?)
    }

    pub(crate) async fn comment(
        &self,
        cwd: &str,
        repo: &str,
        kind: WorkItemKind,
        number: u64,
        body: &str,
        reply: Option<&str>,
    ) -> ForgeResult<String> {
        let (kind, body) = parse::comment_input(Some(kind), number, body)?;
        let repo = repo_name(repo)?;
        let reply = reply.map(str::trim).filter(|reply| !reply.is_empty());
        if reply.is_some_and(|reply| !parse::valid_node_id(reply)) {
            return Err(bad_input("Invalid review thread").into());
        }
        let path = self.write_body(&body)?;
        let body_file = path.to_string_lossy().into_owned();
        let mutation = Call {
            allow_empty: reply.is_none(),
            mutation: true,
            ..READ
        };
        let posted = match reply {
            Some(reply) => {
                let args = vec![
                    "api".to_owned(),
                    "graphql".to_owned(),
                    "-f".to_owned(),
                    format!("query={REVIEW_REPLY_MUTATION}"),
                    "-F".to_owned(),
                    format!("threadId={reply}"),
                    "-F".to_owned(),
                    format!("body=@{body_file}"),
                ];
                self.run(cwd, &args, mutation).await.and_then(|output| {
                    serde_json::from_str::<Value>(&output)
                        .ok()
                        .and_then(|value| parse::parse_reply(&value).ok())
                        .ok_or_else(no_url)
                })
            }
            None => {
                let args = vec![
                    kind.as_str().to_owned(),
                    "comment".to_owned(),
                    number.to_string(),
                    "--repo".to_owned(),
                    repo,
                    "--body-file".to_owned(),
                    body_file,
                ];
                self.run(cwd, &args, mutation)
                    .await
                    .and_then(|output| parse::url_from_output(&output).map_err(|_| no_url()))
            }
        };
        remove_body(&path);
        posted
    }

    fn write_body(&self, body: &str) -> ForgeResult<PathBuf> {
        let unwritable = |error: std::io::Error| {
            ForgeError::from(BackendError::new(
                ErrorCode::Unavailable,
                format!("cannot write the comment for gh: {error}"),
            ))
        };
        ensure_private_dir(&self.run_dir).map_err(unwritable)?;
        let path = self
            .run_dir
            .join(format!("inbox-comment-{}.md", uuid::Uuid::new_v4()));
        let written = create_private_file(&path).and_then(|mut file| {
            file.write_all(body.as_bytes())?;
            file.sync_all()
        });
        if let Err(error) = written {
            remove_body(&path);
            return Err(unwritable(error));
        }
        Ok(path)
    }

    pub(crate) async fn pr_action(
        &self,
        cwd: &str,
        repo: &str,
        number: u64,
        action: PrAction,
    ) -> ForgeResult<GithubWorkItem> {
        let args = parse::pr_action_args(repo, number, action)?;
        self.run(
            cwd,
            &args,
            Call {
                allow_empty: true,
                mutation: true,
                ..READ
            },
        )
        .await?;
        self.work_item(cwd, repo, WorkItemKind::Pr, number)
            .await
            .map_err(|_| {
                BackendError::new(
                    ErrorCode::Unavailable,
                    "The action ran but GitHub's new pull request state could not be loaded",
                )
                .uncertain()
                .into()
            })
    }

    pub(crate) async fn pr_checks(
        &self,
        cwd: &str,
        repo: &str,
        number: u64,
    ) -> ForgeResult<GithubChecks> {
        let args = parse::checks_args(repo, number)?;
        Ok(parse::parse_checks(&self.json(cwd, &args).await?)?)
    }

    pub(crate) async fn check_details(
        &self,
        cwd: &str,
        repo: &str,
        job_id: &str,
    ) -> ForgeResult<GithubCheckDetails> {
        let prefix = parse::check_details_prefix(repo, job_id)?;
        let job = self
            .api(cwd, &format!("{prefix}/actions/jobs/{job_id}"))
            .await?;
        let mut details = parse::parse_job(&job, job_id)?;
        match parse::check_run_id(&job, &prefix) {
            Some(check) => {
                let annotations = self
                    .api(
                        cwd,
                        &format!("{prefix}/check-runs/{check}/annotations?per_page=100"),
                    )
                    .await
                    .unwrap_or(Value::Null);
                parse::add_annotations(&mut details, Some(&annotations));
            }
            None => parse::add_annotations(&mut details, None),
        }
        Ok(details)
    }

    async fn api(&self, cwd: &str, path: &str) -> ForgeResult<Value> {
        let args = vec![
            "api".to_owned(),
            "--hostname".to_owned(),
            "github.com".to_owned(),
            path.to_owned(),
        ];
        self.json(cwd, &args).await
    }

    async fn fetch_remote(&self, cwd: &str) -> ForgeResult<String> {
        if let Ok(listed) = self
            .git_text(
                cwd,
                &["config", "--get-regexp", "remote\\..*\\.gh-resolved"],
            )
            .await
        {
            let first = listed
                .lines()
                .next()
                .unwrap_or("")
                .split(char::is_whitespace)
                .next()
                .unwrap_or("");
            if let Some(name) = first
                .strip_prefix("remote.")
                .and_then(|rest| rest.strip_suffix(".gh-resolved"))
                .filter(|name| !name.is_empty())
            {
                return Ok(name.to_owned());
            }
        }
        if let Ok(view) = self
            .json(cwd, &strings(&["repo", "view", "--json", "url"]))
            .await
        {
            let url = normalize_remote(&text(&view, &["url"]));
            if let Ok(remotes) = self.git_text(cwd, &["remote", "-v"]).await {
                let matched = remotes.lines().find_map(|line| {
                    let mut parts = line.split_whitespace();
                    let name = parts.next()?;
                    (normalize_remote(parts.next().unwrap_or("")) == url).then_some(name)
                });
                if let Some(name) = matched {
                    return Ok(name.to_owned());
                }
            }
        }
        let names = self.git_text(cwd, &["remote"]).await?;
        let names: Vec<&str> = names.lines().collect();
        Ok(if names.contains(&"origin") {
            "origin".to_owned()
        } else {
            names.first().copied().unwrap_or("").to_owned()
        })
    }

    async fn ensure_commit(&self, cwd: &str, oid: &str) -> ForgeResult<()> {
        let object = format!("{oid}^{{commit}}");
        if self.git_ok(cwd, &["cat-file", "-e", object.as_str()]).await {
            return Ok(());
        }
        if let Ok(remote) = self.fetch_remote(cwd).await {
            let _ = self
                .git
                .text(
                    cwd,
                    &["fetch", "--no-tags", "--depth", "1", remote.as_str(), oid],
                    false,
                    GH_OUTPUT,
                )
                .await;
        }
        if !self.git_ok(cwd, &["cat-file", "-e", object.as_str()]).await {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!("Missing git commit {oid}. Fetch the pull request refs and try again."),
            )
            .into());
        }
        Ok(())
    }

    pub(crate) async fn pr_diff(
        &self,
        cwd: &str,
        repo: &str,
        number: u64,
        full_context: bool,
    ) -> ForgeResult<InboxDiff> {
        let repo = repo_name(repo)?;
        let fields = if full_context {
            "files,additions,deletions,baseRefOid,headRefOid"
        } else {
            "files,additions,deletions"
        };
        let meta = self
            .json(
                cwd,
                &[
                    "pr".to_owned(),
                    "view".to_owned(),
                    number.to_string(),
                    "--repo".to_owned(),
                    repo.clone(),
                    "--json".to_owned(),
                    fields.to_owned(),
                ],
            )
            .await?;
        let mut diff = parse::parse_diff_meta(&meta);
        let patch = if full_context {
            let (base, head) = parse::parse_oids(&meta)?;
            self.ensure_commit(cwd, &base).await?;
            self.ensure_commit(cwd, &head).await?;
            if !self
                .git_ok(cwd, &["merge-base", base.as_str(), head.as_str()])
                .await
            {
                let remote = self.fetch_remote(cwd).await?;
                if !remote.is_empty() {
                    for deepen in DEEPEN {
                        let _ = self
                            .git
                            .text(
                                cwd,
                                &["fetch", "--no-tags", "--deepen", deepen, remote.as_str()],
                                false,
                                GH_OUTPUT,
                            )
                            .await;
                        if self
                            .git_ok(cwd, &["merge-base", base.as_str(), head.as_str()])
                            .await
                        {
                            break;
                        }
                    }
                }
            }
            if !self
                .git_ok(cwd, &["merge-base", base.as_str(), head.as_str()])
                .await
            {
                return Err(BackendError::new(
                    ErrorCode::Unavailable,
                    format!(
                        "Cannot find a merge base for {base} and {head}. Fetch more history and try again."
                    ),
                )
                .into());
            }
            let range = format!("{base}...{head}");
            self.git
                .text(
                    cwd,
                    &[
                        "diff",
                        "--no-color",
                        "--no-ext-diff",
                        "--src-prefix=a/",
                        "--dst-prefix=b/",
                        "-U999999",
                        range.as_str(),
                    ],
                    true,
                    DIFF,
                )
                .await?
        } else {
            self.run_capped(
                cwd,
                &[
                    "pr".to_owned(),
                    "diff".to_owned(),
                    number.to_string(),
                    "--repo".to_owned(),
                    repo,
                ],
                Call {
                    allow_empty: true,
                    cap: DIFF,
                    ..READ
                },
            )
            .await?
        };
        match patch {
            Capped::Output(patch) => diff.patch = patch,
            Capped::TooLong { .. } => diff.truncated = true,
        }
        if diff.additions == 0 && diff.deletions == 0 {
            diff.additions = diff.files.iter().map(|file| file.additions).sum();
            diff.deletions = diff.files.iter().map(|file| file.deletions).sum();
        }
        diff.patch = redact(&diff.patch, &self.git.secrets);
        Ok(diff)
    }
}

fn rate_limited(stderr: &str) -> bool {
    let text = stderr.to_lowercase();
    [
        "rate limit",
        "http 429",
        "abuse detection",
        "you have triggered an abuse",
    ]
    .iter()
    .any(|phrase| text.contains(phrase))
}

fn normalize_remote(value: &str) -> String {
    const HOST: &str = "github.com";
    let value = value.trim();
    let value = value.strip_suffix('/').unwrap_or(value);
    let value = value.strip_suffix(".git").unwrap_or(value);
    let host = value
        .rmatch_indices(HOST)
        .find(|(index, _)| value[index + HOST.len()..].starts_with([':', '/']));
    match host {
        Some((index, _)) => format!("{HOST}/{}", &value[index + HOST.len() + 1..]),
        None => value.to_owned(),
    }
    .to_lowercase()
}

fn no_url() -> ForgeError {
    BackendError::new(
        ErrorCode::Unavailable,
        "The comment request ran but GitHub did not return its URL",
    )
    .uncertain()
    .into()
}

fn remove_body(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(
            error_kind = %error.cause(),
            event = "inbox.comment_body",
            subsystem = "inbox",
            outcome = "error",
            "cannot remove {}: {error}",
            path.display()
        ),
    }
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

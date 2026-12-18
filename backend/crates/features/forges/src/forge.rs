use std::path::Path;

use async_trait::async_trait;
use futures::future::BoxFuture;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::rate_limit::Limited;
use super::registry::Forges;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::ForgeId;
use minicode_protocol::automations::AutomationTriggerKind;
use minicode_protocol::git::GitPr;
use minicode_protocol::inbox::{
    GithubCheckDetails, GithubChecks, InboxConfigureParams, InboxDiff, InboxItem, InboxKind,
    InboxQuery, InboxThread, ItemDetails, ItemQuery, ItemRef, ItemScope, PrAction, ProviderStatus,
    WorkItemKind,
};
use minicode_protocol::sessions::{LinkedWorkItem, WorkItemKind as LinkedKind};
use minicode_transcript::session_title::WorkItemHint;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ForgeCaps {
    pub configure: bool,
    pub diff: bool,
    pub item: bool,
    pub cached_views: bool,
    pub search_lists: bool,
    pub notifications: bool,
    pub poll_on_configure: bool,
}

pub const REVIEW_REQUESTED: &str = "review_requested";
pub const ASSIGNED_TO_ME: &str = "assigned_to_me";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventWords {
    pub trigger: AutomationTriggerKind,
    pub issue: Option<&'static str>,
    pub pr: Option<&'static str>,
    pub draft_pr: Option<&'static str>,
    pub review_requested: Option<&'static str>,
    pub assigned_to_me: Option<&'static str>,
    pub pr_noun: &'static str,
}

impl EventWords {
    pub fn opened(self) -> impl Iterator<Item = &'static str> {
        [self.issue, self.pr, self.draft_pr].into_iter().flatten()
    }

    pub fn watched(self) -> impl Iterator<Item = &'static str> {
        [self.review_requested, self.assigned_to_me]
            .into_iter()
            .flatten()
    }

    pub fn all(self) -> impl Iterator<Item = &'static str> {
        self.opened().chain(self.watched())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForgeDescriptor {
    pub id: ForgeId,
    pub label: &'static str,
    pub short_label: &'static str,
    pub caps: ForgeCaps,
    pub events: EventWords,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ForgeError {
    RateLimited {
        retry_at: Option<i64>,
        error: BackendError,
    },
    CredentialsInvalid(BackendError),
    Unreachable(BackendError),
    Uncertain(BackendError),
    Refused(BackendError),
    Unsupported(BackendError),
}

impl ForgeError {
    pub fn error(&self) -> &BackendError {
        match self {
            ForgeError::RateLimited { error, .. }
            | ForgeError::CredentialsInvalid(error)
            | ForgeError::Unreachable(error)
            | ForgeError::Uncertain(error)
            | ForgeError::Refused(error)
            | ForgeError::Unsupported(error) => error,
        }
    }

    pub fn into_error(self) -> BackendError {
        match self {
            ForgeError::RateLimited { error, .. }
            | ForgeError::CredentialsInvalid(error)
            | ForgeError::Unreachable(error)
            | ForgeError::Uncertain(error)
            | ForgeError::Refused(error)
            | ForgeError::Unsupported(error) => error,
        }
    }

    pub fn limited(&self) -> Option<Limited> {
        match self {
            ForgeError::RateLimited { retry_at, .. } => Some(Limited {
                retry_at: *retry_at,
            }),
            _ => None,
        }
    }
}

impl minicode_kernel::LogCause for ForgeError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        let variant = minicode_kernel::cause::variant("forge", self);
        format!("{variant}/{}", self.error().cause()).into()
    }
}

impl From<BackendError> for ForgeError {
    fn from(error: BackendError) -> ForgeError {
        if error.uncertain {
            ForgeError::Uncertain(error)
        } else {
            ForgeError::Refused(error)
        }
    }
}

impl From<ForgeError> for BackendError {
    fn from(failure: ForgeError) -> BackendError {
        failure.into_error()
    }
}

pub type ForgeResult<T> = Result<T, ForgeError>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemPage {
    pub items: Vec<InboxItem>,
    pub capped: Vec<String>,
    pub next: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadThread {
    pub repo: String,
    pub kind: WorkItemKind,
    pub number: u64,
    pub id: String,
    pub updated_at: String,
}

pub fn unsupported(label: &str, operation: &str) -> ForgeError {
    ForgeError::Unsupported(
        BackendError::new(
            ErrorCode::Unsupported,
            format!("{label} does not support {operation}"),
        )
        .with_reason("inbox_unsupported"),
    )
}

pub fn stopped() -> BackendError {
    BackendError::new(ErrorCode::Cancelled, "the inbox stopped").with_reason("stopping")
}

pub(crate) fn refused(message: &str) -> ForgeError {
    BackendError::new(ErrorCode::BadRequest, message).into()
}

pub fn repo_item_ref<'a>(
    item: &'a ItemRef,
    label: &str,
) -> ForgeResult<(&'a str, &'a str, WorkItemKind, u64)> {
    match (
        item.cwd.as_deref(),
        item.repo.as_deref(),
        item.kind,
        item.number,
    ) {
        (Some(cwd), Some(repo), Some(kind @ (WorkItemKind::Issue | WorkItemKind::Pr)), Some(n))
            if n > 0 =>
        {
            Ok((cwd, repo, kind, n))
        }
        _ => Err(BackendError::new(
            ErrorCode::BadRequest,
            format!("a {label} item needs its cwd, repo, kind (issue or pr) and a positive number"),
        )
        .into()),
    }
}

pub fn repo_pr_ref<'a>(item: &'a ItemRef, label: &str) -> ForgeResult<(&'a str, &'a str, u64)> {
    match (
        item.cwd.as_deref(),
        item.repo.as_deref(),
        item.kind,
        item.number,
    ) {
        (Some(cwd), Some(repo), None | Some(WorkItemKind::Pr), Some(n)) if n > 0 => {
            Ok((cwd, repo, n))
        }
        _ => Err(BackendError::new(
            ErrorCode::BadRequest,
            format!("a {label} pull request needs its cwd, repo and a positive number"),
        )
        .into()),
    }
}

pub trait Forge: Send + Sync {
    fn descriptor(&self) -> &ForgeDescriptor;

    fn tracker(&self) -> Option<&dyn WorkItemSource>;

    fn code_host(&self) -> Option<&dyn CodeHost>;

    fn links(&self) -> Option<&dyn ItemLinks>;
}

#[async_trait]
pub trait WorkItemSource: Send + Sync {
    async fn status(&self) -> ForgeResult<ProviderStatus>;

    async fn items(&self, _scope: &ItemScope, _query: &ItemQuery) -> ForgeResult<Vec<InboxItem>> {
        Err(unsupported("This provider", "repository lists"))
    }

    async fn search_items(
        &self,
        _repos: &[String],
        _query: &InboxQuery,
        _cursor: Option<&str>,
    ) -> ForgeResult<ItemPage> {
        Err(unsupported("This provider", "searched lists"))
    }

    async fn unread_threads(&self) -> ForgeResult<Vec<UnreadThread>> {
        Err(unsupported("This provider", "notifications"))
    }

    async fn mark_thread_read(&self, _id: &str) -> ForgeResult<()> {
        Err(unsupported("This provider", "notifications"))
    }

    async fn details(&self, item: &ItemRef) -> ForgeResult<ItemDetails>;

    async fn thread(&self, item: &ItemRef) -> ForgeResult<InboxThread>;

    async fn comment(
        &self,
        item: &ItemRef,
        body: &str,
        reply_to: Option<&str>,
    ) -> ForgeResult<String>;

    fn check_comment(&self, item: &ItemRef, body: &str, reply_to: Option<&str>) -> ForgeResult<()>;

    async fn configure(&self, _config: &InboxConfigureParams) -> ForgeResult<ProviderStatus> {
        Err(unsupported("This provider", "configure"))
    }

    async fn repositories(&self, _cwd: &str) -> ForgeResult<Vec<String>> {
        Err(unsupported("This provider", "repositories"))
    }

    async fn diff(&self, _item: &ItemRef, _full_context: bool) -> ForgeResult<InboxDiff> {
        Err(unsupported("This provider", "diff"))
    }

    async fn item(&self, _item: &ItemRef) -> ForgeResult<InboxItem> {
        Err(unsupported("This provider", "item"))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PrDraft<'a> {
    pub title: &'a str,
    pub body: &'a str,
    pub base: &'a str,
    pub head: &'a str,
}

#[async_trait]
pub trait CodeHost: Send + Sync {
    async fn repo(&self, root: &Path) -> Result<String, BackendError>;

    async fn current_pr(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<Option<GitPr>, BackendError>;

    async fn create_pr(&self, root: &Path, draft: PrDraft<'_>) -> Result<String, BackendError>;

    async fn pr_action(
        &self,
        cwd: &str,
        repo: &str,
        number: u64,
        action: PrAction,
    ) -> ForgeResult<InboxItem>;

    async fn checks(&self, cwd: &str, repo: &str, number: u64) -> ForgeResult<GithubChecks>;

    async fn check_details(
        &self,
        cwd: &str,
        repo: &str,
        job_id: &str,
    ) -> ForgeResult<GithubCheckDetails>;

    async fn commit_authors(&self, _repo: &str) -> ForgeResult<Vec<CommitAuthor>> {
        Ok(Vec::new())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitAuthor {
    pub email: String,
    pub login: Option<String>,
    pub avatar_url: String,
}

pub trait ItemLinks: Send + Sync {
    fn parse_url(&self, text: &str) -> Option<LinkedWorkItem>;

    fn url(&self, repo: &str, kind: LinkedKind, number: u64) -> String;

    fn link<'a>(
        &'a self,
        message: &'a str,
        cwd: &'a Path,
        hint: Option<WorkItemHint>,
    ) -> BoxFuture<'a, Option<LinkedWorkItem>>;
}

pub trait HttpErrorRules: Send + Sync {
    fn label(&self) -> &'static str;

    fn limited_in_body(&self, _value: &Value) -> Option<String> {
        None
    }

    fn reset_at(&self, _headers: &[(String, String)]) -> Option<i64> {
        None
    }

    fn failed_status(&self, _status: u16) -> bool {
        false
    }

    fn credentials_refused(&self, status: u16) -> bool {
        status == 401 || status == 403
    }

    fn resource_refused(&self, _status: u16) -> bool {
        false
    }

    fn credentials_message(&self) -> &'static str {
        "The access token is invalid"
    }

    fn not_found(&self, _status: u16) -> Option<&'static str> {
        None
    }

    fn message(&self, value: &Value) -> String {
        let message = super::helpers::text(value, &["message"]);
        if message.is_empty() {
            super::helpers::text(value, &["error"])
        } else {
            message
        }
    }

    fn fallback_message(&self, _status: u16) -> Option<&'static str> {
        None
    }
}

pub fn appeared(forges: &Forges, item: &InboxItem) -> Option<&'static str> {
    let words = forges.get(item.provider)?.descriptor().events;
    match item.kind {
        InboxKind::Pr if item.draft && words.draft_pr.is_some() => words.draft_pr,
        InboxKind::Pr => words.pr,
        InboxKind::Issue => words.issue,
        InboxKind::Unknown => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkItemEvent {
    pub source: ForgeId,
    pub event: String,
    pub key: String,
    pub payload: Value,
    pub seen_at: Option<i64>,
}

pub trait WorkItemEventSink: Send + Sync {
    fn offer<'a>(&'a self, event: WorkItemEvent) -> BoxFuture<'a, Result<(), BackendError>>;

    fn trigger_projects<'a>(&'a self) -> BoxFuture<'a, Result<Vec<String>, BackendError>>;

    fn event_projects<'a>(
        &'a self,
        event: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, BackendError>>;
}

use minicode_kernel::LogCause;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::future::BoxFuture;
use serde_json::Value;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::error::GitServiceError;
use super::worktree_git::{HostWorktree, host_worktrees};
use super::worktrees::WorktreeService;
use minicode_kernel::SessionId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_platform::fs::paths::{canonical_path, contains_path, text};
use minicode_platform::process::processes_in;
use minicode_protocol::worktrees::{
    EditorBlocker, EditorPreflight, EditorPreflightParams, EditorPreflightResult, RemovalCheck,
    RemovalReason, WorktreeRemoval, WorktreeRemovalReview, WorktreeReservation,
    WorktreesRemoveParams, WorktreesRemoveReviewedParams, WorktreesReservations,
};
use minicode_protocol::{AppId, ClientKind};
use minicode_runtime::paths::PathLifecycle;
use minicode_runtime::relay::{RelayOrigin, RequestRelay};
use minicode_runtime::{
    CallContext, TopicHandler, TopicItem, TopicStep, TopicStream, topic_params,
};
use minicode_sessions::api::read;
use minicode_sessions::api::removal::{
    self as removals, Instance, RemovalJournalEntry, WorktreeIdentity,
};

const EDITOR_PREFLIGHT: Duration = Duration::from_secs(5);

pub(crate) fn editor_relay() -> RequestRelay {
    RequestRelay::every_desktop::<EditorPreflight>(
        EDITOR_PREFLIGHT,
        relayed_paths,
        relayed_blockers,
    )
}

fn relayed_paths(asked: EditorPreflightParams, origin: &RelayOrigin) -> EditorPreflightParams {
    EditorPreflightParams {
        paths: asked
            .paths
            .iter()
            .map(|path| format!("{}{}", origin.root, path.trim_start_matches('/')))
            .collect(),
    }
}

fn relayed_blockers(
    answers: Vec<EditorPreflightResult>,
    origin: &RelayOrigin,
) -> Result<EditorPreflightResult, BackendError> {
    let mut blockers = Vec::new();
    for blocker in answers.into_iter().flat_map(|answer| answer.blockers) {
        let Some(path) = blocker
            .path
            .strip_prefix(&origin.root)
            .map(|rest| format!("/{rest}"))
        else {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!(
                    "a desktop named a blocker outside environment {}",
                    origin.environment_id
                ),
            ));
        };
        blockers.push(EditorBlocker { path, ..blocker });
    }
    Ok(EditorPreflightResult { blockers })
}

const AFTER_JOURNAL: &str = "workspace.remove.after_journal";

const AFTER_PREFLIGHT: &str = "workspace.remove.after_preflight";

const BEFORE_MUTATION: &str = "workspace.remove.before_mutation";

pub type Foreign<'a> =
    dyn Fn(Vec<String>) -> BoxFuture<'a, Result<Vec<String>, BackendError>> + Sync + 'a;

pub(crate) struct Movable<'a, 'f> {
    pub(crate) cleanup: Option<&'a crate::cleanup::Permit>,
    pub(crate) foreign: &'a Foreign<'f>,
    pub(crate) refusal: fn(&[String], &[String]) -> String,
    pub(crate) head: Option<&'a str>,
}

fn not_children(ids: &[String], others: &[String]) -> String {
    format!(
        "Sessions still use this worktree: {}. {} of them aren't this session's children ({}), \
         so it stays unless the user asks for it to go (--force true)",
        ids.join(", "),
        others.len(),
        others.join(", ")
    )
}

enum Stopped {
    NotAllowed(BackendError),
    Failed(BackendError),
}

impl From<BackendError> for Stopped {
    fn from(error: BackendError) -> Stopped {
        Stopped::Failed(error)
    }
}

pub(crate) type Blocker = (RemovalReason, String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionsOf {
    App(AppId),
    EveryApp,
    NoApp,
}

impl SessionsOf {
    pub fn of(ctx: &CallContext, asked: Option<&AppId>) -> Result<SessionsOf, BackendError> {
        match (ctx.client.app, asked) {
            (None, None) if ctx.client.kind == ClientKind::Bridge => Ok(SessionsOf::NoApp),
            (None, None) => Ok(SessionsOf::EveryApp),
            _ => ctx.owner(asked).map(SessionsOf::App),
        }
    }
}

const OTHER_APPS: &str = "Another app's sessions use this worktree";

pub(crate) struct Target {
    pub(crate) tree: HostWorktree,
    pub(crate) main: PathBuf,
}

pub(super) async fn confirm_missing(path: &Path) -> Result<(), BackendError> {
    let checked = path.to_owned();
    let found = tokio::task::spawn_blocking(move || std::fs::symlink_metadata(&checked))
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("the missing check of {} stopped: {error}", path.display()),
            )
        })?;
    match found {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(())
        }
        Ok(_) => Err(BackendError::new(
            ErrorCode::Internal,
            format!(
                "worktree {} is listed as missing, but something is at its path; it isn't removed",
                path.display()
            ),
        )),
        Err(error) => Err(BackendError::new(
            ErrorCode::Internal,
            format!(
                "cannot tell whether worktree {} is missing, so it isn't removed: {error}",
                path.display()
            ),
        )),
    }
}

#[derive(Clone, Copy)]
struct RemovalPolicy<'a> {
    force: bool,
    keep_sessions: bool,
    review: Option<&'a WorktreeRemovalReview>,
}

pub(super) async fn pause(point: &'static str) {
    let held = tokio::task::spawn_blocking(move || testing::pause(point)).await;
    if let Err(error) = held {
        tracing::warn!(
            error_kind = if error.is_panic() {
                "join.panic"
            } else {
                "join.cancelled"
            },
            event = "worktrees.remove",
            "a test pause failed: {error}"
        );
    }
}

fn refused((reason, detail): Blocker) -> WorktreeRemoval {
    WorktreeRemoval {
        removed: false,
        reason: Some(reason),
        detail: Some(detail),
        session_ids: None,
        project_cwd: None,
    }
}

impl WorktreeService {
    pub async fn check_remove(
        &self,
        input: WorktreesRemoveParams,
        cancel: &CancellationToken,
    ) -> Result<RemovalCheck, BackendError> {
        let checked = match self.target(&input.project_id, &input.path, cancel).await? {
            Err(blocker) => Some(blocker),
            Ok(Target { tree, .. }) => {
                let force = input.force.unwrap_or(false);
                self.blocker(&tree.path, force, true, tree.missing, None)
                    .await?
            }
        };
        Ok(match checked {
            Some((reason, detail)) => RemovalCheck {
                removed: false,
                reason: Some(reason),
                detail: Some(detail),
            },
            None => RemovalCheck {
                removed: true,
                reason: None,
                detail: None,
            },
        })
    }

    pub async fn remove(
        &self,
        input: WorktreesRemoveParams,
        of: SessionsOf,
    ) -> Result<WorktreeRemoval, BackendError> {
        self.remove_as(input, of, None, &|| Ok(())).await
    }

    pub(crate) async fn remove_reviewed(
        &self,
        input: WorktreesRemoveReviewedParams,
        of: SessionsOf,
    ) -> Result<WorktreeRemoval, BackendError> {
        self.remove_with_review(
            WorktreesRemoveParams {
                project_id: input.project_id,
                path: input.path,
                keep_sessions: Some(true),
                app: input.app,
                ..Default::default()
            },
            of,
            None,
            Some(&input.review),
            &|| Ok(()),
        )
        .await
    }

    pub async fn remove_as_agent(
        &self,
        input: WorktreesRemoveParams,
        of: SessionsOf,
        foreign: &Foreign<'_>,
        still_allowed: &(dyn Fn() -> Result<(), BackendError> + Sync),
    ) -> Result<WorktreeRemoval, BackendError> {
        let movable = Movable {
            cleanup: None,
            foreign,
            refusal: not_children,
            head: None,
        };
        self.remove_as(input, of, Some(&movable), still_allowed)
            .await
    }

    pub async fn force_remove_as_agent(
        &self,
        input: WorktreesRemoveParams,
        of: SessionsOf,
        still_allowed: &(dyn Fn() -> Result<(), BackendError> + Sync),
    ) -> Result<WorktreeRemoval, BackendError> {
        self.remove_as(input, of, None, still_allowed).await
    }

    pub(crate) async fn remove_as(
        &self,
        input: WorktreesRemoveParams,
        of: SessionsOf,
        agent: Option<&Movable<'_, '_>>,
        still_allowed: &(dyn Fn() -> Result<(), BackendError> + Sync),
    ) -> Result<WorktreeRemoval, BackendError> {
        self.remove_with_review(input, of, agent, None, still_allowed)
            .await
    }

    async fn remove_with_review(
        &self,
        input: WorktreesRemoveParams,
        of: SessionsOf,
        agent: Option<&Movable<'_, '_>>,
        review: Option<&WorktreeRemovalReview>,
        still_allowed: &(dyn Fn() -> Result<(), BackendError> + Sync),
    ) -> Result<WorktreeRemoval, BackendError> {
        let result = self
            .remove_unlogged(input, of, agent, review, still_allowed)
            .await;
        let outcome = match &result {
            Ok(removal) if removal.removed => "removed",
            Ok(_) => "kept",
            Err(_) => "failed",
        };
        match agent.and_then(|movable| movable.cleanup) {
            Some(permit) => tracing::info!(
                event = "worktrees.remove",
                outcome,
                trigger = permit.trigger,
                rule = permit.rule.name()
            ),
            None => tracing::info!(event = "worktrees.remove", outcome, trigger = "manual"),
        }
        result
    }

    async fn remove_unlogged(
        &self,
        input: WorktreesRemoveParams,
        of: SessionsOf,
        agent: Option<&Movable<'_, '_>>,
        review: Option<&WorktreeRemovalReview>,
        still_allowed: &(dyn Fn() -> Result<(), BackendError> + Sync),
    ) -> Result<WorktreeRemoval, BackendError> {
        let target = match self
            .target(&input.project_id, &input.path, &CancellationToken::new())
            .await
        {
            Ok(Ok(target)) => target,
            Ok(Err(blocker)) => return Ok(refused(blocker)),
            Err(error) => return Ok(refused((RemovalReason::GitRefused, error.message))),
        };
        let reservation = match self.paths.reserve_removal(&target.tree.path) {
            Ok(reservation) => reservation,
            Err(error) => return Ok(refused((RemovalReason::Busy, error.message))),
        };
        let policy = RemovalPolicy {
            force: agent.is_none() && review.is_none() && input.force.unwrap_or(false),
            keep_sessions: agent.is_none() && input.keep_sessions.unwrap_or(false),
            review,
        };
        let removed = self
            .remove_held(&target, of, policy, agent, still_allowed)
            .await;
        if matches!(&removed, Ok(removal) if removal.removed) {
            self.unregister(&target.tree.path.to_string_lossy()).await?;
        }
        drop(reservation);
        match removed {
            Ok(removal) => Ok(removal),
            Err(Stopped::NotAllowed(error)) => Err(error),
            Err(Stopped::Failed(error)) => Ok(refused((RemovalReason::GitRefused, error.message))),
        }
    }

    async fn remove_held(
        &self,
        target: &Target,
        of: SessionsOf,
        policy: RemovalPolicy<'_>,
        agent: Option<&Movable<'_, '_>>,
        still_allowed: &(dyn Fn() -> Result<(), BackendError> + Sync),
    ) -> Result<WorktreeRemoval, Stopped> {
        let RemovalPolicy {
            force,
            keep_sessions,
            review,
        } = policy;
        if let Some(review) = review
            && let Err(blocker) = self.validate_removal_review(target, review).await
        {
            return Ok(refused(blocker));
        }
        let path = &target.tree.path;
        self.settle_stale(path).await?;
        let cleanup = agent.and_then(|movable| movable.cleanup);
        if let Some(permit) = cleanup {
            self.recheck_cleanup(permit).await?;
        }
        let in_path = self
            .sessions
            .session_ids_in_path(path, self.home.as_deref())
            .await?;
        let (ids, other_apps) = self.sessions_of(of, in_path).await?;
        if other_apps {
            return Ok(refused((RemovalReason::Sessions, OTHER_APPS.to_owned())));
        }
        let mut expected = None;
        if let Some(movable) = agent.filter(|_| !ids.is_empty()) {
            let others = (movable.foreign)(ids.clone())
                .await
                .map_err(Stopped::NotAllowed)?;
            if !others.is_empty() {
                return Ok(refused((
                    RemovalReason::Sessions,
                    (movable.refusal)(&ids, &others),
                )));
            }
            expected = Some(ids.clone());
        }
        let keep = keep_sessions || expected.is_some();
        if keep && cleanup.is_none() {
            self.sessions.forget_idle_providers(ids).await;
        }
        let allow_missing = agent.is_none() && target.tree.missing;
        if let Some(blocker) = self
            .blocker(
                path,
                force || cleanup.is_some(),
                keep,
                allow_missing,
                Some(of),
            )
            .await?
        {
            return Ok(refused(blocker));
        }
        if let Some(blocker) = self.editors(path).await {
            return Ok(refused(blocker));
        }
        if let Some(blocker) = self
            .blocker(
                path,
                force || cleanup.is_some(),
                keep,
                allow_missing,
                Some(of),
            )
            .await?
        {
            return Ok(refused(blocker));
        }
        let hold = self.checkout_hold(&target.main, path).await?;
        pause(AFTER_PREFLIGHT).await;
        still_allowed().map_err(Stopped::NotAllowed)?;
        if let Some(permit) = cleanup {
            self.recheck_cleanup(permit).await?;
        }
        if let Some(movable) = agent.filter(|movable| movable.head.is_some()) {
            if let Some(blocker) = self.head_moved(path, movable.head).await {
                return Ok(refused(blocker));
            }
            if let Some(ids) = &expected {
                let others = (movable.foreign)(ids.clone())
                    .await
                    .map_err(Stopped::NotAllowed)?;
                if !others.is_empty() {
                    return Ok(refused((
                        RemovalReason::Sessions,
                        (movable.refusal)(ids, &others),
                    )));
                }
            }
        }
        let _switch = match self.sessions.begin_branch_switch(hold) {
            Ok(guard) => guard,
            Err(error) => return Ok(refused((RemovalReason::Busy, error.message))),
        };
        if let Some(review) = review
            && let Err(blocker) = self.validate_removal_review(target, review).await
        {
            return Ok(refused(blocker));
        }
        let identity = if target.tree.missing {
            confirm_missing(path).await?;
            None
        } else {
            Some(self.mark_for_removal(path).await?)
        };
        let detached = self
            .sessions
            .detach_for_removal(
                path,
                &target.main,
                self.home.as_deref(),
                identity.clone(),
                expected,
            )
            .await;
        let journal = match detached {
            Ok(journal) => journal,
            Err(error) if error.reason.as_deref() == Some("sessions_changed") => {
                return Ok(refused((RemovalReason::Sessions, error.message)));
            }
            Err(error) => return Err(error.into()),
        };
        pause(AFTER_JOURNAL).await;
        if let Err(error) = still_allowed() {
            if let Err(restore) = self.restore(path, identity, journal).await {
                tracing::warn!(
                    event = "worktrees.remove",
                    subsystem = "workspace",
                    outcome = "error",
                    error_kind = %restore.cause(),
                    "a removal its caller may no longer make left its journal: {}",
                    restore.message
                );
            }
            return Err(Stopped::NotAllowed(error));
        }
        if let Some(blocker) = self
            .head_moved(path, agent.and_then(|movable| movable.head))
            .await
        {
            self.restore(path, identity, journal).await?;
            return Ok(refused(blocker));
        }
        if let Some(permit) = cleanup
            && let Err(error) = self.recheck_cleanup_files(permit).await
        {
            self.restore(path, identity, journal).await?;
            return Err(Stopped::Failed(error));
        }
        if let Some(review) = review
            && let Err(blocker) = self.validate_removal_review(target, review).await
        {
            self.restore(path, identity, journal).await?;
            return Ok(refused(blocker));
        }
        if let Some(review) = review {
            pause(BEFORE_MUTATION).await;
            if let Err(blocker) = self
                .discard_reviewed(target, review, identity.as_ref())
                .await
            {
                self.restore(path, identity, journal).await?;
                return Ok(refused(blocker));
            }
        } else {
            let shown = text(path);
            let mut args = vec!["worktree", "remove"];
            if force
                || cleanup.is_some_and(|permit| {
                    permit.settings.worktrees_keep_local_changes
                        == minicode_protocol::settings::WorktreeKeepWhen::TrackedChanges
                })
            {
                args.push("--force");
            }
            args.extend(["--", shown.as_str()]);
            if let Err(error) = self
                .git
                .checked(&target.main, &args, self.git.options())
                .await
            {
                self.restore(path, identity, journal).await?;
                return Err(Stopped::Failed(GitServiceError::from(error).into()));
            }
        }
        if let Err(error) = self.sessions.finish_removal(path, Vec::new()).await {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "worktrees.remove",
                subsystem = "workspace",
                outcome = "error",
                "worktree removed; its journal is settled at the next start: {}",
                error.message
            );
        }
        Ok(WorktreeRemoval {
            removed: true,
            reason: None,
            detail: None,
            session_ids: Some(journal.into_iter().map(|entry| entry.id).collect()),
            project_cwd: Some(text(&target.main)),
        })
    }

    async fn restore(
        &self,
        path: &Path,
        identity: Option<WorktreeIdentity>,
        journal: Vec<RemovalJournalEntry>,
    ) -> Result<(), BackendError> {
        let found = removals::check(path, identity.as_ref()).await?;
        let restore = if found == Instance::Same {
            journal
        } else {
            Vec::new()
        };
        self.sessions.finish_removal(path, restore).await?;
        if let (Instance::Same, Some(identity)) = (found, identity) {
            removals::forget_marker(identity).await;
        }
        Ok(())
    }

    async fn settle_stale(&self, path: &Path) -> Result<(), BackendError> {
        let Some(journal) = self.sessions.removal_journal(path).await? else {
            return Ok(());
        };
        self.restore(path, journal.identity, journal.entries).await
    }

    pub async fn mark_for_removal(&self, path: &Path) -> Result<WorktreeIdentity, BackendError> {
        let admin = self
            .git
            .checked(
                path,
                &["rev-parse", "--absolute-git-dir"],
                self.git.options(),
            )
            .await
            .map_err(GitServiceError::from)?;
        removals::mark(path, Path::new(admin.trim_end())).await
    }

    pub(crate) async fn target(
        &self,
        project_id: &str,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<Result<Target, Blocker>, BackendError> {
        let project = self.sessions.project(project_id).await?;
        let (trees, _) = host_worktrees(&self.git, Path::new(&project.cwd), None, cancel).await?;
        let Some(main) = trees.first().map(|main| main.path.clone()) else {
            return Ok(Err((
                RemovalReason::NotWorktree,
                "This path is not a registered worktree of this repository.".to_owned(),
            )));
        };
        let (named, home) = (path.to_owned(), self.home.clone());
        let found = tokio::task::spawn_blocking(move || {
            let wanted = canonical_path(Path::new(&named));
            let paths: Vec<PathBuf> = trees
                .iter()
                .map(|tree| canonical_path(&tree.path))
                .collect();
            let index = paths.iter().position(|path| *path == wanted)?;
            let contains = paths[index].parent().is_none()
                || home.is_some_and(|home| canonical_path(&home) == paths[index])
                || paths
                    .iter()
                    .enumerate()
                    .any(|(other, path)| other != index && path.starts_with(&paths[index]));
            trees.into_iter().nth(index).map(|tree| (tree, contains))
        })
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("the worktree lookup stopped: {error}"),
            )
        })?;
        let blocker = |reason, detail: &str| Ok(Err((reason, detail.to_owned())));
        let Some((tree, contains)) = found else {
            return blocker(
                RemovalReason::NotWorktree,
                "This path is not a registered worktree of this repository.",
            );
        };
        if tree.is_main {
            return blocker(
                RemovalReason::MainCheckout,
                "The main working copy cannot be removed.",
            );
        }
        if contains {
            return blocker(
                RemovalReason::ContainsWorktree,
                "This worktree holds another working copy, or is the root or home folder; \
                 removing it would delete that too.",
            );
        }
        if tree.locked {
            return blocker(
                RemovalReason::Locked,
                "This worktree is locked. Unlock it in Git first.",
            );
        }
        if tree.branch.is_none() {
            return blocker(
                RemovalReason::Detached,
                "Create a branch for this detached worktree before removing it.",
            );
        }
        Ok(Ok(Target { tree, main }))
    }

    async fn head_moved(&self, path: &Path, head: Option<&str>) -> Option<Blocker> {
        let head = head?;
        let now = self
            .git
            .checked(path, &["rev-parse", "HEAD"], self.git.options())
            .await;
        match now {
            Ok(now) if now.trim() == head => None,
            Ok(now) => Some((
                RemovalReason::NotLanded,
                format!(
                    "Its HEAD moved from {head} to {} since cleanup checked it",
                    now.trim()
                ),
            )),
            Err(error) => Some((
                RemovalReason::NotLanded,
                format!("Cannot read its HEAD to confirm it still landed: {error}"),
            )),
        }
    }

    pub(crate) async fn sessions_of(
        &self,
        of: SessionsOf,
        ids: Vec<String>,
    ) -> Result<(Vec<String>, bool), BackendError> {
        let app = match of {
            SessionsOf::App(app) => app,
            SessionsOf::EveryApp => return Ok((ids, false)),
            SessionsOf::NoApp => return Ok((Vec::new(), !ids.is_empty())),
        };
        let mut own = Vec::with_capacity(ids.len());
        let mut other_apps = false;
        for id in ids {
            match read::app(self.sessions.store(), &SessionId(id.clone())).await? {
                Some(owner) if owner == app => own.push(id),
                Some(_) => other_apps = true,
                None => {}
            }
        }
        Ok((own, other_apps))
    }

    pub(crate) async fn blocker(
        &self,
        path: &Path,
        force: bool,
        keep: bool,
        allow_missing: bool,
        owners: Option<SessionsOf>,
    ) -> Result<Option<Blocker>, BackendError> {
        if !allow_missing
            && !tokio::fs::metadata(path)
                .await
                .is_ok_and(|meta| meta.is_dir())
        {
            return Ok(Some((
                RemovalReason::Missing,
                "This worktree folder is missing".to_owned(),
            )));
        }
        let terminals = self.terminals.terminals_in_path(path).await;
        if !terminals.is_empty() {
            return Ok(Some((
                RemovalReason::Terminals,
                format!(
                    "Terminals still use this worktree: {}",
                    terminals.join(", ")
                ),
            )));
        }
        if let Some(of) = owners {
            let providers = self.sessions.providers_in_path(path).await?;
            let (providers, other_apps) = self.sessions_of(of, providers).await?;
            if other_apps {
                return Ok(Some((RemovalReason::LiveProvider, OTHER_APPS.to_owned())));
            }
            if !providers.is_empty() {
                return Ok(Some((
                    RemovalReason::LiveProvider,
                    format!(
                        "Sessions are open in this worktree: {}",
                        providers.join(", ")
                    ),
                )));
            }
            let ids = self
                .sessions
                .session_ids_in_path(path, self.home.as_deref())
                .await?;
            let (ids, other_apps) = self.sessions_of(of, ids).await?;
            if other_apps {
                return Ok(Some((RemovalReason::Sessions, OTHER_APPS.to_owned())));
            }
            if !keep && !ids.is_empty() {
                return Ok(Some((
                    RemovalReason::Sessions,
                    format!(
                        "Sessions still use this worktree, including archived ones: {}",
                        ids.join(", ")
                    ),
                )));
            }
            if let Some(blocker) = processes_blocker(path).await {
                return Ok(Some(blocker));
            }
        }
        if !force && !allow_missing {
            let status = self
                .git
                .checked(path, crate::worktrees::STATUS, self.git.options())
                .await
                .map_err(GitServiceError::from)?;
            if !status.is_empty() {
                return Ok(Some((
                    RemovalReason::Dirty,
                    "This worktree has uncommitted or untracked changes".to_owned(),
                )));
            }
        }
        Ok(None)
    }

    async fn editors(&self, path: &Path) -> Option<Blocker> {
        let requests = &self.requests;
        let params = EditorPreflightParams {
            paths: vec![text(path)],
        };
        let replies = match requests
            .ask_owners::<EditorPreflight>(params, EDITOR_PREFLIGHT)
            .await
        {
            Ok(None) => return None,
            Ok(Some(replies)) => replies,
            Err(error) if error.reason.as_deref() == Some("editor_owners_changed") => {
                return Some((
                    RemovalReason::PreflightTimeout,
                    "Desktop set or focus changed during editor preflight; retry removal"
                        .to_owned(),
                ));
            }
            Err(error) => {
                return Some((
                    RemovalReason::PreflightTimeout,
                    format!(
                        "Editor preflight failed (timeout_ms={}): {}",
                        EDITOR_PREFLIGHT.as_millis(),
                        error.message
                    ),
                ));
            }
        };
        let root = path.to_owned();
        let named = tokio::task::spawn_blocking(move || {
            replies
                .into_iter()
                .flat_map(|reply| reply.blockers)
                .filter(|blocker| contains_path(&root, Path::new(&blocker.path)))
                .map(|blocker| blocker.detail.unwrap_or(blocker.path))
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        (!named.is_empty()).then(|| {
            (
                RemovalReason::OpenEditors,
                format!(
                    "Close the editors open in this worktree: {}",
                    named.join(", ")
                ),
            )
        })
    }
}

pub(super) async fn processes_blocker(path: &Path) -> Option<Blocker> {
    let folder = path.to_owned();
    let found = tokio::task::spawn_blocking(move || processes_in(&folder))
        .await
        .unwrap_or_else(|error| Err(io::Error::other(error)));
    match found {
        Ok(found) if found.is_empty() => None,
        Ok(found) => Some((
            RemovalReason::Processes,
            format!(
                "Processes still work in this worktree: {}",
                found
                    .iter()
                    .map(|(pid, name)| format!("{pid} ({name})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
        Err(error) => Some((
            RemovalReason::Processes,
            format!("Cannot tell which processes work in this worktree: {error}"),
        )),
    }
}

pub(crate) struct ReservationsHandler {
    pub paths: Arc<PathLifecycle>,
}

#[async_trait]
impl TopicHandler for ReservationsHandler {
    async fn open(
        &self,
        _ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        topic_params::<WorktreesReservations>(params)?;
        let mut changes = self.paths.changed();
        let version = *changes.borrow_and_update();
        let first = reservations(&self.paths, version);
        let stream = ReservationsStream {
            paths: Arc::clone(&self.paths),
            changes,
        };
        Ok((first, Box::new(stream)))
    }
}

struct ReservationsStream {
    paths: Arc<PathLifecycle>,
    changes: watch::Receiver<u64>,
}

#[async_trait]
impl TopicStream for ReservationsStream {
    async fn next(&mut self) -> Option<TopicStep> {
        self.changes.changed().await.ok()?;
        let version = *self.changes.borrow_and_update();
        Some(TopicStep::Event(reservations(&self.paths, version)))
    }
}

fn reservations(paths: &PathLifecycle, version: u64) -> TopicItem {
    let list: Vec<WorktreeReservation> = paths
        .removals()
        .into_iter()
        .map(|(reservation_id, path)| WorktreeReservation {
            reservation_id,
            path: text(&path),
        })
        .collect();
    TopicItem {
        data: serde_json::to_value(list).unwrap_or_default().into(),
        cursor: version.to_string(),
    }
}

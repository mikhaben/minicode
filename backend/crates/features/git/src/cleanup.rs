mod inspect;
mod store;

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, SessionId, testing};
use minicode_platform::store::Store;
use minicode_protocol::AppId;
use minicode_protocol::sessions::{HostSessionSummary, SessionStatus};
use minicode_protocol::settings::Settings;
use minicode_protocol::worktrees::{
    CleanupEntry, CleanupParams, WorktreeCleanup, WorktreesRemoveParams,
};
use minicode_runtime::settings::SettingsService;
use minicode_sessions::api::SessionEvent;
use minicode_sessions::api::removal::WorktreeIdentity;
use tokio::sync::{Mutex, broadcast};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::removal::{Foreign, Movable, SessionsOf};
use crate::worktree_git::HostWorktree;
use crate::worktrees::WorktreeService;

pub trait WorktreeKeeps: Send + Sync {
    fn kept<'a>(
        &'a self,
        path: &'a str,
        sessions: &'a [String],
    ) -> BoxFuture<'a, Result<Option<String>, BackendError>>;
}

pub(crate) struct CleanupState {
    pub store: Store,
    pub settings: SettingsService,
    pub clock: Clock,
    gate: Mutex<()>,
}

impl CleanupState {
    pub(crate) async fn policy(&self) -> Result<Settings, BackendError> {
        let keys = minicode_protocol::settings::SettingKey::ALL
            .iter()
            .copied()
            .filter(|key| key.as_str().starts_with("worktrees."))
            .collect();
        let mut policy = Settings::default();
        for change in self.settings.values(keys).await? {
            policy.apply(change);
        }
        Ok(policy)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Managed {
    pub path: String,
    pub project: String,
    pub main: String,
    pub branch: String,
    pub identity: WorktreeIdentity,
}

pub(crate) struct Permit {
    pub settings: Settings,
    pub managed: Managed,
    pub head: String,
    pub rule: Rule,
    pub trigger: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rule {
    DeleteWithSession,
    InactiveDays,
    SettledDays,
    DeleteUnchanged,
    DeleteMerged,
}

impl Rule {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Rule::DeleteWithSession => "deleteWithSession",
            Rule::InactiveDays => "inactiveDays",
            Rule::SettledDays => "settledDays",
            Rule::DeleteUnchanged => "deleteUnchanged",
            Rule::DeleteMerged => "deleteMerged",
        }
    }

    fn reason(self) -> &'static str {
        match self {
            Rule::DeleteWithSession => "Session was deleted",
            Rule::InactiveDays => "Session is inactive",
            Rule::SettledDays => "Session settled",
            Rule::DeleteUnchanged => "No commits beyond the integration branch",
            Rule::DeleteMerged => "Work is included in the integration branch",
        }
    }
}

pub(crate) fn any_cleanup_rule(settings: &Settings) -> bool {
    settings.worktrees_delete_with_session
        || settings.worktrees_delete_merged
        || settings.worktrees_delete_unchanged
        || settings.worktrees_inactive_days.is_some()
        || settings.worktrees_settled_days.is_some()
}

const CLEANUP_WAITS: &str = "worktrees.cleanup.waits";

const SESSION_SWEEP_SPACING: Duration = Duration::from_secs(60);

impl WorktreeService {
    pub fn with_cleanup(mut self, store: Store, settings: SettingsService, clock: Clock) -> Self {
        self.cleanup = Some(Arc::new(CleanupState {
            store,
            settings,
            clock,
            gate: Mutex::new(()),
        }));
        self
    }

    pub fn keeping(mut self, keeps: Arc<dyn WorktreeKeeps>) -> Self {
        self.keeps = Some(keeps);
        self
    }

    pub(crate) async fn register_cleanup(
        &self,
        project: &str,
        tree: &HostWorktree,
    ) -> Result<(), BackendError> {
        if self.cleanup.is_none() {
            return Ok(());
        }
        let identity = self.mark_for_removal(&tree.path).await?;
        let (trees, _) = crate::worktree_git::host_worktrees(
            &self.git,
            &tree.path,
            self.home.as_deref(),
            &CancellationToken::new(),
        )
        .await?;
        let main = trees
            .first()
            .ok_or_else(|| refused("Main checkout is unavailable"))?;
        self.save_managed(Managed {
            path: tree.path.to_string_lossy().into_owned(),
            project: project.to_owned(),
            main: main.path.to_string_lossy().into_owned(),
            branch: tree
                .branch
                .clone()
                .ok_or_else(|| refused("A managed worktree needs a branch"))?,
            identity,
        })
        .await
    }

    pub async fn cleanup_worktrees(
        &self,
        params: CleanupParams,
        cancel: &CancellationToken,
    ) -> Result<WorktreeCleanup, BackendError> {
        self.cleanup_triggered(params, cancel, "manual").await
    }

    async fn cleanup_triggered(
        &self,
        params: CleanupParams,
        cancel: &CancellationToken,
        trigger: &'static str,
    ) -> Result<WorktreeCleanup, BackendError> {
        let state = self
            .cleanup
            .as_ref()
            .ok_or_else(|| refused("Worktree cleanup is unavailable"))?;
        let _gate = state.gate.lock().await;
        let settings = state.policy().await?;
        let mut entries = Vec::new();
        for managed in self.managed(params.project_id.as_deref()).await? {
            if cancel.is_cancelled() {
                return Err(BackendError::new(
                    ErrorCode::Cancelled,
                    "Worktree cleanup cancelled",
                ));
            }
            let mut entry = CleanupEntry {
                at: state.clock.now_ms(),
                path: managed.path.clone(),
                branch: Some(managed.branch.clone()),
                outcome: "kept".into(),
                reason: String::new(),
                trigger: trigger.into(),
            };
            match self.cleanup_candidate(&managed, &settings, cancel).await {
                Ok(mut permit) if params.apply.unwrap_or(false) => {
                    permit.trigger = trigger;
                    let sessions = self.sessions.clone();
                    let foreign = move |ids: Vec<String>| {
                        let sessions = sessions.clone();
                        Box::pin(async move {
                            let mut blocked = Vec::new();
                            for id in ids {
                                if sessions
                                    .session_any_app(&SessionId(id.clone()))
                                    .await?
                                    .is_none_or(|value| !idle(&value))
                                {
                                    blocked.push(id);
                                }
                            }
                            Ok(blocked)
                        })
                            as futures::future::BoxFuture<'_, Result<Vec<String>, BackendError>>
                    };
                    let foreign: &Foreign<'_> = &foreign;
                    let movable = Movable {
                        foreign,
                        refusal: |_, _| "A session has pending work".into(),
                        head: Some(&permit.head),
                        cleanup: Some(&permit),
                    };
                    let removal = self
                        .remove_as(
                            WorktreesRemoveParams {
                                project_id: managed.project.clone(),
                                path: managed.path.clone(),
                                force: None,
                                keep_sessions: None,
                                app: None,
                            },
                            SessionsOf::App(AppId::MINICODE),
                            Some(&movable),
                            &|| Ok(()),
                        )
                        .await?;
                    entry.outcome = if removal.removed { "removed" } else { "kept" }.into();
                    entry.reason = if removal.removed {
                        permit.rule.reason().into()
                    } else {
                        removal.detail.unwrap_or_else(|| "Removal refused".into())
                    };
                }
                Ok(permit) => {
                    entry.outcome = "wouldRemove".into();
                    entry.reason = permit.rule.reason().into();
                }
                Err(error) => {
                    entry.reason = error.message;
                }
            }
            entries.push(entry);
        }
        Ok(WorktreeCleanup { entries })
    }

    pub(crate) async fn cleanup_loop(&self, stop: CancellationToken) {
        let Some(state) = &self.cleanup else {
            return;
        };
        let mut settings = state.settings.changes();
        let mut sessions: Option<broadcast::Receiver<SessionEvent>> = None;
        let mut session_swept: Option<Instant> = None;
        let mut trigger = "startup";
        loop {
            let params = CleanupParams {
                project_id: None,
                apply: Some(true),
            };
            if stop.is_cancelled() {
                return;
            }
            let policy = state.policy().await;
            let armed = policy.as_ref().is_ok_and(any_cleanup_rule);
            match (&mut sessions, armed) {
                (_, false) => sessions = None,
                (Some(events), true) => drain(events),
                (None, true) => sessions = Some(self.sessions.events()),
            }
            if trigger == "sessionIdle" {
                session_swept = Some(Instant::now());
            }
            let result = match policy {
                Ok(_) if armed => self
                    .cleanup_triggered(params, &stop, trigger)
                    .await
                    .map(drop),
                Ok(_) => Ok(()),
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                tracing::warn!(event = "worktrees.cleanup", outcome = "error", message = %error.message);
            }
            if testing::pause_armed(CLEANUP_WAITS) {
                let _ = tokio::task::spawn_blocking(|| testing::pause_each(CLEANUP_WAITS)).await;
            }
            let next = tokio::time::sleep(Duration::from_secs(3600));
            tokio::pin!(next);
            let mut idle_saved = false;
            loop {
                let spaced =
                    session_swept.map_or_else(Instant::now, |at| at + SESSION_SWEEP_SPACING);
                let listening = sessions.is_some() && !idle_saved;
                tokio::select! {
                    biased;
                    () = stop.cancelled() => return,
                    _ = &mut next => { trigger = "hourly"; break; },
                    key = settings.recv() => {
                        if key.is_err() || key.is_ok_and(|key| key.as_str().starts_with("worktrees.")) { trigger = "settings"; break; }
                    }
                    () = tokio::time::sleep_until(spaced), if idle_saved => { trigger = "sessionIdle"; break; },
                    event = next_event(&mut sessions), if listening => {
                        match event {
                            Ok(SessionEvent::Deleted { .. }) => { trigger = "sessionDeleted"; break; },
                            Ok(SessionEvent::Changed { session_id, app, .. }) if app == AppId::MINICODE => {
                                idle_saved = self.sessions.summary_any_app(&session_id).await.is_ok_and(|summary| summary.as_ref().is_some_and(settled));
                            }
                            Err(_) => { trigger = "sessionRescan"; break; },
                            _ => {}
                        }
                    }
                }
            }
        }
    }
}

async fn next_event(
    sessions: &mut Option<broadcast::Receiver<SessionEvent>>,
) -> Result<SessionEvent, broadcast::error::RecvError> {
    match sessions {
        Some(events) => events.recv().await,
        None => std::future::pending().await,
    }
}

fn drain(events: &mut broadcast::Receiver<SessionEvent>) {
    while !matches!(
        events.try_recv(),
        Err(broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed)
    ) {}
}

fn settled(summary: &HostSessionSummary) -> bool {
    summary.status == SessionStatus::Idle
        && !summary.needs_input
        && !summary.sending
        && summary.background_tasks.is_none()
        && summary.background_agents.is_none()
}

pub(crate) fn refused(message: impl Into<String>) -> BackendError {
    BackendError::new(ErrorCode::Conflict, message).with_reason("worktree_cleanup_kept")
}

pub(crate) fn idle(value: &minicode_protocol::sessions::HostSession) -> bool {
    let session = &value.session;
    value.app == AppId::MINICODE
        && !session.busy
        && session.background_tasks.is_empty()
        && session.background_agents == 0
        && session.queued_messages.is_empty()
        && session.sending.is_empty()
        && session.pending_question.is_none()
        && session.provider_retry.is_none()
        && session.usage_limit.is_none()
        && value.status == SessionStatus::Idle
}

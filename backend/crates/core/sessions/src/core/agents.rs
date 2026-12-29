use minicode_kernel::LogCause;
use std::collections::HashSet;
use std::sync::Arc;

use tokio::sync::oneshot;
use uuid::Uuid;

use super::{CoreMsg, SessionCore, SessionCoreHandle, report_dispatch::context_report_ids};
use crate::agents::grants::{GrantResolver, TurnGrant};
use crate::agents::interactions::pending_interaction;
use crate::agents::reports::delivery_text;
use crate::agents::{AgentMode, CreationKind};
use crate::command::{ParsedCommand, parse_command};
use crate::decide::{CommandContext, is_draft};
use crate::effects::{self, Effect};
use crate::errors::SessionError;
use crate::module::WORK_REPORT;
use crate::ports::{AgentLedger, ClaimedReport, NoticeChange};
use crate::store::SessionStore;
use minicode_harness::api::AgentGrant;
use minicode_kernel::CommandId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::sessions::{
    Actor, AgentMessage, AgentMessageKind, Block, HostSession, QueueStatus, SessionQueueParams,
    SessionSendParams, SessionStatus, SessionSteerParams, SessionsQueue, SessionsSend,
    SessionsSteer, UserBlock, Wake, WakeReason,
};
use minicode_protocol::settings::FollowUpBehavior;
use minicode_protocol::{AppId, Method};
use minicode_transcript::agent_app::action_name;
use minicode_transcript::apply::ChangedBlocks;
use minicode_transcript::turns::last_turn_block;

pub(crate) enum AgentsMsg {
    ReportsReady,
    Pause(super::pause_tree::Pause),
    Watch {
        grant: TurnGrant,
        target: String,
        watch: bool,
        reply: oneshot::Sender<Result<Watched, SessionError>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Watched {
    pub creation: bool,
}

impl SessionCoreHandle {
    pub async fn watch(
        &self,
        grant: TurnGrant,
        target: &str,
        watch: bool,
    ) -> Result<Watched, BackendError> {
        let (reply, answer) = oneshot::channel();
        let message = AgentsMsg::Watch {
            grant,
            target: target.to_owned(),
            watch,
            reply,
        };
        self.inbox
            .send(CoreMsg::Agents(message))
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(answer.await.map_err(|_| SessionError::Stopping)??)
    }

    pub fn grants(&self) -> GrantResolver {
        self.grants.resolver()
    }
}

impl SessionCore {
    pub(super) async fn agents(&mut self, message: AgentsMsg) -> Option<String> {
        match message {
            AgentsMsg::Pause(request) => self.pause_tree(request).await,
            AgentsMsg::ReportsReady => {
                self.reports_dirty = true;
                None
            }
            AgentsMsg::Watch {
                grant,
                target,
                watch,
                reply,
            } => {
                let changed = match self.check_grant(&grant).await {
                    Ok(()) => {
                        let watcher = grant.session_id.clone();
                        self.change_watch(watcher, grant.app, target.clone(), watch)
                            .await
                    }
                    Err(error) => Err(error),
                };
                let _ = reply.send(changed);
                self.reports_dirty = true;
                Some(target)
            }
        }
    }

    async fn change_watch(
        &self,
        watcher: String,
        owner: AppId,
        target: String,
        watch: bool,
    ) -> Result<Watched, SessionError> {
        if watcher == target {
            return Err(refused(
                ErrorCode::BadRequest,
                "watch_self",
                "A session cannot watch itself",
            ));
        }
        if self.lifecycle.retiring.contains(&target) {
            return Err(SessionError::Retiring(target));
        }
        let Some(agents) = self.agents.clone() else {
            return Err(no_ledger());
        };
        SessionStore::write(&self.store, move |tx| {
            if SessionStore::app(tx, &target)?.is_some_and(|app| app != owner) {
                return Err(SessionError::SessionNotFound(target));
            }
            let created = agents.creation(tx, &target)?.is_some_and(|creation| {
                creation.kind == CreationKind::Attached
                    && creation.parent_id.as_deref() == Some(watcher.as_str())
            });
            if !watch {
                if created {
                    return Err(refused(
                        ErrorCode::Forbidden,
                        "creation_watch",
                        "An attached child stays watched",
                    ));
                }
                agents.unwatch(tx, &watcher, &target)?;
                return Ok(Watched { creation: false });
            }
            let mut seen = HashSet::new();
            let mut stack = vec![target.clone()];
            while let Some(from) = stack.pop() {
                if from == watcher {
                    return Err(refused(
                        ErrorCode::BadRequest,
                        "watch_cycle",
                        "A watch cannot create a cycle",
                    ));
                }
                if seen.insert(from.clone()) {
                    stack.extend(agents.watched_by(tx, &from)?);
                }
            }
            agents.watch(tx, &watcher, &target, created)?;
            Ok(Watched { creation: created })
        })
        .await
    }

    pub(super) async fn deliver_reports(&mut self) {
        if !self.reports_dirty {
            return;
        }
        self.reports_dirty = false;
        self.drain_released_stops().await;
        self.drain_wake_ends().await;
        if let Some(agents) = self.agents.clone()
            && !self.deliver_agent_reports(agents).await
        {
            return;
        }
        self.deliver_background_news().await;
    }

    async fn drain_wake_ends(&mut self) {
        let Some(agents) = self.agents.clone() else {
            return;
        };
        let idle: Vec<String> = self
            .wake_ends
            .iter()
            .filter(|id| {
                self.state
                    .sessions
                    .get(*id)
                    .is_none_or(|state| state.run.is_none())
            })
            .cloned()
            .collect();
        for id in idle {
            self.wake_ends.remove(&id);
            let ledger = agents.clone();
            let key = id.clone();
            let ended =
                SessionStore::write(
                    &self.store,
                    move |tx| Ok(ledger.wake_ended(tx, Some(&key))?),
                )
                .await;
            if let Err(error) = ended {
                report_failed(Some(&id), &error);
            }
        }
    }

    async fn deliver_agent_reports(&mut self, agents: Arc<dyn AgentLedger>) -> bool {
        loop {
            if self.state.closing {
                return false;
            }
            if self.fence.reserved().await {
                self.reports_dirty = true;
                return false;
            }
            let ledger = agents.clone();
            let watchers = self
                .store
                .read(move |conn| Ok(ledger.pending_watchers(conn)?))
                .await;
            let watchers = match watchers {
                Ok(watchers) => watchers,
                Err(error) => {
                    report_failed(None, &error);
                    return true;
                }
            };
            let mut accepted = false;
            for watcher in self.pending_projection_watchers(watchers) {
                if let Err(error) = self.refresh_pending_addressed(&watcher).await {
                    report_failed(Some(&watcher), &error);
                }
                if self.report_ready(&watcher).await {
                    accepted |= self.deliver_to(&watcher).await;
                }
            }
            if !accepted {
                return true;
            }
        }
    }

    async fn deliver_background_news(&mut self) {
        let sessions: Vec<String> = self.background_news.keys().cloned().collect();
        for session_id in sessions {
            if self.state.closing {
                return;
            }
            if self.fence.reserved().await {
                self.reports_dirty = true;
                return;
            }
            if let Err(SessionError::SessionNotFound(_)) = self.load(&session_id).await {
                self.drop_background_news(&session_id);
                continue;
            }
            if !self.background_ready(&session_id).await {
                continue;
            }
            let Some(news) = self.background_news.remove(&session_id) else {
                continue;
            };
            let summary = news.join("\n");
            if let Err(error) = self.send_background_news(&session_id, &summary).await {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "sessions.background_news",
                    subsystem = "sessions",
                    outcome = "error",
                    session_id,
                    "cannot wake the agent with its finished background work"
                );
                self.background_news.insert(session_id, news);
            }
        }
    }

    pub(super) fn drop_background_news(&mut self, session_id: &str) {
        let Some(news) = self.background_news.remove(session_id) else {
            return;
        };
        tracing::info!(
            event = "sessions.background_news",
            subsystem = "sessions",
            outcome = "dropped",
            session_id,
            count = news.len(),
        );
    }

    async fn send_background_news(
        &mut self,
        session_id: &str,
        summary: &str,
    ) -> Result<(), SessionError> {
        let params = SessionSendParams {
            session_id: session_id.to_owned(),
            text: background_envelope(summary),
            ..SessionSendParams::default()
        };
        let params = serde_json::to_value(params).map_err(|error| SessionError::Encode {
            what: "a background wake".to_owned(),
            source: error,
        })?;
        let command: ParsedCommand = parse_command(SessionsSend::NAME, params)?;
        let owner = self.app_of(session_id).await?;
        let ctx = CommandContext {
            wake: Some(Wake {
                reason: WakeReason::Background,
                summary: Some(summary.to_owned()),
            }),
            ..CommandContext::system(crate::agents::background_wake_command(), owner)
        };
        super::boxed(|| self.command(command, ctx)).await.map(drop)
    }

    async fn report_ready(&mut self, watcher: &str) -> bool {
        if self.lifecycle.retiring.contains(watcher) || self.load(watcher).await.is_err() {
            return false;
        }
        self.reconcile_session_usage_limit(watcher).await;
        let Some(state) = self.state.sessions.get(watcher) else {
            return false;
        };
        !self.tree_paused(watcher)
            && !state.value.archived
            && !state.value.session.worktree_removed
            && state.value.session.usage_limit.is_none()
    }

    async fn background_ready(&mut self, watcher: &str) -> bool {
        if !self.report_ready(watcher).await {
            return false;
        }
        let Some(state) = self.state.sessions.get(watcher) else {
            return false;
        };
        let session = &state.value.session;
        state.run.is_none()
            && state.value.status != SessionStatus::Running
            && !session.busy
            && session.queue_status != Some(QueueStatus::Paused)
            && pending_interaction(session).is_none()
            && session.queued_messages.is_empty()
            && !session.blocks.iter().any(|block| is_draft(block))
    }

    async fn deliver_to(&mut self, watcher: &str) -> bool {
        let Some(agents) = self.agents.clone() else {
            return false;
        };
        if self.offering_split_report(watcher) || self.report_offer_pending(watcher).await {
            return false;
        }
        let (id, ledger) = (watcher.to_owned(), agents.clone());
        let retiring = self.lifecycle.retiring.clone();
        let reports = self
            .store
            .read(move |conn| {
                Ok(ledger.deliverable(conn, &id, &|target| retiring.contains(target))?)
            })
            .await;
        let reports = match reports {
            Ok(reports) if !reports.is_empty() => reports,
            Ok(_) => return false,
            Err(error) => {
                report_failed(Some(watcher), &error);
                return false;
            }
        };
        let pause = self.reports_held(watcher);
        if !self.ready_report_group(watcher, &reports) {
            return false;
        }
        let passive_only = reports.iter().all(|report| report.passive);
        let ids: Vec<String> = reports
            .into_iter()
            .map(|report| report.delivery_id)
            .collect();
        let mut leases = Vec::with_capacity(ids.len());
        for delivery in &ids {
            match self.fence.admit(WORK_REPORT, delivery).await {
                Ok(lease) => leases.push(lease),
                Err(_) => {
                    self.reports_dirty = true;
                    return false;
                }
            }
        }
        let (id, ledger) = (watcher.to_owned(), agents.clone());
        let offered = ids.len();
        let claimed =
            SessionStore::write(
                &self.store,
                move |tx| Ok(ledger.claim(tx, &id, &ids, None)?),
            )
            .await;
        let reports = match claimed {
            Ok(reports) if !reports.is_empty() => reports,
            Ok(_) => return false,
            Err(error) => {
                report_failed(Some(watcher), &error);
                return false;
            }
        };
        let claimed: Vec<String> = reports
            .iter()
            .map(|report| report.delivery_id.clone())
            .collect();
        let passive: Vec<(String, String)> = reports
            .iter()
            .filter(|report| super::queue::passive_reports(&report.messages))
            .map(|report| {
                let from = report.messages.last().map(|message| message.from.clone());
                (report.delivery_id.clone(), from.unwrap_or_default())
            })
            .collect();
        for (delivery, target) in &passive {
            notice_moved("claimed", delivery, watcher, target);
        }
        let messages: Vec<AgentMessage> = reports
            .into_iter()
            .flat_map(|report| report.messages)
            .collect();
        let delivered: Vec<(AgentMessageKind, String)> = messages
            .iter()
            .map(|message| (message.kind, message.from.clone()))
            .collect();
        let was_paused = self
            .state
            .sessions
            .get(watcher)
            .is_some_and(|state| state.value.session.queue_status == Some(QueueStatus::Paused));
        let sent = self
            .send_reports(
                watcher,
                messages,
                claimed.clone(),
                pause,
                passive_only,
                claimed.len() < offered,
            )
            .await;
        drop(leases);
        match sent {
            Ok(delivery) => {
                for (delivery, target) in &passive {
                    notice_moved("accepted", delivery, watcher, target);
                }
                for (kind, target) in &delivered {
                    tracing::info!(
                        event = "agents.report_delivered",
                        kind = match kind {
                            AgentMessageKind::Task => "task",
                            AgentMessageKind::Message => "message",
                            AgentMessageKind::Outcome => "outcome",
                            AgentMessageKind::Attention => "attention",
                            AgentMessageKind::Notice => "notice",
                            AgentMessageKind::Unknown => "unknown",
                        },
                        delivery,
                        session_id = watcher,
                        target = target.as_str(),
                    );
                }
                if pause && !was_paused {
                    self.report_paused(watcher).await;
                }
                true
            }
            Err(error) => {
                report_failed(Some(watcher), &error);
                let returned =
                    SessionStore::write(&self.store, move |tx| Ok(agents.unclaim(tx, &claimed)?))
                        .await;
                if let Err(error) = returned {
                    report_failed(Some(watcher), &error);
                }
                false
            }
        }
    }

    async fn send_reports(
        &mut self,
        watcher: &str,
        messages: Vec<AgentMessage>,
        batches: Vec<String>,
        pause: bool,
        passive: bool,
        split: bool,
    ) -> Result<&'static str, SessionError> {
        let queued_split = self.split_report_waits_in_queue(watcher);
        let wake_prefix = !passive && super::queue::passive_reports(&messages);
        let prefix = if wake_prefix {
            super::report_dispatch::REPORT_WAKE_PREFIX
        } else if split || queued_split {
            SPLIT_REPORT_PREFIX
        } else {
            ""
        };
        let report_id = format!("{prefix}{}", Uuid::new_v4());
        let can_steer = self.report_can_steer(watcher, &messages) && !queued_split;
        if can_steer
            && !pause
            && !messages.iter().any(|m| {
                m.queue_after_turn
                    || m.coordination == Some(minicode_protocol::sessions::Coordination::Followup)
            })
        {
            let params = SessionSteerParams {
                app: None,
                session_id: watcher.to_owned(),
                text: delivery_text(&messages),
                attachments: Vec::new(),
                presentation: None,
                undo_ms: None,
            };
            let params = serde_json::to_value(params).map_err(|error| SessionError::Encode {
                what: "a report steer".to_owned(),
                source: error,
            })?;
            let command: ParsedCommand = parse_command(SessionsSteer::NAME, params)?;
            let ctx = CommandContext {
                messages: messages.clone(),
                report_batches: batches.clone(),
                ..CommandContext::system(CommandId(report_id.clone()), self.app_of(watcher).await?)
            };
            match super::boxed(|| self.command(command, ctx)).await {
                Ok(_) => return Ok("steered"),
                Err(error) if passive => return Err(error),
                Err(error) => tracing::warn!(
                    error_kind = %error.cause(),
                    event = "sessions.report_steer",
                    subsystem = "sessions",
                    outcome = "queued",
                    session_id = watcher,
                    "a report the running turn didn't take as a steer waits in the queue"
                ),
            }
        }
        let params = SessionQueueParams {
            app: None,
            session_id: watcher.to_owned(),
            text: delivery_text(&messages),
            attachments: Vec::new(),
            presentation: None,
            follow_up: Some(FollowUpBehavior::Queue),
            undo_ms: None,
        };
        let params = serde_json::to_value(params).map_err(|error| SessionError::Encode {
            what: "a report turn".to_owned(),
            source: error,
        })?;
        let command: ParsedCommand = parse_command(SessionsQueue::NAME, params)?;
        let queue_id = messages
            .iter()
            .find(|m| {
                m.coordination == Some(minicode_protocol::sessions::Coordination::Followup)
                    || (m.kind == AgentMessageKind::Task && m.queue_after_turn)
            })
            .and_then(|m| m.delivery_id.as_deref())
            .map(crate::agents::reports::followup_queue_id)
            .unwrap_or(report_id);
        let ctx = CommandContext {
            messages,
            report_batches: batches,
            pause_queue: pause,
            ..CommandContext::system(CommandId(queue_id), self.app_of(watcher).await?)
        };
        super::boxed(|| self.command(command, ctx))
            .await
            .map(|_| "queued")
    }

    pub(super) async fn sync_interaction(&mut self, id: &str) {
        let Some(agents) = self.agents.clone() else {
            return;
        };
        let live = self.state.sessions.get(id).and_then(|state| {
            let run = state.run.as_ref()?;
            let pending = pending_interaction(&state.value.session)?;
            Some((format!("{}:{}", run.id, pending.request_id.0), pending))
        });
        if live.is_none() && !self.attention.contains(id) {
            return;
        }
        let Some(current) = self.state.sessions.get(id).map(|state| state.value.clone()) else {
            self.attention.remove(id);
            return;
        };
        let raised = live.is_some();
        let refreshed = SessionStore::write(&self.store, move |tx| {
            let live = live.as_ref().map(|(key, pending)| (key.as_str(), pending));
            Ok(agents.refresh_attention(tx, &current, live)?)
        })
        .await;
        match refreshed {
            Ok(changed) => {
                if raised {
                    self.attention.insert(id.to_owned());
                } else {
                    self.attention.remove(id);
                }
                if changed {
                    self.reports_dirty = true;
                }
            }
            Err(error) => report_failed(Some(id), &error),
        }
    }

    pub(super) fn end_stale_grant(&self, session_id: &str) {
        let live = self
            .running(session_id)
            .filter(|run| !run.cancelled && !run.storage_failed)
            .map(|run| run.id.as_str());
        self.grants.keep_only(session_id, live);
    }

    pub(super) async fn check_grant(&self, grant: &TurnGrant) -> Result<(), SessionError> {
        let session_id = grant.session_id.as_str();
        let active = grant.mode != AgentMode::Own
            && !self.state.closing
            && !self.lifecycle.retiring.contains(session_id)
            && self.grants.resolve(grant.token.expose()).as_ref() == Some(grant)
            && self.state.sessions.get(session_id).is_some_and(|state| {
                state.value.status == SessionStatus::Running
                    && state.value.app == grant.app
                    && AgentMode::grant(state.value.agent_mode) == Some(grant.mode)
                    && state.run.as_ref().is_some_and(|run| {
                        run.id == grant.run_id && !run.cancelled && !run.storage_failed
                    })
            });
        if !active {
            return Err(SessionError::NoAgentTurn);
        }
        let Some(agents) = self.agents.clone() else {
            return Err(SessionError::NoAgentTurn);
        };
        let id = session_id.to_owned();
        let creation =
            SessionStore::read(&self.store, move |conn| Ok(agents.creation(conn, &id)?)).await?;
        if creation.is_some_and(|creation| {
            creation.kind == CreationKind::Attached
                && (!creation.may_orchestrate || grant.mode != AgentMode::Orchestrate)
        }) {
            return Err(SessionError::NoAgentTurn);
        }
        Ok(())
    }

    pub(super) fn granted(&self, session_id: &str) -> bool {
        self.state
            .sessions
            .get(session_id)
            .is_some_and(|state| self.grants_agents(&state.value))
    }

    pub(super) fn grants_agents(&self, value: &HostSession) -> bool {
        AgentMode::grant(value.agent_mode).is_some()
            && self.agent_endpoint.is_some()
            && self.agents.is_some()
    }

    pub(super) fn open_grant(&self, session_id: &str) -> Option<AgentGrant> {
        if !self.granted(session_id) {
            return None;
        }
        let endpoint = self.agent_endpoint.as_ref()?;
        if std::fs::symlink_metadata(&endpoint.cli.path).is_err()
            && let Err(error) = endpoint.cli.ensure()
        {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "agents.cli_link",
                subsystem = "sessions",
                outcome = "error",
                "cannot link the agent CLI: {error}"
            );
        }
        let token = self.grants.token(session_id);
        Some(AgentGrant {
            endpoint: endpoint.socket.to_string_lossy().into_owned(),
            token: token.expose().to_owned(),
            bin_dir: endpoint.cli.bin_dir.clone(),
        })
    }

    pub(super) fn activate_grant(&self, session_id: &str, run_id: &str) {
        if !self.granted(session_id) {
            return;
        }
        let Some((mode, app)) = self.state.sessions.get(session_id).and_then(|state| {
            AgentMode::grant(state.value.agent_mode).map(|mode| (mode, state.value.app))
        }) else {
            return;
        };
        self.grants.activate(session_id, run_id, mode, app);
    }

    pub(super) async fn children_running(&self, parent: &str) -> Result<bool, SessionError> {
        let Some(agents) = self.agents.clone() else {
            return Ok(false);
        };
        let parent = parent.to_owned();
        SessionStore::read(&self.store, move |conn| {
            let children = agents.children(conn, &parent)?;
            SessionStore::any_running(conn, &children)
        })
        .await
    }
}

pub(crate) fn background_envelope(summary: &str) -> String {
    format!("<minicode kind=\"background\">\n{summary}\n</minicode>")
}

fn refused(code: ErrorCode, reason: &'static str, message: &str) -> SessionError {
    SessionError::Wire(BackendError::new(code, message).with_reason(reason))
}

fn no_ledger() -> SessionError {
    refused(
        ErrorCode::Unavailable,
        "agents_unavailable",
        "This daemon runs no agents workflow",
    )
}

pub(crate) struct TurnContext {
    pub run_id: String,
    pub reports: Vec<ClaimedReport>,
    pub text: String,
}

const SPLIT_REPORT_PREFIX: &str = "report-split:";

pub(super) fn split_report(id: &str, messages: &[AgentMessage]) -> bool {
    (id.starts_with(SPLIT_REPORT_PREFIX)
        || id.starts_with(super::report_dispatch::REPORT_WAKE_PREFIX))
        && messages.iter().any(|m| m.delivery_id.is_some())
}

impl SessionCore {
    pub(super) async fn with_context(
        &mut self,
        session_id: &str,
        ctx: &CommandContext,
        effects: Vec<Effect>,
        released: bool,
    ) -> Vec<Effect> {
        if !ctx.report_batches.is_empty()
            || self.reports_held(session_id)
            || ctx
                .queued_message_id
                .as_deref()
                .is_some_and(|id| split_report(id, &ctx.messages))
            || self.offering_split_report(session_id)
            || self.split_report_waits_in_queue(session_id)
            || self.report_offer_pending(session_id).await
        {
            return effects;
        }
        let Some((run_id, quota_resume)) = effects.iter().find_map(|effect| match effect {
            Effect::StartRun {
                run_id,
                resumes_at_reset,
                ..
            } => Some((run_id.clone(), *resumes_at_reset)),
            _ => None,
        }) else {
            return effects;
        };
        if !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Submit(_) | Effect::Rewind { .. }))
        {
            return effects;
        }
        let Some(agents) = self.agents.clone() else {
            return effects;
        };
        let (id, ledger) = (session_id.to_owned(), agents.clone());
        let retiring = self.lifecycle.retiring.clone();
        let waiting = self
            .store
            .read(move |conn| {
                Ok(ledger.deliverable(conn, &id, &|target| retiring.contains(target))?)
            })
            .await;
        let ids: Vec<String> = match waiting {
            Ok(reports) => context_report_ids(reports, quota_resume || released),
            Err(error) => {
                report_failed(Some(session_id), &error);
                return effects;
            }
        };
        if ids.is_empty() {
            return effects;
        }
        let (id, ledger) = (session_id.to_owned(), agents);
        let offered = run_id.clone();
        let claimed = SessionStore::write(&self.store, move |tx| {
            Ok(ledger.claim(tx, &id, &ids, Some(&offered))?)
        })
        .await;
        let reports = match claimed {
            Ok(reports) if !reports.is_empty() => reports,
            Ok(_) => return effects,
            Err(error) => {
                report_failed(Some(session_id), &error);
                return effects;
            }
        };
        for report in &reports {
            let target = report.messages.last().map(|message| message.from.as_str());
            notice_moved(
                "claimed",
                &report.delivery_id,
                session_id,
                target.unwrap_or_default(),
            );
        }
        self.runtime
            .entry(session_id.to_owned())
            .or_default()
            .context = Some(TurnContext {
            run_id,
            reports,
            text: String::new(),
        });
        effects
    }

    pub(super) async fn context_taken(&mut self, session_id: &str, run_id: &str, certain: bool) {
        let Some(context) = self
            .runtime
            .get_mut(session_id)
            .and_then(|runtime| runtime.context.take_if(|context| context.run_id == run_id))
        else {
            return;
        };
        let (Some(agents), Some(state)) =
            (self.agents.clone(), self.state.sessions.get_mut(session_id))
        else {
            return;
        };
        let messages: Vec<AgentMessage> = context
            .reports
            .iter()
            .flat_map(|report| report.messages.iter().cloned())
            .collect();
        let now = self.clock.now_ms();
        let block_id = format!("{run_id}:context");
        let block = UserBlock {
            id: block_id.clone(),
            actor: messages
                .first()
                .map(|message| Box::new(Actor::agent(&message.from))),
            text: context.text,
            agent_messages: messages,
            dispatched_at: Some(now),
            accepted_at: certain.then_some(now),
            ..UserBlock::default()
        };
        let blocks = &mut state.value.session.blocks;
        let at = last_turn_block(blocks).map_or(blocks.len(), |turn| turn + 1);
        blocks.insert(at, Arc::new(Block::User(block)));
        let mut changed = state.pending.clone();
        changed.merge(ChangedBlocks {
            ids: vec![block_id],
            fields: true,
        });
        let ids: Vec<String> = context
            .reports
            .iter()
            .map(|report| report.delivery_id.clone())
            .collect();
        let accepted = ids.clone();
        super::report_dispatch::remove_projected(
            &mut state.value.session.pending_agent_messages,
            &accepted,
        );
        let also: effects::AlsoWrite = Box::new(move |tx| {
            agents.accepted(tx, &accepted)?;
            Ok(Vec::new())
        });
        let saved = Box::pin(effects::persist_with(
            &self.store,
            state,
            &changed,
            now,
            &self.agents,
            also,
        ))
        .await;
        match saved {
            Ok(_) => {
                effects::publish(&self.events, state);
                self.reports_dirty = true;
                for report in &context.reports {
                    let target = report.messages.last().map(|message| message.from.as_str());
                    notice_moved(
                        if certain { "accepted" } else { "uncertain" },
                        &report.delivery_id,
                        session_id,
                        target.unwrap_or_default(),
                    );
                }
            }
            Err(error) => {
                self.save_failed(session_id, &error);
                self.context_waits(session_id, ids).await;
            }
        }
    }

    pub(super) async fn context_lost(&mut self, session_id: &str) {
        let Some(context) = self
            .runtime
            .get_mut(session_id)
            .and_then(|runtime| runtime.context.take())
        else {
            return;
        };
        let ids = context
            .reports
            .iter()
            .map(|report| report.delivery_id.clone())
            .collect();
        self.context_waits(session_id, ids).await;
    }

    pub(super) async fn context_waits(&mut self, session_id: &str, ids: Vec<String>) {
        let Some(agents) = self.agents.clone() else {
            return;
        };
        let back = ids.clone();
        match SessionStore::write(&self.store, move |tx| Ok(agents.unclaim(tx, &back)?)).await {
            Ok(_) => {
                self.reports_dirty = true;
                for delivery in &ids {
                    tracing::info!(
                        event = "agents.notice",
                        subsystem = "sessions",
                        outcome = "returned",
                        delivery = delivery.as_str(),
                        session_id,
                    );
                }
            }
            Err(error) => report_failed(Some(session_id), &error),
        }
    }
}

pub(super) fn noticed(notices: &[NoticeChange]) {
    for notice in notices {
        tracing::info!(
            event = "agents.notice",
            subsystem = "sessions",
            outcome = if notice.withdrawn {
                "withdrawn"
            } else {
                "pending"
            },
            delivery = notice.delivery_id.as_str(),
            session_id = notice.watcher.as_str(),
            target = notice.subject.as_str(),
            action = action_name(notice.action),
        );
    }
}

fn notice_moved(outcome: &'static str, delivery: &str, watcher: &str, target: &str) {
    tracing::info!(
        event = "agents.notice",
        subsystem = "sessions",
        outcome,
        delivery,
        session_id = watcher,
        target,
    );
}

fn report_failed(watcher: Option<&str>, error: &dyn LogCause) {
    tracing::warn!(
        error_kind = %error.cause(),
        event = "agents.report",
        subsystem = "sessions",
        outcome = "error",
        watcher = watcher.unwrap_or_default(),
        "cannot deliver agent reports"
    );
}

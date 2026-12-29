use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{SessionCore, queue, report_dispatch};
use crate::command::ParsedCommand;
use crate::decide::{CommandContext, CoreState, Decision, save_now};
use crate::errors::SessionError;
use crate::store::SessionStore;
use minicode_kernel::{CommandId, LogCause};
use minicode_platform::store::Store;
use minicode_protocol::sessions::{
    Actor, Block, CommandReceipt, HostSession, QueuePause, QueueStatus, Session,
    SessionCancelParams, SessionStatus,
};
use minicode_runtime::receipts;
use minicode_transcript::turns::last_turn_block;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StopHold {
    root: String,
    paused: bool,
    #[serde(default)]
    users: bool,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub(super) pauses: std::collections::BTreeSet<String>,
}

pub(super) enum UserAct {
    Turn,
    Stop,
}

#[derive(Serialize, Deserialize)]
enum StopAttempt {
    Pending(StopPlan),
    Finished(Option<CommandReceipt>),
}

#[derive(Serialize, Deserialize)]
struct StopPlan {
    below: Vec<String>,
    members: Vec<StopMember>,
    root_revision: u64,
}

#[derive(Serialize, Deserialize)]
struct StopMember {
    session_id: String,
    run_id: Option<String>,
    background_revision: Option<u64>,
}

impl SessionCore {
    pub(super) async fn stop_all(
        &mut self,
        params: SessionCancelParams,
        ctx: CommandContext,
        signature: String,
    ) -> Result<CommandReceipt, SessionError> {
        let root = params.session_id;
        self.check_owner(&root, ctx.owner).await?;
        let StopPlan {
            below,
            mut members,
            root_revision,
        } = match self.stop_attempt(&ctx.command_id, &signature).await? {
            Some(StopAttempt::Finished(receipt)) => return receipt.ok_or(SessionError::StaleRun),
            Some(StopAttempt::Pending(plan)) => plan,
            None => {
                let below = self.attached_below(&root).await?;
                let mut members = Vec::new();
                for id in below.iter().chain(std::iter::once(&root)) {
                    match self.load(id).await {
                        Ok(()) => {}
                        Err(SessionError::SessionNotFound(_)) if id != &root => continue,
                        Err(error) => return Err(error),
                    }
                    self.flush(id).await?;
                    let state = &self.state.sessions[id];
                    let requested = (id == &root).then_some(params.run_id.as_deref()).flatten();
                    let current = state
                        .value
                        .run_id
                        .as_deref()
                        .filter(|_| state.value.status == SessionStatus::Running);
                    let run_id = requested.or(current);
                    let background_revision = (run_id.is_none() && state.background_work() > 0)
                        .then_some(state.saved.revision);
                    if run_id.is_some() || background_revision.is_some() {
                        members.push(StopMember {
                            session_id: id.clone(),
                            run_id: run_id.map(str::to_owned),
                            background_revision,
                        });
                    }
                }
                let command_id = ctx.command_id.clone();
                let signed = signature.clone();
                let now = self.clock.now_ms();
                let root_revision = self.state.sessions[&root].saved.revision;
                let pending = StopAttempt::Pending(StopPlan {
                    below,
                    members,
                    root_revision,
                });
                SessionStore::write(&self.store, move |tx| {
                    receipts::record(tx, &command_id, &signed, &pending, now)?;
                    match pending {
                        StopAttempt::Pending(plan) => Ok(plan),
                        StopAttempt::Finished(_) => unreachable!(),
                    }
                })
                .await?
            }
        };
        let mut stopped = Vec::new();
        let mut failure = None;
        if let Some(grant) = &ctx.grant
            && let Some(at) = members
                .iter()
                .position(|member| member.session_id == grant.session_id)
        {
            let granted = members.remove(at);
            members.push(granted);
        }
        self.stopping_all = true;
        let mut paused_by_stop = Vec::new();
        let mut root_pause_users = false;
        let mut stopped_here = Vec::new();
        for StopMember {
            session_id: member,
            run_id,
            background_revision,
        } in members
        {
            let was_paused =
                self.state.sessions.get(&member).is_some_and(|state| {
                    state.value.session.queue_status == Some(QueueStatus::Paused)
                });
            let waiting = self
                .state
                .sessions
                .get(&member)
                .is_some_and(|state| !state.value.session.queued_messages.is_empty());
            let cancel = SessionCancelParams {
                app: None,
                session_id: member.clone(),
                run_id,
                agents: None,
            };
            let own = CommandContext {
                client: ctx.client.clone(),
                user_origin: ctx.user_origin,
                grant: ctx.grant.clone(),
                ..CommandContext::system(member_command_id(&ctx.command_id, &member), ctx.owner)
            };
            let cancel = ParsedCommand::Cancel(cancel);
            match self
                .receipt(&own.command_id, &queue::signature(&cancel, &own))
                .await
            {
                Ok(Some(receipt)) => {
                    stopped.push((member, receipt));
                    continue;
                }
                Ok(None) => {}
                Err(error) => {
                    failure.get_or_insert(error);
                    continue;
                }
            }
            if let Some(revision) = background_revision {
                match self.load(&member).await {
                    Ok(()) => {}
                    Err(SessionError::SessionNotFound(_)) if member != root => continue,
                    Err(error) => {
                        failure.get_or_insert(error);
                        continue;
                    }
                }
                if let Err(error) = self.flush(&member).await {
                    failure.get_or_insert(error);
                    continue;
                }
                if self.state.sessions[&member].saved.revision != revision {
                    continue;
                }
            }
            let cancelled = super::boxed(|| self.command(cancel, own)).await;
            match cancelled {
                Ok(receipt) => {
                    if member == root {
                        root_pause_users = waiting || was_paused;
                    } else if !was_paused {
                        paused_by_stop.push(member.clone());
                    }
                    stopped_here.push(member.clone());
                    stopped.push((member, receipt));
                }
                Err(SessionError::StaleRun) => {}
                Err(SessionError::SessionNotFound(_) | SessionError::Retiring(_))
                    if member != root => {}
                Err(error) => {
                    failure.get_or_insert(error);
                }
            }
        }
        self.stopping_all = false;
        let tree: HashSet<&str> = std::iter::once(root.as_str())
            .chain(below.iter().map(String::as_str))
            .collect();
        let mut held = Vec::new();
        for member in &stopped_here {
            let mut at = member.clone();
            while at != root {
                let Some(parent) = self.parent_of(&at).filter(|parent| tree.contains(parent))
                else {
                    break;
                };
                at = parent.to_owned();
                held.push(at.clone());
            }
        }
        let mut changed = Vec::new();
        for (id, mut paused) in held
            .into_iter()
            .map(|id| (id, false))
            .chain(paused_by_stop.into_iter().map(|id| (id, true)))
        {
            if self.report_answer_due(&id)
                && let Some(state) = self.state.sessions.get(&id)
                && state.value.session.queue_status == Some(QueueStatus::Active)
            {
                let mut next = state.clone();
                queue::pause(&mut next.value.session);
                next.pending.fields = true;
                match self.apply(&id, save_now(next)).await {
                    Ok(()) => paused = true,
                    Err(error) => {
                        failure.get_or_insert(error);
                    }
                }
            }
            let users = id == root && root_pause_users;
            self.held_reports
                .entry(id.clone())
                .and_modify(|hold| {
                    hold.root.clone_from(&root);
                    hold.users |= users;
                    hold.paused = (hold.paused || paused) && !hold.users;
                })
                .or_insert_with(|| StopHold {
                    root: root.clone(),
                    paused,
                    users,
                    ..Default::default()
                });
            changed.push(id);
        }
        self.save_holds(changed).await;
        if let Some(error) = failure {
            return Err(error);
        }
        let receipt = (!stopped.is_empty()).then(|| CommandReceipt {
            command_id: ctx.command_id.0.clone(),
            session_id: root.clone(),
            revision: stopped
                .iter()
                .find(|(member, _)| *member == root)
                .map_or(root_revision, |(_, receipt)| receipt.revision),
        });
        let finished = StopAttempt::Finished(receipt.clone());
        SessionStore::write(&self.store, move |tx| {
            receipts::complete(tx, &ctx.command_id, &signature, &finished)?;
            Ok(())
        })
        .await?;
        receipt.ok_or(SessionError::StaleRun)
    }

    async fn stop_attempt(
        &self,
        command_id: &CommandId,
        signature: &str,
    ) -> Result<Option<StopAttempt>, SessionError> {
        let id = command_id.clone();
        let signature = signature.to_owned();
        let found = self
            .store
            .read(move |conn| {
                let tx = conn.unchecked_transaction()?;
                Ok(receipts::lookup(&tx, &id, &signature))
            })
            .await?;
        Ok(found?)
    }

    fn parent_of(&self, id: &str) -> Option<&str> {
        self.state
            .sessions
            .get(id)?
            .value
            .session
            .parent_session_id
            .as_deref()
    }

    pub(super) fn reports_held(&self, watcher: &str) -> bool {
        self.held_reports.contains_key(watcher)
    }

    pub(super) async fn report_paused(&mut self, watcher: &str) {
        if let Some(hold) = self.held_reports.get_mut(watcher)
            && !hold.users
        {
            hold.paused = true;
            self.save_holds(vec![watcher.to_owned()]).await;
        }
    }

    pub(super) async fn user_acted(&mut self, session_id: &str, act: UserAct) {
        let changed: Vec<String> = match act {
            UserAct::Stop => {
                let Some(hold) = self.held_reports.get_mut(session_id) else {
                    return;
                };
                hold.paused = false;
                vec![session_id.to_owned()]
            }
            UserAct::Turn => {
                let ended: Vec<String> = self
                    .held_reports
                    .iter()
                    .filter(|(_, hold)| hold.root == session_id)
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in &ended {
                    if let Some(hold) = self.held_reports.get_mut(id) {
                        if hold.paused {
                            self.released_stops.push(id.clone());
                        }
                        if hold.pauses.is_empty() {
                            self.held_reports.remove(id);
                        } else {
                            hold.root.clear();
                            hold.paused = false;
                            hold.users = false;
                        }
                    }
                    self.reports_dirty = true;
                }
                ended
            }
        };
        self.save_holds(changed).await;
    }

    pub(super) fn release_stopped_reports(&mut self, next: &HostSession) {
        let session_id = next.session.id.as_str();
        let released = users_turn(&next.session)
            && !self.reports_held(session_id)
            && self.state.sessions.get(session_id).is_some_and(|state| {
                let session = &state.value.session;
                session.queue_status == Some(QueueStatus::Paused)
                    && session.queue_pause == Some(QueuePause::Stopped)
                    && (report_dispatch::only_reports_queued(session)
                        || (session.queued_messages.is_empty()
                            && last_turn_block(&session.blocks).is_some_and(|at| {
                                session.blocks[at + 1..]
                                    .iter()
                                    .any(|block| block.id().starts_with("uncertain-input:"))
                            })))
            });
        if released && !self.released_stops.iter().any(|id| id == session_id) {
            self.released_stops.push(session_id.to_owned());
        }
    }

    async fn save_holds(&mut self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        let holds: Vec<(String, Option<String>)> = ids
            .into_iter()
            .map(|id| {
                let hold = self
                    .held_reports
                    .get(&id)
                    .and_then(|hold| serde_json::to_string(hold).ok());
                (id, hold)
            })
            .collect();
        let saved = SessionStore::write(&self.store, move |tx| {
            for (id, hold) in &holds {
                write_hold(tx, id, hold.as_deref())?;
            }
            Ok(())
        })
        .await;
        if let Err(error) = saved {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "sessions.stop_hold",
                subsystem = "sessions",
                outcome = "error",
                "cannot save a Stop all hold: {error}"
            );
        }
    }

    pub(super) async fn drain_released_stops(&mut self) {
        for session_id in std::mem::take(&mut self.released_stops) {
            if self.load(&session_id).await.is_err() || self.flush(&session_id).await.is_err() {
                continue;
            }
            let decision = stop_released(&self.state, &session_id);
            let released = decision.next.is_some();
            if self.apply(&session_id, decision).await.is_ok() {
                if released {
                    self.steer_queued_reports(&session_id).await;
                }
                self.drain(&session_id).await;
            }
        }
    }
}

fn users_turn(session: &Session) -> bool {
    last_turn_block(&session.blocks).is_some_and(|index| {
        matches!(&*session.blocks[index], Block::User(user)
            if user.compaction.is_none()
                && user.actor.as_deref().is_some_and(Actor::is_user))
    })
}

fn stop_released(state: &CoreState, session_id: &str) -> Decision {
    let Some(current) = state.sessions.get(session_id) else {
        return Decision::default();
    };
    let session = &current.value.session;
    let released = match session.queue_status {
        Some(QueueStatus::Paused) => session.queue_pause == Some(QueuePause::Stopped),
        Some(QueueStatus::Resuming) => report_dispatch::only_reports_queued(session),
        _ => false,
    };
    if !released || !session.uncertain_queue_ids.is_empty() {
        return Decision::default();
    }
    let mut next = current.clone();
    next.value.session.queue_status =
        (!session.queued_messages.is_empty()).then_some(QueueStatus::Active);
    next.value.session.queue_pause = None;
    next.pending.fields = true;
    save_now(next)
}

pub(crate) fn read_hold(conn: &Connection, id: &str) -> Result<Option<StopHold>, SessionError> {
    let json: Option<String> = conn
        .query_row(
            "SELECT json_extract(body, '$.stopHold') FROM sessions WHERE id = ?1 AND json_valid(body)",
            [id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    json.map(|json| {
        serde_json::from_str(&json).map_err(|source| SessionError::Encode {
            what: "saved Stop all hold".into(),
            source,
        })
    })
    .transpose()
}

impl StopHold {
    pub(super) fn only_pause(&self) -> bool {
        self.root.is_empty()
    }

    pub(super) fn write(&self, tx: &Transaction<'_>, id: &str) -> Result<(), SessionError> {
        let json = serde_json::to_string(self).map_err(|source| SessionError::Encode {
            what: "tree pause".into(),
            source,
        })?;
        write_hold(tx, id, Some(&json))
    }
}

pub(super) fn write_hold(
    tx: &Transaction<'_>,
    id: &str,
    hold: Option<&str>,
) -> Result<(), SessionError> {
    tx.execute(
        "UPDATE sessions SET body = CASE WHEN ?2 IS NULL THEN json_remove(body, '$.stopHold') \
         ELSE json_set(body, '$.stopHold', json(?2)) END WHERE id = ?1",
        rusqlite::params![id, hold],
    )?;
    Ok(())
}

pub(crate) async fn held_at_boot(store: &Store) -> Result<HashMap<String, StopHold>, SessionError> {
    SessionStore::read(store, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id FROM sessions WHERE json_valid(body) \
             AND json_type(body, '$.stopHold') = 'object' ORDER BY id",
        )?;
        let ids = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut holds = HashMap::new();
        for id in ids {
            if let Some(hold) = read_hold(conn, &id)? {
                holds.insert(id, hold);
            }
        }
        Ok(holds)
    })
    .await
}

fn member_command_id(command_id: &CommandId, member: &str) -> CommandId {
    CommandId(hex::encode(Sha256::digest(format!(
        "stop:{}:{member}",
        command_id.0
    ))))
}

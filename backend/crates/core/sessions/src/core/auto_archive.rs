use std::cmp::min;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use super::lifecycle::Change;
use super::{CoreMsg, SessionCore};
use crate::errors::SessionError;
use crate::metadata::SessionPatch;
use crate::park::after;
use crate::ports::{AutoArchiveKeep, AutoArchivePolicy, AutoArchiveScope};
use crate::store::SessionStore;
use minicode_kernel::error::BackendError;
use minicode_kernel::{LogCause, testing};
use minicode_protocol::sessions::Actor;
use minicode_protocol::settings::SettingChange;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

const SWEEP_EVERY_MS: i64 = 60 * 60 * 1000;

const RECHECK: Duration = super::usage_resume::RECHECK;

const CHECKED: &str = "sessions.auto_archive.checked";

pub(super) struct AutoArchive {
    policies: Vec<AutoArchivePolicy>,
    pub(super) keep: Option<Arc<dyn AutoArchiveKeep>>,
    next_sweep: i64,
}

impl AutoArchive {
    pub(super) fn new(
        policies: Vec<AutoArchivePolicy>,
        keep: Option<Arc<dyn AutoArchiveKeep>>,
    ) -> AutoArchive {
        AutoArchive {
            policies,
            keep,
            next_sweep: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Member {
    pub kept: bool,
    pub safe: bool,
    pub active_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Facts {
    pub now: i64,
    pub days: u32,
    pub has_parent: bool,
    pub settled: bool,
    pub members: Vec<Member>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    Archive,
    Stay,
}

pub(crate) fn decide(policy: &AutoArchivePolicy, facts: &Facts) -> Decision {
    let scoped = match policy.scope {
        AutoArchiveScope::Every => true,
        AutoArchiveScope::ChildrenOnly => facts.has_parent,
    };
    let before = cutoff(facts.now, facts.days);
    let idle = facts
        .members
        .iter()
        .all(|member| !member.kept && member.safe && member.active_at < before);
    if scoped && facts.settled && idle {
        Decision::Archive
    } else {
        Decision::Stay
    }
}

fn cutoff(now: i64, days: u32) -> i64 {
    now.saturating_sub(i64::from(days).saturating_mul(DAY_MS))
}

fn parents_first(rows: Vec<(String, Option<String>)>) -> Vec<String> {
    let parents: HashMap<&str, &str> = rows
        .iter()
        .filter_map(|(id, parent)| Some((id.as_str(), parent.as_deref()?)))
        .collect();
    let depth = |id: &str| {
        let mut depth = 0_usize;
        let mut at = id;
        while let Some(parent) = parents.get(at) {
            depth += 1;
            at = parent;
        }
        depth
    };
    let mut ordered: Vec<(usize, &str)> = rows
        .iter()
        .map(|(id, _)| (depth(id.as_str()), id.as_str()))
        .collect();
    ordered.sort_by_key(|(depth, _)| *depth);
    ordered.into_iter().map(|(_, id)| id.to_owned()).collect()
}

impl SessionCore {
    pub(super) async fn start_auto_archive(&mut self) {
        if !self.auto_archive.policies.is_empty() {
            self.auto_archive_tick().await;
        }
    }

    pub(super) async fn auto_archive_tick(&mut self) {
        if self.state.closing {
            return;
        }
        let now = self.clock.now_ms();
        if now >= self.auto_archive.next_sweep {
            self.auto_archive.next_sweep = now.saturating_add(SWEEP_EVERY_MS);
            self.sweep_auto_archive(now).await;
        }
        let left = self.auto_archive.next_sweep.saturating_sub(now);
        after(
            min(Duration::from_millis(left.unsigned_abs()), RECHECK),
            self.outbox.clone(),
            CoreMsg::AutoArchiveTick,
        );
    }

    async fn sweep_auto_archive(&mut self, now: i64) {
        let mut due = Vec::new();
        for policy in self.auto_archive.policies.clone() {
            match self.auto_archive_days(&policy).await {
                Ok(Some(days)) => due.push((policy, cutoff(now, days))),
                Ok(None) => {}
                Err(error) => failed(None, &error),
            }
        }
        if due.is_empty() {
            return;
        }
        let (store, outbox) = (self.store.clone(), self.outbox.clone());
        tokio::spawn(async move {
            for (policy, before) in due {
                let rows = SessionStore::read(&store, move |conn| {
                    SessionStore::auto_archive_candidates(
                        conn,
                        policy.app,
                        before,
                        policy.scope == AutoArchiveScope::ChildrenOnly,
                    )
                })
                .await;
                let rows = match rows {
                    Ok(rows) => rows,
                    Err(error) => {
                        failed(None, &error);
                        continue;
                    }
                };
                for session_id in parents_first(rows) {
                    let candidate = CoreMsg::AutoArchiveCandidate { policy, session_id };
                    if outbox.send(candidate).await.is_err() {
                        return;
                    }
                }
            }
        });
    }

    async fn auto_archive_days(
        &self,
        policy: &AutoArchivePolicy,
    ) -> Result<Option<u32>, BackendError> {
        let values = self.settings.values(vec![policy.days]).await?;
        Ok(values.iter().find_map(|change| match change {
            SettingChange::SessionsAutoArchiveDaysMinicode(days)
            | SettingChange::SessionsAutoArchiveDaysMinibot(days) => *days,
            _ => None,
        }))
    }

    pub(super) async fn auto_archive_candidate(&mut self, policy: AutoArchivePolicy, id: &str) {
        let below = match self.attached_below(id).await {
            Ok(below) => below,
            Err(error) => {
                failed(Some(id), &error);
                return;
            }
        };
        match self.try_auto_archive(&policy, id, &below).await {
            Ok(Some(affected)) => {
                tracing::info!(
                    event = "sessions.auto_archived",
                    subsystem = "sessions",
                    outcome = "ok",
                    app = %policy.app,
                    session = %id,
                    affected,
                    "archived an idle session"
                );
            }
            Ok(None) | Err(SessionError::SessionNotFound(_) | SessionError::AutoArchiveKept(_)) => {
            }
            Err(error) => failed(Some(id), &error),
        }
        for member in &below {
            self.release_if_idle(member);
        }
    }

    async fn try_auto_archive(
        &mut self,
        policy: &AutoArchivePolicy,
        id: &str,
        below: &[String],
    ) -> Result<Option<u32>, SessionError> {
        if self.state.closing {
            return Ok(None);
        }
        let Some(days) = self.auto_archive_days(policy).await? else {
            return Ok(None);
        };
        let mut subtree = vec![id.to_owned()];
        subtree.extend_from_slice(below);
        if self.auto_archive_kept(policy, subtree.clone()).await? {
            return Ok(None);
        }
        let facts = self.auto_archive_facts(id, below, days).await?;
        if decide(policy, &facts) != Decision::Archive {
            return Ok(None);
        }
        if testing::pause_armed(CHECKED) {
            let _ = tokio::task::spawn_blocking(|| testing::pause(CHECKED)).await;
        }
        let change = Change {
            unless_kept: true,
            ..Change::of(SessionPatch {
                archived: Some(true),
                ..SessionPatch::default()
            })
        };
        let (_, affected) = self
            .update(id, Some(policy.app), None, &change, None, Actor::daemon())
            .await?;
        Ok(Some(affected))
    }

    async fn auto_archive_kept(
        &self,
        policy: &AutoArchivePolicy,
        subtree: Vec<String>,
    ) -> Result<bool, SessionError> {
        let keep = self.auto_archive.keep.clone();
        let app = policy.app;
        SessionStore::read(&self.store, move |conn| {
            for id in &subtree {
                if SessionStore::auto_archive_kept(conn, id)? {
                    return Ok(true);
                }
            }
            match keep {
                Some(keep) => keep.kept(conn, app, &subtree),
                None => Ok(false),
            }
        })
        .await
    }

    async fn auto_archive_facts(
        &mut self,
        id: &str,
        below: &[String],
        days: u32,
    ) -> Result<Facts, SessionError> {
        self.load(id).await?;
        let mut members = vec![self.auto_archive_member(id).await?];
        for member in below {
            self.load(member).await?;
            if self
                .state
                .sessions
                .get(member)
                .is_some_and(|state| !state.value.archived)
            {
                members.push(self.auto_archive_member(member).await?);
            }
        }
        let has_parent = self
            .state
            .sessions
            .get(id)
            .is_some_and(|state| state.value.session.parent_session_id.is_some());
        let (key, agents) = (id.to_owned(), self.agents.clone());
        let settled = SessionStore::read(&self.store, move |conn| match agents {
            Some(agents) => Ok(agents.subtree_settled(conn, &key)?),
            None => Ok(true),
        })
        .await?;
        Ok(Facts {
            now: self.clock.now_ms(),
            days,
            has_parent,
            settled,
            members,
        })
    }

    async fn auto_archive_member(&self, id: &str) -> Result<Member, SessionError> {
        let key = id.to_owned();
        let (unarchived_at, kept) = SessionStore::read(&self.store, move |conn| {
            Ok((
                SessionStore::unarchived_at(conn, &key)?,
                SessionStore::auto_archive_kept(conn, &key)?,
            ))
        })
        .await?;
        let updated_at = self
            .state
            .sessions
            .get(id)
            .map_or(i64::MAX, |state| state.value.updated_at);
        Ok(Member {
            kept,
            safe: self.no_live_work(id, false),
            active_at: updated_at.max(unarchived_at.unwrap_or(0)),
        })
    }
}

fn failed(session: Option<&str>, error: &(impl LogCause + std::fmt::Display)) {
    tracing::warn!(
        event = "sessions.auto_archived",
        subsystem = "sessions",
        outcome = "error",
        error_kind = %error.cause(),
        session = session.unwrap_or_default(),
        "cannot auto-archive: {error}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_protocol::AppId;
    use minicode_protocol::settings::SettingKey;

    const NOW: i64 = 100 * DAY_MS;

    fn policy(scope: AutoArchiveScope) -> AutoArchivePolicy {
        AutoArchivePolicy {
            app: AppId::MINICODE,
            days: SettingKey::SessionsAutoArchiveDaysMinicode,
            scope,
        }
    }

    fn idle(active_at: i64) -> Member {
        Member {
            kept: false,
            safe: true,
            active_at,
        }
    }

    fn facts(members: Vec<Member>) -> Facts {
        Facts {
            now: NOW,
            days: 7,
            has_parent: false,
            settled: true,
            members,
        }
    }

    const OLD: i64 = NOW - 8 * DAY_MS;

    #[test]
    fn the_scope_decides_who_may_archive() {
        let root = facts(vec![idle(OLD)]);
        let child = Facts {
            has_parent: true,
            ..root.clone()
        };
        let only = policy(AutoArchiveScope::ChildrenOnly);
        assert_eq!(decide(&only, &root), Decision::Stay);
        assert_eq!(decide(&only, &child), Decision::Archive);
        let every = policy(AutoArchiveScope::Every);
        assert_eq!(decide(&every, &root), Decision::Archive);
        assert_eq!(decide(&every, &child), Decision::Archive);
    }

    #[test]
    fn every_member_must_be_idle_and_past_the_age() {
        let every = policy(AutoArchiveScope::Every);
        let edge = NOW - 7 * DAY_MS;
        assert_eq!(
            decide(&every, &facts(vec![idle(edge + 60_000)])),
            Decision::Stay
        );
        assert_eq!(
            decide(&every, &facts(vec![idle(edge - 1)])),
            Decision::Archive
        );
        assert_eq!(
            decide(&every, &facts(vec![idle(OLD), idle(NOW - DAY_MS)])),
            Decision::Stay
        );
        let busy = Member {
            kept: false,
            safe: false,
            active_at: OLD,
        };
        assert_eq!(
            decide(&every, &facts(vec![idle(OLD), busy])),
            Decision::Stay
        );
        let unsettled = Facts {
            settled: false,
            ..facts(vec![idle(OLD)])
        };
        assert_eq!(decide(&every, &unsettled), Decision::Stay);
    }

    #[test]
    fn a_parent_goes_before_the_children_due_with_it() {
        let row = |id: &str, parent: Option<&str>| (id.to_owned(), parent.map(str::to_owned));
        assert_eq!(
            parents_first(vec![
                row("grandchild", Some("child")),
                row("child", Some("root")),
                row("orphan", Some("not-due")),
                row("root", None),
            ]),
            ["root", "child", "orphan", "grandchild"]
        );
    }

    #[test]
    fn a_kept_member_prevents_its_own_or_an_ancestors_auto_archive() {
        for scope in [AutoArchiveScope::Every, AutoArchiveScope::ChildrenOnly] {
            for members in [
                vec![Member {
                    kept: true,
                    ..idle(OLD)
                }],
                vec![
                    idle(OLD),
                    Member {
                        kept: true,
                        ..idle(OLD)
                    },
                ],
            ] {
                let facts = Facts {
                    has_parent: true,
                    ..facts(members)
                };
                assert_eq!(decide(&policy(scope), &facts), Decision::Stay);
            }
        }
    }
}

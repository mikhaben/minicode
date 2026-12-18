use super::*;
use crate::recent::Recent;

pub(super) const HISTORY_QUIET: Duration = Duration::from_secs(30);

const UNREAD_ATTEMPTS: u32 = 10;

#[derive(Default)]
pub(super) struct WarmHistories {
    timer_armed: bool,
    unread: HashMap<String, Unread>,
}

#[derive(Default)]
struct Unread {
    messages: Vec<CoreMsg>,
    attempts: u32,
}

#[cfg(test)]
impl WarmHistories {
    pub(super) fn unread_messages(&self) -> usize {
        self.unread
            .values()
            .map(|unread| unread.messages.len())
            .sum()
    }
}

pub(super) async fn forward_unwatched(recent: Recent, outbox: mpsc::Sender<CoreMsg>) {
    loop {
        tokio::select! {
            () = recent.unwatched() => {}
            () = outbox.closed() => return,
        }
        if outbox.send(CoreMsg::HistoryUnwatched).await.is_err() {
            return;
        }
    }
}

impl CoreMsg {
    fn session_id(&self) -> Option<&str> {
        match self {
            CoreMsg::Command { command, .. } => command.session_id(),
            CoreMsg::Lifecycle(message) => Some(message.session_id()),
            CoreMsg::SafeInputPrepared { session_id, .. }
            | CoreMsg::SafeInputWritten { session_id, .. }
            | CoreMsg::Signal { session_id, .. }
            | CoreMsg::Opened { session_id, .. }
            | CoreMsg::Compacted { session_id, .. }
            | CoreMsg::Rewound { session_id, .. }
            | CoreMsg::QuestionKept { session_id, .. }
            | CoreMsg::Responded { session_id, .. }
            | CoreMsg::Submitted { session_id, .. }
            | CoreMsg::Parked { session_id, .. }
            | CoreMsg::InterruptRefused { session_id, .. }
            | CoreMsg::NativeAdmitted { session_id, .. }
            | CoreMsg::Gone { session_id, .. }
            | CoreMsg::Flush { session_id }
            | CoreMsg::ParkDue { session_id, .. }
            | CoreMsg::WakeGraceDue { session_id, .. }
            | CoreMsg::HeldBannerDue { session_id, .. }
            | CoreMsg::SendingDue { session_id, .. }
            | CoreMsg::IdleCompactionDue { session_id, .. }
            | CoreMsg::AutoArchiveCandidate { session_id, .. }
            | CoreMsg::UsageResumeDue { session_id, .. }
            | CoreMsg::UsageResetFound { session_id, .. }
            | CoreMsg::RetrySettle { session_id, .. }
            | CoreMsg::Steered { session_id, .. }
            | CoreMsg::Prepared { session_id, .. }
            | CoreMsg::SteerPrepared { session_id, .. }
            | CoreMsg::Titled { session_id, .. }
            | CoreMsg::CheckpointEnsured { session_id, .. }
            | CoreMsg::CheckpointDone { session_id, .. }
            | CoreMsg::CheckpointChanged { session_id, .. }
            | CoreMsg::HistoryRetry { session_id } => Some(session_id),
            CoreMsg::Rotation(_)
            | CoreMsg::IdleCompactionSetting
            | CoreMsg::AutoArchiveTick
            | CoreMsg::UsageRecoveryCheck
            | CoreMsg::Models { .. }
            | CoreMsg::CatalogModels { .. }
            | CoreMsg::ClientDetached { .. }
            | CoreMsg::HoldsLost
            | CoreMsg::FenceReleased
            | CoreMsg::Worktrees(_)
            | CoreMsg::Agents(_)
            | CoreMsg::Visuals(_)
            | CoreMsg::HistoryQuiet
            | CoreMsg::HistoryUnwatched
            | CoreMsg::Shutdown { .. } => None,
            #[cfg(test)]
            CoreMsg::Inspect(_) => None,
        }
    }
}

impl SessionState {
    fn history_stored(&self) -> bool {
        let (held, stored) = (&self.value.session.blocks, &self.saved.session.blocks);
        !self.history_shed
            && self.run.is_none()
            && self.value.status != SessionStatus::Running
            && self.pending.is_empty()
            && !held.is_empty()
            && held.len() == stored.len()
            && held
                .iter()
                .zip(stored)
                .all(|(held, stored)| Arc::ptr_eq(held, stored))
    }
}

impl SessionCore {
    pub(super) async fn with_history(&mut self, message: CoreMsg) -> Vec<CoreMsg> {
        let Some(session_id) = message.session_id().map(str::to_owned) else {
            return vec![message];
        };
        let message = match self.load_shed(&session_id).await {
            Ok(()) => message,
            Err(_) if matches!(message, CoreMsg::Command { .. }) => return vec![message],
            Err(error) => match self.hold_unread(&session_id, message, &error) {
                Some(message) => message,
                None => return Vec::new(),
            },
        };
        let held = self.histories.unread.remove(&session_id);
        let mut ready = held.map(|unread| unread.messages).unwrap_or_default();
        ready.push(message);
        ready
    }

    async fn load_shed(&mut self, session_id: &str) -> Result<(), SessionError> {
        if self.history_shed(session_id) {
            self.load(session_id).await?;
        }
        Ok(())
    }

    fn hold_unread(
        &mut self,
        session_id: &str,
        message: CoreMsg,
        error: &SessionError,
    ) -> Option<CoreMsg> {
        let unread = self
            .histories
            .unread
            .entry(session_id.to_owned())
            .or_default();
        let retry = matches!(message, CoreMsg::HistoryRetry { .. });
        let first = unread.attempts == 0;
        unread.attempts += u32::from(retry || first);
        let gives_up = self.state.closing || unread.attempts > UNREAD_ATTEMPTS;
        tracing::error!(
            error_kind = %error.cause(),
            event = "sessions.history",
            subsystem = "sessions",
            outcome = if gives_up { "lost" } else { "retry" },
            session = %session_id,
            attempts = unread.attempts,
            max_attempts = UNREAD_ATTEMPTS,
            "cannot read the history of a warm session back: {error}"
        );
        if gives_up {
            self.park(session_id);
            return Some(message);
        }
        if !retry {
            unread.messages.push(message);
        }
        if retry || first {
            let due = CoreMsg::HistoryRetry {
                session_id: session_id.to_owned(),
            };
            after(RETRY_SETTLE, self.outbox.clone(), due);
        }
        None
    }

    pub(super) fn history_shed(&self, session_id: &str) -> bool {
        self.state
            .sessions
            .get(session_id)
            .is_some_and(|state| state.history_shed)
    }

    pub(super) fn history_used(&mut self, session_id: &str) {
        if let Some(runtime) = self.runtime.get_mut(session_id) {
            runtime.history_used = Some(tokio::time::Instant::now());
        }
    }

    pub(super) async fn restore_history(&mut self, session_id: &str) -> Result<(), SessionError> {
        let key = session_id.to_owned();
        let blocks =
            SessionStore::read(&self.store, move |conn| SessionStore::blocks(conn, &key)).await?;
        if testing::test_mode() {
            FULL_LOADS.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(state) = self.state.sessions.get_mut(session_id) {
            state.saved.session.blocks.clone_from(&blocks);
            state.value.session.blocks = blocks;
            state.history_shed = false;
        }
        self.history_used(session_id);
        Ok(())
    }

    fn history_unneeded(&self, session_id: &str, runtime: &Runtime) -> bool {
        let warm = runtime.settled()
            && matches!(
                runtime.process,
                Some(Process {
                    state: ProcessState::Open(_),
                    foreign: None,
                    responses_pending: 0,
                    ..
                })
            );
        warm && !self.state.closing
            && !self.held_banners.contains_key(session_id)
            && !self.stopping(session_id)
            && !self.events.recent.watched(session_id)
            && self
                .state
                .sessions
                .get(session_id)
                .is_some_and(SessionState::history_stored)
    }

    fn unneeded_histories(&self) -> Vec<(String, Duration)> {
        self.runtime
            .iter()
            .filter(|(id, runtime)| self.history_unneeded(id, runtime))
            .map(|(id, runtime)| {
                let quiet = runtime
                    .history_used
                    .map_or(HISTORY_QUIET, |at| at.elapsed());
                (id.clone(), HISTORY_QUIET.saturating_sub(quiet))
            })
            .collect()
    }

    pub(super) fn arm_history_shed(&mut self) {
        if self.histories.timer_armed {
            return;
        }
        let next = self
            .unneeded_histories()
            .into_iter()
            .map(|(_, left)| left)
            .min();
        if let Some(left) = next {
            self.histories.timer_armed = true;
            after(left, self.outbox.clone(), CoreMsg::HistoryQuiet);
        }
    }

    pub(super) fn shed_quiet_histories(&mut self) {
        self.histories.timer_armed = false;
        for (session_id, left) in self.unneeded_histories() {
            if !left.is_zero() {
                continue;
            }
            if let Some(state) = self.state.sessions.get_mut(&session_id) {
                state.value.session.blocks = Vec::new();
                state.saved.session.blocks = Vec::new();
                state.history_shed = true;
            }
        }
    }
}

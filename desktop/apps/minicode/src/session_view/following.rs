#[cfg(all(test, target_os = "macos"))]
use super::feed_perf_tests::stress::PreparationTimings;
use super::*;
use minicode_app_client::rules::task_list::latest_task_list;
use minicode_connection::link::MachineStatus;
use minicode_connection::minicode_protocol::sessions::{
    Block, SessionStatus, SessionSync, SessionWindow,
};
use std::collections::HashSet;
use std::sync::Arc;

pub(super) enum UnpreparedAppend {
    Text(HashSet<String>),
    Anything,
}

impl UnpreparedAppend {
    fn join(&mut self, later: UnpreparedAppend) {
        match (&mut *self, later) {
            (UnpreparedAppend::Text(ids), UnpreparedAppend::Text(more)) => ids.extend(more),
            _ => *self = UnpreparedAppend::Anything,
        }
    }

    fn grown(&self, blocks: &[Arc<Block>]) -> Option<Vec<Arc<Block>>> {
        let UnpreparedAppend::Text(ids) = self else {
            return None;
        };
        let grown: Vec<_> = blocks
            .iter()
            .rev()
            .filter(|block| ids.contains(block.id()))
            .take(ids.len())
            .cloned()
            .collect();
        (grown.len() == ids.len()).then_some(grown)
    }
}

#[path = "history_load.rs"]
mod history_load;

pub(super) use history_load::FindSync;

#[derive(Default)]
pub(super) struct ConnectionHold {
    held: bool,
    seen: Option<(Option<String>, SessionStatus)>,
    stale: bool,
    home_environment: Option<String>,
    history: history_load::HistoryLoad,
}

impl ConnectionHold {
    fn clear_hold(&mut self) -> Option<(Option<String>, SessionStatus)> {
        self.held = false;
        self.stale = false;
        self.home_environment = None;
        self.seen.take()
    }
}

impl SessionView {
    pub(crate) fn expect_first_prompt_appearance(&mut self) {
        self.transcript.expect_first_prompt_appearance();
    }

    pub fn set_environment_id(&mut self, environment_id: String) {
        self.key.environment_id = environment_id;
    }

    pub fn is_loading(&self) -> bool {
        matches!(self.reading, Reading::Loading)
    }

    fn connection_safe(&self, cx: &App) -> bool {
        matches!(self.machine.status(cx), Some(MachineStatus::Open { .. }))
            && !self.machine.checking(cx)
    }

    pub(super) fn record_home(&mut self, home: String, cx: &mut Context<Self>) {
        if let Some(MachineStatus::Open { welcome }) = self.machine.status(cx) {
            self.connection_hold.home_environment = Some(welcome.environment_id);
        }
        self.transcript.set_home(Some(home));
        cx.notify();
    }

    pub(super) fn connection_changed(&mut self, cx: &mut Context<Self>) {
        match self.machine.status(cx) {
            Some(MachineStatus::Open { welcome }) => {
                let environment_changed = self
                    .connection_hold
                    .home_environment
                    .as_deref()
                    .is_some_and(|env| env != welcome.environment_id.as_str());
                if environment_changed || self.transcript.home().is_none() {
                    if environment_changed {
                        self.transcript.set_home(None);
                    }
                    self.connection_hold.home_environment = Some(welcome.environment_id);
                    self._described = Self::read_home(&self.machine, cx);
                }
            }
            _ => {
                self.connection_hold.stale = true;
            }
        }
        if !self.connection_safe(cx) {
            if !self.connection_hold.held && self.reading == Reading::Loaded {
                self.connection_hold.held = true;
                self.connection_hold.seen = self
                    .live
                    .value()
                    .map(|host| (host.run_id.clone(), host.status));
                self.composer
                    .update(cx, |composer, cx| composer.await_connection(cx));
            }
            return;
        }
        if self.connection_hold.held && !self.connection_hold.stale {
            self.release_connection_hold(cx);
        }
        self.resume_history_load(cx);
    }

    fn release_connection_hold(&mut self, cx: &mut Context<Self>) {
        let seen = self.connection_hold.clear_hold();
        let writable = self.live.value().is_some_and(|host| {
            !host.archived
                && !host.session.worktree_removed
                && seen
                    .as_ref()
                    .is_none_or(|(run, status)| *run == host.run_id && *status == host.status)
        });
        self.composer
            .update(cx, |composer, cx| composer.session_loaded(writable, cx));
    }

    fn session_answered(&mut self, writable: bool, cx: &mut Context<Self>) {
        self.connection_hold.stale = false;
        if !self.connection_hold.held {
            self.composer
                .update(cx, |composer, cx| composer.session_loaded(writable, cx));
        } else if self.connection_safe(cx) {
            self.release_connection_hold(cx);
        }
    }

    fn feed_stopped(&mut self, reading: Reading, cx: &mut Context<Self>) {
        self.connection_hold.clear_hold();
        self.connection_hold.history.pause();
        self.composer
            .update(cx, |composer, cx| composer.session_loaded(false, cx));
        if self.reading != Reading::Gone {
            self.reading = reading;
        }
        cx.notify();
    }

    pub fn read_again(&mut self, cx: &mut Context<Self>) {
        self.pins.update(cx, |pins, cx| pins.retry(cx));
        self.retry_asking_agents(cx);
        let machine = self.machine.clone();
        self.agent_feeds
            .follow_again(&machine, &self.key.session_id, cx);
        self.refresh_agents(cx);
        self.composer
            .update(cx, |composer, cx| composer.follow_session_jobs_again(cx));
        self.connection_hold.history.clear_recovery();
        if !matches!(self.reading, Reading::Failed(_)) {
            self.resume_history_load(cx);
            return;
        }
        self.reading = if self.live.value().is_some() {
            Reading::Loaded
        } else {
            Reading::Loading
        };
        if self.reading == Reading::Loading {
            self.composer
                .update(cx, |composer, cx| composer.await_session(cx));
        }
        self._follow = Self::follow(self.key.session_id.clone(), cx);
        cx.notify();
    }

    pub(crate) fn initial_window() -> Option<SessionWindow> {
        Some(SessionWindow {
            turns: history_load::INITIAL_WINDOW_TURNS,
        })
    }

    pub(super) fn follow(session_id: String, cx: &mut Context<Self>) -> Task<()> {
        Self::follow_with_window(session_id, Self::initial_window(), cx)
    }

    pub(super) fn follow_with_window(
        session_id: String,
        window: Option<SessionWindow>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let params = SessionTopicParams {
            session_id,
            view: TopicView::Chat,
            app: None,
            window,
        };
        cx.spawn(async move |view, cx| {
            loop {
                let subscribed = view.update(cx, |view, cx| {
                    view.machine.subscribe::<SessionTopic>(params.clone(), cx)
                });
                let mut subscription = match subscribed {
                    Ok(Ok(subscription)) => subscription,
                    Ok(Err(error)) => {
                        let _ = view.update(cx, |view, cx| {
                            view.feed_stopped(Reading::Failed(error.to_string()), cx)
                        });
                        return;
                    }
                    Err(_) => return,
                };
                let mut resubscribe = false;
                while let Some(step) = subscription.next().await {
                    match view.update(cx, |view, cx| view.step(step, cx)) {
                        Ok(Followed::Continue) => {}
                        Ok(Followed::Resubscribe) => {
                            resubscribe = true;
                            break;
                        }
                        Ok(Followed::Stop) | Err(_) => return,
                    }
                }
                if !resubscribe {
                    let _ = view.update(cx, |view, cx| {
                        view.feed_stopped(Reading::Failed(FEED_CLOSED.to_owned()), cx)
                    });
                    return;
                }
            }
        })
    }

    pub fn seed(
        &mut self,
        snapshot: minicode_connection::minicode_protocol::sessions::HostSession,
        cx: &mut Context<Self>,
    ) {
        self.connection_hold.history.reset(None);
        self.connection_hold.history.clear_recovery();
        self.connection_hold.history.clear_navigation();
        self.connection_hold.history.clear_find_sync();
        self.live = LiveSession::seeded(snapshot);
        self.reading = Reading::Loaded;
        self.adopt_live(false, cx);
    }

    pub(super) fn adopt_live(&mut self, animate_arrivals: bool, cx: &mut Context<Self>) {
        self.adopt(animate_arrivals, None, cx);
    }

    fn adopt(
        &mut self,
        animate_arrivals: bool,
        grown: Option<&[Arc<Block>]>,
        cx: &mut Context<Self>,
    ) {
        self.unprepared_append = None;
        #[cfg(all(test, target_os = "macos"))]
        let mut timings = PreparationTimings::default();
        #[cfg(test)]
        gpui::frame_stats::count("session preparations");
        if grown.is_none() {
            self.builtin_runs = self
                .live
                .value()
                .map(minicode_app_client::rules::builtin_runs::builtin_runs_of)
                .unwrap_or_default();
        }
        #[cfg(all(test, target_os = "macos"))]
        timings.record("prepare builtin us");
        if !self.admit_worktree(cx) {
            return;
        }
        let writable = self
            .live
            .value()
            .map(|host| !host.archived && !host.session.worktree_removed);
        if let Some(host) = self.live.value() {
            self.empty_project.sync(&host.session.cwd, cx);
            self.composer.update(cx, |composer, cx| {
                composer.follow_session(host, cx);
                match grown {
                    Some(grown) => composer.follow_grown_text(host, grown, cx),
                    None => composer.follow_backend_queue(host, cx),
                }
                if self.preparing_workspace.is_some() {
                    composer.set_loading(true, cx);
                }
            });
            self.review.update(cx, |review, cx| review.sync(host, cx));
        }
        if let Some(writable) = writable {
            self.session_answered(writable, cx);
        }
        #[cfg(all(test, target_os = "macos"))]
        timings.record("prepare controls us");
        self.sync_delivery_arrivals(animate_arrivals, grown, cx);
        self.restore_after_sync();
        let pins = self.pins.clone();
        pins.update(cx, |pins, cx| {
            pins.set_tasks(latest_task_list(self.transcript.turns()), cx)
        });
        #[cfg(all(test, target_os = "macos"))]
        timings.record("prepare transcript us");
        self.sync_prompts(grown.is_some());
        #[cfg(all(test, target_os = "macos"))]
        timings.record("prepare prompts us");
        self.refresh_agents(cx);
        self.refind(cx);
        #[cfg(all(test, target_os = "macos"))]
        timings.record("prepare agents anchor find us");
        if self.transcript.take_undiscovered_media() || grown.is_none() {
            self.load_images(cx);
            self.load_links(cx);
        }
        #[cfg(all(test, target_os = "macos"))]
        timings.record("prepare media discovery us");
        self.tick_statuses(cx);
        self.wake_for_limit(cx);
        self.sync_usage_limit_signal(cx);
        if grown.is_none() {
            self.follow_limit_accounts(cx);
        }
        #[cfg(all(test, target_os = "macos"))]
        timings.record("prepare timers us");
    }

    fn prepare_append(&mut self, append: UnpreparedAppend, cx: &mut Context<Self>) {
        if let Some(waiting) = &mut self.unprepared_append {
            waiting.join(append);
            return;
        }
        self.unprepared_append = Some(append);
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = view.update(cx, |view, cx| {
                if let Some(append) = view.unprepared_append.take() {
                    let grown = view
                        .live
                        .value()
                        .and_then(|host| append.grown(&host.session.blocks));
                    view.adopt(true, grown.as_deref(), cx);
                }
            });
        });
    }

    fn unprepared(&mut self, data: &SessionSync) -> UnpreparedAppend {
        match data {
            SessionSync::Delta { value, appends, .. } if self.live.only_text_follows(value) => {
                UnpreparedAppend::Text(
                    appends
                        .iter()
                        .map(|append| append.block_id.clone())
                        .collect(),
                )
            }
            _ => UnpreparedAppend::Anything,
        }
    }

    pub(super) fn step(
        &mut self,
        step: Result<Step<SessionTopic>, CommandError>,
        cx: &mut Context<Self>,
    ) -> Followed {
        let animate_arrivals = matches!(&step, Ok(Step::Event { .. }));
        let followed = match step {
            Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                let append_only = animate_arrivals
                    && match &data {
                        SessionSync::Delta {
                            value,
                            block_ids: None,
                            blocks,
                            appends,
                            ..
                        } if blocks.is_empty()
                            && !appends.is_empty()
                            && self.delivery.can_defer_preparation() =>
                        {
                            self.live.value().is_some_and(|known| {
                                known.status == value.status
                                    && known.run_id == value.run_id
                                    && known.session.busy == value.session.busy
                                    && known.session.pending_question
                                        == value.session.pending_question
                            })
                        }
                        _ => false,
                    };
                let append = append_only.then(|| self.unprepared(&data));
                let is_snapshot = matches!(&data, SessionSync::Snapshot { .. });
                let snapshot_before = history_load::snapshot_window_before(&data);
                if is_snapshot {
                    self.capture_before_snapshot_replacement();
                }
                let (data, kept_older) = if is_snapshot {
                    (data, 0)
                } else {
                    history_load::preserve_older_in_delta(
                        &self.live,
                        self.connection_hold.history.older_count(),
                        data,
                    )
                };
                #[cfg(all(test, target_os = "macos"))]
                let mut protocol = PreparationTimings::default();
                match self.live.apply(data) {
                    Synced::Applied => {
                        #[cfg(all(test, target_os = "macos"))]
                        protocol.record("prepare protocol us");
                        if minicode_launch::marks::mark_once(
                            minicode_launch::marks::SESSION_SNAPSHOT,
                        ) {
                            cx.defer(mark_first_session_frame);
                        }
                        self.reading = Reading::Loaded;
                        if is_snapshot {
                            self.connection_hold.history.reset(snapshot_before);
                        } else {
                            self.connection_hold.history.set_older_count(kept_older);
                        }
                        match append {
                            Some(append) => self.prepare_append(append, cx),
                            None => self.adopt_live(animate_arrivals, cx),
                        }
                        if is_snapshot {
                            self.schedule_initial_history_page(cx);
                        } else if self.connection_hold.history.needs_resume() {
                            self.resume_history_load(cx);
                        }
                        Followed::Continue
                    }
                    Synced::Resubscribe => {
                        self.connection_hold.history.pause();
                        Followed::Resubscribe
                    }
                }
            }
            Ok(Step::End { reason, .. }) => {
                self.reading = match reason {
                    EndReason::NotFound => Reading::Gone,
                    reason => Reading::Failed(end_reason(reason)),
                };
                Followed::Stop
            }
            Ok(Step::Bytes { .. } | Step::Replay { .. }) => {
                self.reading = Reading::Failed(TERMINAL_BYTES.to_owned());
                Followed::Stop
            }
            Err(CommandError::Server(error)) if error.reason.as_deref() == Some(NOT_FOUND) => {
                self.reading = Reading::Gone;
                Followed::Stop
            }
            Err(error) => {
                self.reading = Reading::Failed(error.to_string());
                Followed::Stop
            }
        };
        if matches!(followed, Followed::Stop) {
            self.connection_hold.clear_hold();
            self.connection_hold.history.pause();
            self.composer
                .update(cx, |composer, cx| composer.session_loaded(false, cx));
        }
        cx.notify();
        followed
    }
}

fn mark_first_session_frame(cx: &mut App) {
    for window in cx.windows() {
        let _ = window.update(cx, |_, window, _| {
            window.on_next_frame(|_, _| {
                minicode_launch::marks::mark_once(minicode_launch::marks::SESSION_FIRST_FRAME);
            })
        });
    }
}

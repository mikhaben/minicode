use std::collections::HashSet;
use std::time::Duration;

use gpui::{Context, Task};
use minicode_app_client::rules::builtin_runs::builtin_runs_of;
use minicode_app_client::rules::task_list::latest_task_list;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::ErrorCode;
use minicode_connection::minicode_protocol::history::{
    SessionsHistory, SessionsHistoryParams, SessionsHistoryResult,
};
use minicode_connection::minicode_protocol::sessions::{
    SessionSync, SessionView as TopicView, SnapshotWindow,
};

use super::super::{Reading, SessionView};
use crate::live::LiveSession;

pub(crate) const INITIAL_WINDOW_TURNS: u32 = 20;
pub(crate) const HISTORY_PAGE_BLOCKS: u32 = 250;
const HISTORY_ANCHOR_GONE: &str = "history_anchor_gone";
const GLIDE_DEFER_TICK: Duration = Duration::from_millis(16);
const FIRST_FRAME_SAFETY: Duration = Duration::from_millis(50);
const TRANSIENT_RETRY_DELAY: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq)]
enum SavedPlace {
    Reveal(String),
    Anchor {
        anchor: crate::transcript::RowAnchor,
        offset: gpui::Pixels,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::session_view) enum FindSync {
    Restore(String),
    StayPut,
}

#[derive(Default)]
pub(super) struct HistoryLoad {
    older_count: usize,
    next_before: Option<String>,
    paused: bool,
    deferred_first_page: bool,
    anchor_reopened: bool,
    retried_anchor: bool,
    generation: u64,
    task: Option<Task<()>>,
    last_revealed: Option<String>,
    restore_place: Option<SavedPlace>,
    find_sync: Option<FindSync>,
}

impl HistoryLoad {
    pub(super) fn reset(&mut self, next_before: Option<String>) {
        self.generation = self.generation.wrapping_add(1);
        self.task = None;
        self.older_count = 0;
        self.next_before = next_before;
        self.paused = false;
        self.deferred_first_page = false;
        self.retried_anchor = false;
    }

    pub(super) fn clear_recovery(&mut self) {
        self.anchor_reopened = false;
        self.retried_anchor = false;
    }

    pub(super) fn pause(&mut self) {
        self.task = None;
        self.deferred_first_page = false;
        if self.next_before.is_some() {
            self.paused = true;
        }
    }

    pub(super) fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.task = None;
        self.next_before = None;
        self.paused = false;
        self.deferred_first_page = false;
    }

    pub(super) fn older_count(&self) -> usize {
        self.older_count
    }

    pub(super) fn set_older_count(&mut self, count: usize) {
        self.older_count = count;
    }

    pub(super) fn needs_resume(&self) -> bool {
        self.paused && self.next_before.is_some()
    }

    pub(super) fn has_older(&self) -> bool {
        self.next_before.is_some()
    }

    pub(super) fn clear_navigation(&mut self) {
        self.last_revealed = None;
        self.restore_place = None;
    }

    pub(super) fn clear_find_sync(&mut self) -> Option<FindSync> {
        self.find_sync.take()
    }
}

pub(super) fn snapshot_window_before(sync: &SessionSync) -> Option<String> {
    match sync {
        SessionSync::Snapshot {
            window:
                Some(SnapshotWindow {
                    first_block_id: Some(first),
                    has_older: true,
                }),
            ..
        } => Some(first.clone()),
        _ => None,
    }
}

pub(super) fn preserve_older_in_delta(
    live: &LiveSession,
    older_count: usize,
    sync: SessionSync,
) -> (SessionSync, usize) {
    if older_count == 0 {
        return (sync, 0);
    }
    match sync {
        SessionSync::Delta {
            base,
            value,
            block_ids: Some(window_ids),
            blocks,
            appends,
        } => {
            let Some(known) = live.value() else {
                return (
                    SessionSync::Delta {
                        base,
                        value,
                        block_ids: Some(window_ids),
                        blocks,
                        appends,
                    },
                    0,
                );
            };
            let prefix_len = older_count.min(known.session.blocks.len());
            let window_set: HashSet<&str> = window_ids.iter().map(String::as_str).collect();
            let mut combined = Vec::with_capacity(prefix_len + window_ids.len());
            for block in &known.session.blocks[..prefix_len] {
                let id = block.id();
                if !window_set.contains(id) {
                    combined.push(id.to_owned());
                }
            }
            let kept_older = combined.len();
            combined.extend(window_ids);
            (
                SessionSync::Delta {
                    base,
                    value,
                    block_ids: Some(combined),
                    blocks,
                    appends,
                },
                kept_older,
            )
        }
        other => (other, older_count),
    }
}

impl SessionView {
    #[cfg(test)]
    pub(crate) fn history_waiting_retry(&self) -> bool {
        self.connection_hold.history.needs_resume()
    }

    pub(in crate::session_view) fn cancel_pending_navigation(&mut self) {
        self.transcript.cancel_pending_reveal();
        self.connection_hold.history.clear_navigation();
        self.connection_hold.history.find_sync = self.find.open.then_some(FindSync::StayPut);
    }

    pub(in crate::session_view) fn clear_find_sync(&mut self) -> Option<FindSync> {
        self.connection_hold.history.clear_find_sync()
    }

    pub(in crate::session_view) fn clear_restore_place(&mut self) {
        self.connection_hold.history.restore_place = None;
    }

    pub(in crate::session_view) fn find_sync_state(&self) -> Option<FindSync> {
        self.connection_hold.history.find_sync.clone()
    }

    pub(in crate::session_view) fn history_has_older(&self) -> bool {
        self.connection_hold.history.has_older()
    }

    pub(in crate::session_view) fn reveal_block_in_history(
        &mut self,
        block_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.connection_hold.history.restore_place = None;
        if self.find.open {
            self.connection_hold.history.find_sync = Some(FindSync::StayPut);
        }
        if self.transcript.reveal_block(block_id) {
            self.connection_hold.history.last_revealed = Some(block_id.to_owned());
        } else {
            self.connection_hold.history.last_revealed = None;
            self.resume_history_load(cx);
        }
        cx.notify();
    }

    pub(super) fn capture_before_snapshot_replacement(&mut self) {
        if self.live.value().is_none() {
            return;
        }
        if self.connection_hold.history.restore_place.is_none()
            && self.transcript.pending_reveal().is_none()
        {
            if let Some(block_id) = self.connection_hold.history.last_revealed.clone() {
                self.connection_hold.history.restore_place = Some(SavedPlace::Reveal(block_id));
            } else if !self.transcript.feed().is_following() {
                let top = self.transcript.feed().state().logical_scroll_top();
                if let Some(anchor) = self.transcript.row_anchor(top.item_ix) {
                    self.connection_hold.history.restore_place = Some(SavedPlace::Anchor {
                        anchor,
                        offset: top.offset_in_item,
                    });
                }
            }
        }
        if self.find.open
            && self.connection_hold.history.find_sync.is_none()
            && let Some(shown) = self.find.shown.clone()
        {
            self.connection_hold.history.find_sync = Some(FindSync::Restore(shown));
        }
    }

    pub(super) fn restore_after_sync(&mut self) {
        let Some(place) = self.connection_hold.history.restore_place.clone() else {
            return;
        };
        if self.transcript.pending_reveal().is_some() {
            self.connection_hold.history.restore_place = None;
            return;
        }
        match place {
            SavedPlace::Reveal(block_id) => {
                if self.transcript.row_of_block(&block_id).is_some() {
                    self.transcript.reveal_block(&block_id);
                    self.connection_hold.history.restore_place = None;
                    self.connection_hold.history.last_revealed = Some(block_id);
                } else if !self.connection_hold.history.has_older() {
                    self.connection_hold.history.restore_place = None;
                    self.connection_hold.history.last_revealed = None;
                }
            }
            SavedPlace::Anchor { anchor, offset } => {
                if let Some(row) = self.transcript.resolve_row_anchor(&anchor) {
                    let state = self.transcript.feed().state();
                    state.pause_following_tail();
                    state.scroll_to(gpui::ListOffset {
                        item_ix: row,
                        offset_in_item: offset,
                    });
                    self.connection_hold.history.restore_place = None;
                } else if !self.connection_hold.history.has_older() {
                    self.connection_hold.history.restore_place = None;
                }
            }
        }
    }

    pub(super) fn schedule_initial_history_page(&mut self, cx: &mut Context<Self>) {
        if self.reading != Reading::Loaded || self.connection_hold.history.next_before.is_none() {
            return;
        }
        let generation = self.connection_hold.history.generation;
        self.connection_hold.history.deferred_first_page = true;
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            if let Some(window) = cx.windows().into_iter().next() {
                let on_frame_view = view.clone();
                let scheduled = window
                    .update(cx, |_, window, _| {
                        window.on_next_frame(move |_, cx| {
                            let _ = on_frame_view.update(cx, |view, cx| {
                                view.begin_deferred_history(generation, cx);
                            });
                        });
                    })
                    .is_ok();
                if scheduled {
                    let _ = view.update(cx, |view, cx| {
                        if view.connection_hold.history.generation != generation
                            || !view.connection_hold.history.deferred_first_page
                        {
                            return;
                        }
                        view.connection_hold.history.task =
                            Some(cx.spawn(async move |view, cx| {
                                cx.background_executor().timer(FIRST_FRAME_SAFETY).await;
                                let _ = view.update(cx, |view, cx| {
                                    view.begin_deferred_history(generation, cx);
                                });
                            }));
                    });
                    return;
                }
            }
            let _ = view.update(cx, |view, cx| {
                view.begin_deferred_history(generation, cx);
            });
        });
    }

    fn begin_deferred_history(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.connection_hold.history.generation != generation
            || !self.connection_hold.history.deferred_first_page
        {
            return;
        }
        self.connection_hold.history.deferred_first_page = false;
        self.connection_hold.history.task = None;
        self.schedule_history_page(cx);
    }

    pub(super) fn schedule_history_page(&mut self, cx: &mut Context<Self>) {
        if self.reading != Reading::Loaded {
            return;
        }
        if self.connection_hold.history.task.is_some()
            || self.connection_hold.history.paused
            || self.connection_hold.history.deferred_first_page
        {
            return;
        }
        let Some(before) = self.connection_hold.history.next_before.clone() else {
            return;
        };
        let generation = self.connection_hold.history.generation;
        let request = self.machine.request::<SessionsHistory>(
            SessionsHistoryParams {
                session_id: self.key.session_id.clone(),
                before,
                limit: HISTORY_PAGE_BLOCKS,
                view: TopicView::Chat,
                app: None,
            },
            cx,
        );
        self.connection_hold.history.task = Some(cx.spawn(async move |view, cx| {
            let answer = request.await;
            loop {
                let gliding = view
                    .read_with(cx, |view, _| {
                        view.connection_hold.history.generation == generation
                            && view.transcript.feed().glide().is_running()
                    })
                    .unwrap_or(false);
                if !gliding {
                    break;
                }
                cx.background_executor().timer(GLIDE_DEFER_TICK).await;
            }
            let _ = view.update(cx, |view, cx| {
                if view.connection_hold.history.generation != generation {
                    return;
                }
                view.connection_hold.history.task = None;
                match answer {
                    Ok(page) => {
                        if view.apply_history_page(page, cx) {
                            view.schedule_history_page(cx);
                        }
                    }
                    Err(error) => view.handle_history_error(error, cx),
                }
            });
        }));
    }

    pub(super) fn resume_history_load(&mut self, cx: &mut Context<Self>) {
        if self.reading != Reading::Loaded {
            return;
        }
        if self.connection_hold.history.needs_resume() {
            self.connection_hold.history.paused = false;
            self.connection_hold.history.task = None;
            self.schedule_history_page(cx);
        }
    }

    pub(crate) fn apply_history_page(
        &mut self,
        page: SessionsHistoryResult,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.unprepared_append.is_some() {
            self.adopt_live(true, cx);
        }
        let Some(host) = self.live.value_mut() else {
            self.connection_hold.history.stop();
            return false;
        };
        let stuck_cursor = page.before.is_some()
            && (page.blocks.is_empty() || page.before == self.connection_hold.history.next_before);
        if stuck_cursor {
            self.fallback_to_full_subscription(cx);
            return false;
        }
        self.connection_hold.history.next_before = page.before;
        self.connection_hold.history.clear_recovery();

        let existing: HashSet<&str> = host.session.blocks.iter().map(|b| b.id()).collect();
        let mut seen = HashSet::with_capacity(page.blocks.len());
        let mut prepended = Vec::with_capacity(page.blocks.len());
        for block in page.blocks {
            let id = block.id();
            if !existing.contains(id) && seen.insert(id.to_owned()) {
                prepended.push(block);
            }
        }
        if prepended.is_empty() {
            if !self.connection_hold.history.has_older() {
                self.restore_after_sync();
                self.refind(cx);
            }
            return true;
        }
        let added_blocks = prepended.len();
        prepended.append(&mut host.session.blocks);
        host.session.blocks = prepended;
        self.connection_hold.history.older_count += added_blocks;

        let rows_before = self.transcript.feed().rows().len();
        self.adopt_older_history(rows_before, cx);
        true
    }

    fn adopt_older_history(&mut self, rows_before: usize, cx: &mut Context<Self>) {
        self.unprepared_append = None;
        let previous_runs = std::mem::replace(
            &mut self.builtin_runs,
            self.live.value().map(builtin_runs_of).unwrap_or_default(),
        );
        self.sync_delivery_arrivals(false, None, cx);
        let added_rows = self
            .transcript
            .feed()
            .rows()
            .len()
            .saturating_sub(rows_before);
        if let Some((row, _)) = &mut self.inset {
            *row += added_rows;
        }
        self.restore_after_sync();
        let pins = self.pins.clone();
        pins.update(cx, |pins, cx| {
            pins.set_tasks(latest_task_list(self.transcript.turns()), cx)
        });
        self.sync_prompts(false);
        if self.builtin_runs != previous_runs {
            self.sync_head_agents(cx);
        }
        self.refind(cx);
        self.load_images(cx);
        self.load_links(cx);
        cx.notify();
    }

    fn fallback_to_full_subscription(&mut self, cx: &mut Context<Self>) {
        self.connection_hold.history.stop();
        self.connection_hold.history.clear_recovery();
        self._follow = Self::follow_with_window(self.key.session_id.clone(), None, cx);
    }

    fn handle_history_error(&mut self, error: CommandError, cx: &mut Context<Self>) {
        match &error {
            CommandError::Server(server)
                if server.reason.as_deref() == Some(HISTORY_ANCHOR_GONE) =>
            {
                if !self.connection_hold.history.anchor_reopened {
                    self.connection_hold.history.anchor_reopened = true;
                    self.connection_hold.history.stop();
                    self._follow = Self::follow(self.key.session_id.clone(), cx);
                } else {
                    self.fallback_to_full_subscription(cx);
                }
            }
            CommandError::Server(server)
                if matches!(
                    server.code,
                    ErrorCode::BadRequest
                        | ErrorCode::Forbidden
                        | ErrorCode::NotFound
                        | ErrorCode::Unsupported
                ) =>
            {
                self.fallback_to_full_subscription(cx);
            }
            _ if !self.connection_safe(cx) => {
                self.connection_hold.history.pause();
            }
            _ => {
                if !self.connection_hold.history.retried_anchor {
                    self.connection_hold.history.retried_anchor = true;
                    self.connection_hold.history.paused = true;
                    let generation = self.connection_hold.history.generation;
                    self.connection_hold.history.task = Some(cx.spawn(async move |view, cx| {
                        cx.background_executor().timer(TRANSIENT_RETRY_DELAY).await;
                        let _ = view.update(cx, |view, cx| {
                            if view.connection_hold.history.generation == generation {
                                view.resume_history_load(cx);
                            }
                        });
                    }));
                } else {
                    self.fallback_to_full_subscription(cx);
                }
            }
        }
    }
}

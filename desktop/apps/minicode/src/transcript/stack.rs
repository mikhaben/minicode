use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, EntityId, FollowMode, Hsla, IntoElement, ListOffset, ListState, Pixels, Role,
    SharedString, Window, div, prelude::*, px,
};
use minicode_app_client::rules::message_foot::user_foot;
use minicode_app_client::rules::session_turns::{
    AgentTurnView, Turn, UserTurnView, is_compaction_turn, sent_at, stopped_before_sending,
};
use minicode_connection::minicode_protocol::sessions::{ActorKind, Attachment, TurnState};
use minicode_theme::{MOTION, RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, TracksButton, minicode_outline, tab_stop};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::motion::CubicBezier;
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::TypeScaled;

use super::{
    CANCEL_EDIT, CopyTurnAction, EDIT_BUTTON_ALPHA, EDIT_LAST_TURN, EditLastTurnAction, FULL_PAD,
    FULL_PAD_BOTTOM, MESSAGE_ACTIONS_GAP, MESSAGE_ACTIONS_PAD_TOP, MESSAGE_ACTIONS_PAD_X,
    MESSAGE_BUTTON_PAD, MESSAGE_ICON, MESSAGE_TIME_GAP, MESSAGE_TIME_TEXT, MORE_TEXT, NoteAction,
    RADIUS_FULL, REMOVE_NOTE, SAVE_NOTE, SHOW_LESS, SHOW_MORE, ToggleRowAction, USER_PAD_BOTTOM,
    USER_PAD_TOP,
};

pub(super) const STACK_WINDOW_MS: i64 = 60_000;
pub(super) const STACK_GAP: f32 = 3.;
const STACK_REVEAL_DURATION: Duration = MOTION.quick;
const STACK_REVEAL_TICK: Duration = Duration::from_millis(16);
const STACK_REVEAL_EXTRA_BOTTOM: f32 = 4.;
pub(super) const STACK_REVEAL_HEIGHT: f32 =
    MESSAGE_ACTIONS_PAD_TOP + MESSAGE_ICON + 2. * MESSAGE_BUTTON_PAD + STACK_REVEAL_EXTRA_BOTTOM;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum StackPos {
    #[default]
    Solo,
    First,
    Middle,
    Last,
}

impl StackPos {
    pub(super) fn has_prev(self) -> bool {
        matches!(self, Self::Middle | Self::Last)
    }

    pub(super) fn has_next(self) -> bool {
        matches!(self, Self::First | Self::Middle)
    }

    pub(super) fn is_stacked(self) -> bool {
        self != Self::Solo
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct StackMeta {
    pub(super) pos: StackPos,
    pub(super) last_sent_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BubbleCorners {
    pub(super) tl: Pixels,
    pub(super) tr: Pixels,
    pub(super) br: Pixels,
    pub(super) bl: Pixels,
}

impl BubbleCorners {
    pub(super) fn expand(self, reach: Pixels) -> Self {
        Self {
            tl: self.tl + reach,
            tr: self.tr + reach,
            br: self.br + reach,
            bl: self.bl + reach,
        }
    }

    pub(super) fn apply<E: Styled>(self, element: E) -> E {
        element
            .rounded_tl(self.tl)
            .rounded_tr(self.tr)
            .rounded_br(self.br)
            .rounded_bl(self.bl)
    }
}

pub(super) fn bubble_corners(
    chat: bool,
    single: bool,
    draft: bool,
    from_agent: bool,
    pos: StackPos,
) -> BubbleCorners {
    if !chat {
        let radius = RADIUS_DESKTOP.md;
        return BubbleCorners {
            tl: radius,
            tr: radius,
            br: radius,
            bl: radius,
        };
    }
    if pos.is_stacked() && !from_agent && !draft {
        return BubbleCorners {
            tl: RADIUS_DESKTOP.lg,
            tr: if pos.has_prev() {
                RADIUS_DESKTOP.xs
            } else {
                RADIUS_DESKTOP.lg
            },
            br: RADIUS_DESKTOP.xs,
            bl: RADIUS_DESKTOP.lg,
        };
    }
    let base = if single {
        RADIUS_FULL
    } else {
        RADIUS_DESKTOP.lg
    };
    let squared = !draft;
    BubbleCorners {
        tl: if squared && from_agent {
            RADIUS_DESKTOP.xs
        } else {
            base
        },
        tr: base,
        br: if squared && !from_agent {
            RADIUS_DESKTOP.xs
        } else {
            base
        },
        bl: base,
    }
}

pub(super) fn row_vertical_padding(chat: bool, pos: StackPos) -> (Pixels, Pixels) {
    let top = if pos.has_prev() {
        px(0.)
    } else if chat {
        px(USER_PAD_TOP)
    } else {
        px(FULL_PAD)
    };
    let bottom = if pos.has_next() {
        px(STACK_GAP)
    } else if chat {
        px(USER_PAD_BOTTOM)
    } else {
        px(FULL_PAD_BOTTOM)
    };
    (top, bottom)
}

pub(super) fn stacked_hover_fill(tinted: bool, theme: &Theme) -> Hsla {
    if tinted {
        theme.accent_off
    } else {
        theme.fill_strong
    }
}

fn ease(progress: f32) -> f32 {
    let [x1, y1, x2, y2] = MOTION.ease;
    CubicBezier::new(x1, y1, x2, y2).at(progress.clamp(0., 1.))
}

fn stackable_user(turn: &UserTurnView, held: bool, leaving: bool) -> Option<i64> {
    if turn.local
        || held
        || leaving
        || turn.block.draft
        || is_compaction_turn(&turn.block)
        || turn.envelope.is_some()
        || !turn.block.agent_messages.is_empty()
        || turn
            .block
            .actor
            .as_ref()
            .is_some_and(|actor| actor.kind != ActorKind::User)
        || user_foot(turn).is_none()
    {
        return None;
    }
    let accepted = match &turn.block.turn {
        Some(record) => {
            !matches!(
                record.state,
                TurnState::Submitted | TurnState::Failed | TurnState::Unknown
            ) && !stopped_before_sending(Some(record))
                && (record.accepted_at.is_some()
                    || turn.block.accepted_at.is_some()
                    || turn.block.started_at.is_some())
        }
        None => turn.block.accepted_at.is_some() || turn.block.started_at.is_some(),
    };
    if !accepted {
        return None;
    }
    sent_at(&turn.block)
}

fn is_empty_bridging_agent(agent: &AgentTurnView) -> bool {
    agent.continues
        && agent.blocks.is_empty()
        && !agent.compact
        && agent.wake.is_none()
        && agent.error.is_none()
        && agent.limit.is_none()
        && agent.request.is_none()
}

fn flush_run(run: &mut Vec<(usize, i64)>, out: &mut [StackMeta]) {
    if run.len() >= 2 {
        let last_sent_at = run.last().map(|&(_, ts)| ts);
        let last_ix = run.len() - 1;
        for (offset, &(turn_ix, _)) in run.iter().enumerate() {
            let pos = if offset == 0 {
                StackPos::First
            } else if offset == last_ix {
                StackPos::Last
            } else {
                StackPos::Middle
            };
            out[turn_ix] = StackMeta { pos, last_sent_at };
        }
    }
    run.clear();
}

pub(super) struct StackState {
    positions: Vec<StackMeta>,
    reveals: Rc<RefCell<Reveals>>,
}

impl Default for StackState {
    fn default() -> Self {
        Self {
            positions: Vec::new(),
            reveals: Rc::new(RefCell::new(Reveals::default())),
        }
    }
}

impl StackState {
    pub(super) fn meta(&self, turn: usize) -> StackMeta {
        self.positions.get(turn).copied().unwrap_or_default()
    }

    pub(super) fn reveals(&self) -> Rc<RefCell<Reveals>> {
        self.reveals.clone()
    }

    pub(super) fn sync(
        &mut self,
        turns: &[Turn],
        turn_starts: &[usize],
        answered_before_row: &HashMap<usize, Vec<String>>,
        is_pending: impl Fn(&str) -> bool,
        has_handoff: impl Fn(&UserTurnView) -> bool,
    ) -> Vec<usize> {
        let mut next = vec![StackMeta::default(); turns.len()];
        let mut run: Vec<(usize, i64)> = Vec::new();
        let row_start = |turn_ix: usize| turn_starts.get(turn_ix).copied().unwrap_or(0);
        for (turn_ix, turn) in turns.iter().enumerate() {
            let start = row_start(turn_ix);
            let end = turn_starts.get(turn_ix + 1).copied().unwrap_or(start);
            if answered_before_row.contains_key(&start) {
                flush_run(&mut run, &mut next);
            }
            match turn {
                Turn::Agent(agent) => {
                    let has_qa = (start..end).any(|row| answered_before_row.contains_key(&row));
                    if has_qa || !is_empty_bridging_agent(agent) {
                        flush_run(&mut run, &mut next);
                    }
                }
                Turn::User(user) => {
                    if has_handoff(user) {
                        flush_run(&mut run, &mut next);
                    }
                    let pending = is_pending(&user.id);
                    match stackable_user(user, pending, false) {
                        Some(ts) => {
                            let linked = run.last().is_some_and(|&(_, prev_ts)| {
                                ts.checked_sub(prev_ts)
                                    .is_some_and(|delta| (0..STACK_WINDOW_MS).contains(&delta))
                            });
                            if !linked {
                                flush_run(&mut run, &mut next);
                            }
                            run.push((turn_ix, ts));
                        }
                        None => flush_run(&mut run, &mut next),
                    }
                }
            }
        }
        flush_run(&mut run, &mut next);

        let mut remeasure = Vec::new();
        for (turn_ix, meta) in next.iter().enumerate() {
            if self.positions.get(turn_ix).copied().unwrap_or_default() != *meta {
                remeasure.push(row_start(turn_ix));
            }
        }
        self.positions = next;

        let mut active_rows = HashMap::new();
        for (turn_ix, turn) in turns.iter().enumerate() {
            if let Turn::User(user) = turn
                && self.meta(turn_ix).pos.has_next()
            {
                active_rows.insert(user.id.as_str(), row_start(turn_ix));
            }
        }
        self.reveals.borrow_mut().remap(&active_rows);
        remeasure
    }
}

#[derive(Clone, Copy, Debug)]
struct RevealEntry {
    row: usize,
    hovered: bool,
    focused: bool,
    from: f32,
    target: f32,
    started: Instant,
    animated: bool,
}

impl RevealEntry {
    fn progress(&self, now: Instant) -> f32 {
        if !self.animated || (self.from - self.target).abs() < f32::EPSILON {
            return self.target;
        }
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        let span = STACK_REVEAL_DURATION.as_secs_f32();
        if elapsed >= span {
            self.target
        } else {
            self.from + (self.target - self.from) * ease(elapsed / span)
        }
    }

    fn is_animating(&self, now: Instant) -> bool {
        self.animated
            && (self.from - self.target).abs() >= f32::EPSILON
            && now.saturating_duration_since(self.started) < STACK_REVEAL_DURATION
    }

    fn active(&self) -> bool {
        self.hovered || self.focused
    }
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    progress: f32,
    active: bool,
    animating: bool,
}

#[derive(Clone, Copy, Debug)]
struct FocusSync {
    changed: bool,
    pin_tail: bool,
    release_tail: bool,
}

#[derive(Default)]
pub(super) struct Reveals {
    entries: HashMap<String, RevealEntry>,
    tail_pin: Option<ListOffset>,
    ticking: bool,
}

impl Reveals {
    fn remap(&mut self, rows: &HashMap<&str, usize>) {
        self.entries.retain(|id, entry| {
            let Some(&row) = rows.get(id.as_str()) else {
                return false;
            };
            entry.row = row;
            true
        });
    }

    fn sample(&self, id: &str, now: Instant) -> Sample {
        self.entries.get(id).map_or(
            Sample {
                progress: 0.,
                active: false,
                animating: false,
            },
            |entry| Sample {
                progress: entry.progress(now),
                active: entry.active(),
                animating: entry.is_animating(now),
            },
        )
    }

    fn has_animating(&self, now: Instant) -> bool {
        self.entries.values().any(|entry| entry.is_animating(now))
    }

    fn pin_tail(&mut self, list: &ListState) {
        if self.tail_pin.is_some()
            || !list.is_following_tail()
            || list.max_offset_for_scrollbar().y <= px(0.)
        {
            return;
        }
        let top = list.logical_scroll_top();
        if top.item_ix < list.item_count() {
            self.tail_pin = Some(top);
            list.set_follow_mode(FollowMode::Normal);
            list.scroll_to(top);
        }
    }

    fn maybe_release_tail_pin(&mut self, list: &ListState) {
        if !self.entries.is_empty() {
            return;
        }
        if let Some(saved_top) = self.tail_pin.take() {
            let current = list.logical_scroll_top();
            list.set_follow_mode(FollowMode::Tail);
            if current.item_ix != saved_top.item_ix
                || current.offset_in_item != saved_top.offset_in_item
            {
                list.scroll_to(current);
            }
        }
    }

    fn update_flag(
        &mut self,
        id: &str,
        row: usize,
        now: Instant,
        animated: bool,
        apply: impl FnOnce(&mut RevealEntry) -> bool,
    ) -> FocusSync {
        let entry = self
            .entries
            .entry(id.to_owned())
            .or_insert_with(|| RevealEntry {
                row,
                hovered: false,
                focused: false,
                from: 0.,
                target: 0.,
                started: now,
                animated,
            });
        entry.row = row;
        let current = entry.progress(now);
        if !apply(entry) {
            let prune = !entry.active() && current == 0.;
            if prune {
                self.entries.remove(id);
            }
            return FocusSync {
                changed: false,
                pin_tail: false,
                release_tail: prune && self.entries.is_empty(),
            };
        }
        let next_target = if entry.active() { 1. } else { 0. };
        if (entry.target - next_target).abs() < f32::EPSILON {
            let prune = !entry.active() && current == 0.;
            if prune {
                self.entries.remove(id);
            }
            return FocusSync {
                changed: false,
                pin_tail: false,
                release_tail: prune && self.entries.is_empty(),
            };
        }
        entry.from = if animated { current } else { next_target };
        entry.target = next_target;
        entry.started = now;
        entry.animated = animated;
        let prune = !entry.active() && !entry.is_animating(now) && entry.progress(now) == 0.;
        if prune {
            self.entries.remove(id);
        }
        FocusSync {
            changed: true,
            pin_tail: next_target > 0.,
            release_tail: prune && self.entries.is_empty(),
        }
    }

    fn apply_list_effect(&mut self, effect: FocusSync, row: usize, list: &ListState) {
        if effect.pin_tail {
            self.pin_tail(list);
        }
        if effect.release_tail {
            self.maybe_release_tail_pin(list);
        }
        if effect.changed && row < list.item_count() {
            list.remeasure_items(row..row + 1);
        }
    }

    fn set_hovered(
        &mut self,
        id: &str,
        hovered: bool,
        row: usize,
        now: Instant,
        animated: bool,
        list: &ListState,
    ) -> bool {
        let effect = self.update_flag(id, row, now, animated, |entry| {
            let changed = entry.hovered != hovered;
            entry.hovered = hovered;
            changed
        });
        self.apply_list_effect(effect, row, list);
        effect.changed
    }

    fn sync_focus(
        &mut self,
        id: &str,
        focused: bool,
        row: usize,
        now: Instant,
        animated: bool,
    ) -> FocusSync {
        self.update_flag(id, row, now, animated, |entry| {
            let changed = entry.focused != focused;
            entry.focused = focused;
            changed
        })
    }

    fn step(&mut self, now: Instant, list: &ListState) -> (bool, bool) {
        let count = list.item_count();
        let mut changed = false;
        let mut more = false;
        let mut settled_closed = Vec::new();
        for (id, entry) in &mut self.entries {
            let animating = entry.is_animating(now);
            let progress = entry.progress(now);
            if animating {
                more = true;
                changed = true;
                if entry.row < count {
                    list.remeasure_items(entry.row..entry.row + 1);
                }
            } else if (entry.from - entry.target).abs() >= f32::EPSILON {
                entry.from = entry.target;
                changed = true;
                if entry.row < count {
                    list.remeasure_items(entry.row..entry.row + 1);
                }
            }
            if !animating && !entry.active() && progress == 0. {
                settled_closed.push(id.clone());
            }
        }
        for id in settled_closed {
            self.entries.remove(&id);
        }
        self.maybe_release_tail_pin(list);
        (more, changed)
    }

    fn ensure_ticking(reveals: Rc<RefCell<Self>>, owner: EntityId, list: ListState, cx: &mut App) {
        {
            let mut state = reveals.borrow_mut();
            if state.ticking {
                return;
            }
            state.ticking = true;
        }
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(STACK_REVEAL_TICK).await;
                let keep_going = cx.update(|cx| {
                    let now = cx.background_executor().now();
                    let (more, changed) = reveals.borrow_mut().step(now, &list);
                    if changed {
                        cx.notify(owner);
                    }
                    if !more {
                        reveals.borrow_mut().ticking = false;
                    }
                    more
                });
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }
}

type BubbleBuilder = Box<dyn FnOnce(bool, bool) -> AnyElement>;
type ActionsBuilder = Box<dyn FnOnce() -> AnyElement>;

#[derive(gpui::IntoElement)]
pub(super) struct StackedEarlier {
    pub(super) id: String,
    pub(super) row: usize,
    pub(super) chat: bool,
    pub(super) reveals: Rc<RefCell<Reveals>>,
    pub(super) list: ListState,
    pub(super) owner: EntityId,
    pub(super) now: Instant,
    pub(super) appear: bool,
    pub(super) build_bubble: BubbleBuilder,
    pub(super) build_actions: Option<ActionsBuilder>,
}

impl gpui::RenderOnce for StackedEarlier {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            row,
            chat,
            reveals,
            list,
            owner,
            now,
            appear,
            build_bubble,
            build_actions,
        } = self;
        let animated = appear && minicode_ui::motion::still(cx).is_none();
        let focus = tab_stop(SharedString::from(format!("stack-focus-{id}")), window, cx);
        let focused = focus.contains_focused(window, cx);
        let focus_ring = focus.is_focus_visible(window);
        let (focus_effect, sample) = {
            let mut state = reveals.borrow_mut();
            let effect = state.sync_focus(&id, focused, row, now, animated);
            let sample = state.sample(&id, now);
            (effect, sample)
        };
        if sample.animating {
            Reveals::ensure_ticking(reveals.clone(), owner, list.clone(), cx);
        }
        if focus_effect.changed || focus_effect.pin_tail || focus_effect.release_tail {
            let reveals = reveals.clone();
            let list = list.clone();
            cx.defer(move |cx| {
                reveals
                    .borrow_mut()
                    .apply_list_effect(focus_effect, row, &list);
                if focus_effect.changed {
                    cx.notify(owner);
                }
            });
        }
        let bubble = build_bubble(sample.active, focus_ring);
        let footer = (sample.progress > 0. || sample.active)
            .then_some(build_actions)
            .flatten()
            .map(|build| {
                div()
                    .w_full()
                    .flex()
                    .when(chat, |slot| slot.justify_end())
                    .h(px(STACK_REVEAL_HEIGHT * sample.progress))
                    .overflow_hidden()
                    .opacity(sample.progress)
                    .child(build())
            });
        let hover_id = format!("stack-hover-{id}");
        div()
            .id(SharedString::from(hover_id.clone()))
            .debug_selector(move || hover_id.clone())
            .relative()
            .flex()
            .flex_col()
            .when(chat, |zone| zone.items_end().max_w(px(super::BUBBLE_MAX)))
            .when(!chat, |zone| zone.w_full().items_start())
            .max_w_full()
            .min_w_0()
            .named(Role::Group, "Message actions")
            .track_div_stop(&focus)
            .capture_any_mouse_down(|_, window, _| {
                window.prevent_default();
            })
            .on_hover(move |hovered, _, cx| {
                let now = cx.background_executor().now();
                let animated = appear && minicode_ui::motion::still(cx).is_none();
                let mut state = reveals.borrow_mut();
                if state.set_hovered(&id, *hovered, row, now, animated, &list) {
                    let animating = state.has_animating(now);
                    drop(state);
                    if animating {
                        Reveals::ensure_ticking(reveals.clone(), owner, list.clone(), cx);
                    }
                    cx.notify(owner);
                }
            })
            .child(bubble)
            .children(footer)
    }
}

pub(super) fn render_note_button(
    selector: String,
    block_id: String,
    words: String,
    saved: bool,
    pending: bool,
    theme: &Theme,
    toggle: NoteAction,
) -> gpui::Stateful<gpui::Div> {
    let group = SharedString::from(selector.clone());
    let hover = theme.fill_hover;
    let label = if saved { REMOVE_NOTE } else { SAVE_NOTE };
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .group(group.clone())
        .p(px(MESSAGE_BUTTON_PAD))
        .rounded(RADIUS_DESKTOP.sm)
        .named(Role::Button, label)
        .tooltip(tooltip(label))
        .hover(move |style| style.bg(hover))
        .when(!pending, |button| {
            button
                .cursor_pointer()
                .reachable(minicode_outline(theme))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    toggle(&block_id, &words, window, cx);
                })
        })
        .child(
            Icon::new(
                if saved {
                    HugeIcon::FileMinusCorner
                } else {
                    HugeIcon::FilePlusCorner
                },
                px(MESSAGE_ICON),
                theme.text_faint,
            )
            .group_hover_color(group, theme.text_secondary),
        )
}

pub(super) struct UserActionsSpec {
    pub(super) id: String,
    pub(super) theme: Theme,
    pub(super) left: bool,
    pub(super) earlier: bool,
    pub(super) has_more: bool,
    pub(super) expanded: bool,
    pub(super) toggle_row: ToggleRowAction,
    pub(super) copy_words: Option<String>,
    pub(super) attachments: Vec<Attachment>,
    pub(super) copied: bool,
    pub(super) copy_turn: CopyTurnAction,
    pub(super) editable: bool,
    pub(super) editing: bool,
    pub(super) edit_action: EditLastTurnAction,
    pub(super) note_toggle: Option<NoteAction>,
    pub(super) note_block_id: String,
    pub(super) note_saved: bool,
    pub(super) note_pending: bool,
    pub(super) note_text: String,
    pub(super) time_parts: Option<(String, String)>,
}

impl UserActionsSpec {
    pub(super) fn into_builder(self) -> ActionsBuilder {
        Box::new(move || self.build())
    }

    pub(super) fn build(self) -> AnyElement {
        let Self {
            id,
            theme,
            left,
            earlier,
            has_more,
            expanded,
            toggle_row,
            copy_words,
            attachments,
            copied,
            copy_turn,
            editable,
            editing,
            edit_action,
            note_toggle,
            note_block_id,
            note_saved,
            note_pending,
            note_text,
            time_parts,
        } = self;
        let more = has_more.then(|| {
            let row = id.clone();
            let selector = format!("{id}-more");
            let hover = theme.fill_hover;
            let strong = theme.text;
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .p(px(MESSAGE_BUTTON_PAD))
                .rounded(RADIUS_DESKTOP.sm)
                .text_step(MORE_TEXT)
                .line_height(px(MESSAGE_ICON))
                .text_color(theme.text_faint)
                .hover(move |style| style.bg(hover).text_color(strong))
                .named(Role::Button, if expanded { SHOW_LESS } else { SHOW_MORE })
                .aria_expanded(expanded)
                .cursor_pointer()
                .reachable(minicode_outline(&theme))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    toggle_row(&row, !expanded, window, cx);
                })
                .child(if expanded { SHOW_LESS } else { SHOW_MORE })
        });
        let copy = copy_words.map(|words| {
            let row = id.clone();
            let selector = format!("{id}-copy");
            let group = SharedString::from(selector.clone());
            let hover = theme.fill_hover;
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .group(group.clone())
                .p(px(MESSAGE_BUTTON_PAD))
                .rounded(RADIUS_DESKTOP.sm)
                .hover(move |style| style.bg(hover))
                .tooltip(tooltip(if copied { "Copied" } else { "Copy message" }))
                .named(Role::Button, if copied { "Copied" } else { "Copy message" })
                .cursor_pointer()
                .reachable(minicode_outline(&theme))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    copy_turn(&row, &words, &attachments, window, cx);
                })
                .child(
                    Icon::new(
                        if copied {
                            HugeIcon::Check
                        } else {
                            HugeIcon::Copy
                        },
                        px(MESSAGE_ICON),
                        theme.text_faint,
                    )
                    .group_hover_color(group, theme.text_secondary),
                )
        });
        let edit = editable.then(|| {
            let selector = format!("{id}-edit");
            let group = SharedString::from(selector.clone());
            let hover = theme.fill_hover;
            let (ink, hover_ink) = if editing {
                (theme.accent, theme.accent)
            } else {
                (theme.text_faint, theme.text_secondary)
            };
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .group(group.clone())
                .p(px(MESSAGE_BUTTON_PAD))
                .rounded(RADIUS_DESKTOP.sm)
                .when(editing, |button| {
                    button.bg(theme.accent.opacity(EDIT_BUTTON_ALPHA))
                })
                .when(!editing, |button| {
                    button.hover(move |style| style.bg(hover))
                })
                .tooltip(tooltip(if editing { CANCEL_EDIT } else { EDIT_LAST_TURN }))
                .named(
                    Role::Button,
                    if editing { CANCEL_EDIT } else { EDIT_LAST_TURN },
                )
                .aria_toggled(if editing {
                    gpui::accesskit::Toggled::True
                } else {
                    gpui::accesskit::Toggled::False
                })
                .cursor_pointer()
                .reachable(minicode_outline(&theme))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    edit_action(window, cx);
                })
                .child(
                    Icon::new(HugeIcon::Pencil, px(MESSAGE_ICON), ink)
                        .group_hover_color(group, hover_ink),
                )
        });
        let note = note_toggle.map(|toggle| {
            render_note_button(
                format!("{id}-note"),
                note_block_id,
                note_text,
                note_saved,
                note_pending,
                &theme,
                toggle,
            )
        });
        let time = time_parts.map(|(shown, full)| {
            let selector = format!("{id}-time");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tooltip(tooltip(full))
                .ml(px(MESSAGE_TIME_GAP))
                .whitespace_nowrap()
                .text_step(MESSAGE_TIME_TEXT)
                .text_color(theme.text_faint)
                .child(shown)
        });
        let row_selector = format!("{id}-actions");
        let (more_first, more_last) = if left { (None, more) } else { (more, None) };
        let ends_with_more = more_first.is_some() || more_last.is_some();
        div()
            .debug_selector(move || row_selector.clone())
            .when(!earlier, |row| {
                row.absolute()
                    .top_full()
                    .when(left, |row| row.left_0())
                    .when(!left, |row| row.right_0())
            })
            .flex()
            .when(ends_with_more && !earlier, |row| {
                row.min_w(gpui::relative(1.))
            })
            .when(ends_with_more && earlier, |row| row.w_full())
            .items_center()
            .justify_between()
            .whitespace_nowrap()
            .gap(px(MESSAGE_ACTIONS_GAP))
            .px(px(MESSAGE_ACTIONS_PAD_X))
            .pt(px(MESSAGE_ACTIONS_PAD_TOP))
            .children(more_first)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(MESSAGE_ACTIONS_GAP))
                    .children(copy)
                    .children(edit)
                    .children(note)
                    .children(time),
            )
            .children(more_last)
            .into_any_element()
    }
}

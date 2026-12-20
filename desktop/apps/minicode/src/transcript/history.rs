use std::ops::RangeInclusive;

use gpui::FollowMode;
use minicode_app_client::rules::turn_items::build_activity_phases;
use minicode_ui::focus::ButtonFocus;
use minicode_ui::{Orb, OrbState, orb_family};

use super::*;
use crate::activity::{Found, shimmer};

pub const CLOSE_HISTORY: &str = "Close turn history";
pub const HISTORY_TITLE: &str = "turn-history-title";
pub const HISTORY_NAME: &str = "Work log";
const TITLE_ORB: f32 = 18.;
const TITLE_GAP: f32 = 8.;
const BODY_PAD_TOP: f32 = 8.;
const BODY_PAD_BOTTOM: f32 = 28.;

pub type OpenHistoryAction = Rc<dyn Fn(&str, ButtonFocus, &mut Window, &mut App)>;

struct Opened {
    turn: String,
    opener: Option<ButtonFocus>,
}

#[derive(Default)]
struct Revealed {
    found: Option<Found>,
    scroll: bool,
    phase: Option<(String, Option<bool>)>,
    row: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct HistoryItem {
    turn: usize,
    item: usize,
}

pub(super) struct History {
    open: Option<Opened>,
    feed: Feed<String>,
    items: Vec<HistoryItem>,
    revealed: Revealed,
}

impl Default for History {
    fn default() -> Self {
        Self {
            open: None,
            feed: Feed::new(OVERDRAW),
            items: Vec::new(),
            revealed: Revealed::default(),
        }
    }
}

#[derive(IntoElement)]
struct LiveTitle {
    turn_id: String,
    session: String,
    state: OrbState,
    status: WorkStatus,
    theme: Theme,
}

impl RenderOnce for LiveTitle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (state, status) = minicode_ui::orb::hold::status(
            format!("history-held-{}", self.turn_id),
            self.state,
            (self.state, self.status),
            window,
            cx,
        );
        let orb = Orb::new(SharedString::from(format!("history-orb-{}", self.turn_id)))
            .state(state)
            .size(px(TITLE_ORB))
            .family(orb_family(cx))
            .in_step_with(&self.session);
        let word = if status.wave {
            shimmer(
                format!("history-word-{}", self.turn_id),
                status.label.clone(),
                &self.theme,
            )
            .into_any_element()
        } else {
            div()
                .min_w_0()
                .truncate()
                .child(status.label.clone())
                .into_any_element()
        };
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(TITLE_GAP))
            .child(div().flex_none().size(px(TITLE_ORB)).child(orb))
            .child(word)
    }
}

impl Transcript {
    pub fn set_open_history(&mut self, action: OpenHistoryAction) {
        self.open_history = Some(action);
    }

    pub fn history_turn(&self) -> Option<&str> {
        self.history.open.as_ref().map(|open| open.turn.as_str())
    }

    pub fn history_feed(&self) -> &Feed<String> {
        &self.history.feed
    }

    pub fn toggle_history(&mut self, turn_id: &str, opener: ButtonFocus) -> bool {
        if self.history_is_open(turn_id) {
            self.close_history();
            return false;
        }
        self.open_history_of(turn_id, Some(opener));
        true
    }

    fn open_history_of(&mut self, turn_id: &str, opener: Option<ButtonFocus>) {
        self.end_reveal();
        self.history = History {
            open: Some(Opened {
                turn: turn_id.to_owned(),
                opener,
            }),
            ..History::default()
        };
        if !self.running_turns.contains(turn_id) {
            self.history
                .feed
                .state()
                .set_follow_mode(FollowMode::Normal);
        }
        self.sync_history();
    }

    pub fn find_in_history(&mut self, block_id: &str) -> Option<usize> {
        self.end_reveal();
        let item = self.hidden_item(block_id)?;
        if !self.history.items.contains(&item) || self.history.open.is_none() {
            let last = *self.history_segments(item.turn).end();
            let turn_id = self.turns()[last].id().to_owned();
            self.open_history_of(&turn_id, None);
        }
        self.reveal(block_id, item);
        self.history.items.iter().position(|entry| *entry == item)
    }

    fn reveal(&mut self, block_id: &str, item: HistoryItem) {
        let Some(Turn::Agent(turn)) = self.turns().get(item.turn) else {
            return;
        };
        let drawn = self.drawn_of(turn);
        let phase = match drawn.items.get(item.item) {
            Some(TurnItem::Activity(blocks)) => build_activity_phases(blocks)
                .into_iter()
                .find(|phase| {
                    phase
                        .headline
                        .iter()
                        .chain(&phase.steps)
                        .any(|block| block.id() == block_id)
                })
                .map(|phase| phase.id),
            _ => None,
        };
        let phase = phase.map(|phase| {
            let before = self.phase_open.insert(phase.clone(), true);
            (phase, before)
        });
        let row = self
            .expanded
            .insert(block_id.to_owned())
            .then(|| block_id.to_owned());
        self.history.revealed = Revealed {
            found: Some(Found {
                block: block_id.to_owned(),
                top: Rc::default(),
            }),
            scroll: true,
            phase,
            row,
        };
        self.sync_opened_documents();
    }

    fn end_reveal(&mut self) {
        let Revealed {
            found, phase, row, ..
        } = std::mem::take(&mut self.history.revealed);
        if found.is_none() {
            return;
        }
        if let Some((phase, before)) = phase {
            match before {
                Some(open) => self.phase_open.insert(phase, open),
                None => self.phase_open.remove(&phase),
            };
        }
        if let Some(row) = row {
            self.expanded.remove(&row);
        }
        self.sync_opened_documents();
    }

    pub(super) fn keep_phase_choice(&mut self, phase_id: &str) {
        let revealed = &mut self.history.revealed;
        if revealed
            .phase
            .as_ref()
            .is_some_and(|(id, _)| id == phase_id)
        {
            revealed.phase = None;
        }
    }

    pub(super) fn keep_row_choice(&mut self, block_id: &str) {
        let revealed = &mut self.history.revealed;
        if revealed.row.as_deref() == Some(block_id) {
            revealed.row = None;
        }
    }

    pub(super) fn history_found(&self) -> Option<&Found> {
        self.history.revealed.found.as_ref()
    }

    pub fn take_found_scroll(&mut self) -> Option<Rc<Cell<Option<Pixels>>>> {
        let revealed = &mut self.history.revealed;
        let found = revealed.found.as_ref().filter(|_| revealed.scroll)?;
        revealed.scroll = false;
        Some(found.top.clone())
    }

    fn hidden_item(&self, block_id: &str) -> Option<HistoryItem> {
        self.turns().iter().enumerate().find_map(|(index, turn)| {
            let Turn::Agent(agent) = turn else {
                return None;
            };
            let drawn = self.drawn_of(agent);
            let at = drawn
                .items
                .iter()
                .position(|item| super::feed_rows::item_block_ids(item).any(|id| id == block_id))?;
            let folded = super::simple::pick(agent, &drawn.items)
                .images()
                .folds(at, &drawn.items[at]);
            (!folded && !self.feed_items(agent).contains(&at)).then_some(HistoryItem {
                turn: index,
                item: at,
            })
        })
    }

    pub fn history_opener(&self) -> Option<ButtonFocus> {
        self.history.open.as_ref()?.opener.clone()
    }

    pub fn close_history(&mut self) -> bool {
        self.end_reveal();
        self.history.open.take().is_some()
    }

    pub fn history_index(&self) -> Option<usize> {
        Some(*self.open_history_segments()?.end())
    }

    pub fn history_row_turn(&self, row: usize) -> Option<usize> {
        self.history.items.get(row).map(|item| item.turn)
    }

    fn open_history_segments(&self) -> Option<RangeInclusive<usize>> {
        let id = self.history_turn()?;
        let index = self
            .turns()
            .iter()
            .position(|view| matches!(view, Turn::Agent(agent) if agent.id == id))?;
        Some(self.history_segments(index))
    }

    pub(super) fn history_is_open(&self, turn_id: &str) -> bool {
        self.open_history_segments()
            .is_some_and(|mut segments| segments.any(|at| self.turns()[at].id() == turn_id))
    }

    fn history_segments(&self, index: usize) -> RangeInclusive<usize> {
        let turns = self.turns();
        let first = turns[..=index]
            .iter()
            .rposition(|turn| matches!(turn, Turn::Agent(agent) if !agent.continuation))
            .unwrap_or(index);
        let last = turns[index..]
            .iter()
            .position(|turn| matches!(turn, Turn::Agent(agent) if !agent.continues))
            .map_or(index, |offset| index + offset);
        first..=last
    }

    pub(super) fn has_history(&self, turn: &AgentTurnView) -> bool {
        if !self.drawn_of(turn).items.is_empty() {
            return true;
        }
        turn.continuation
            && self
                .turns()
                .iter()
                .position(|view| view.id() == turn.id)
                .is_some_and(|index| {
                    self.history_segments(index).any(|at| {
                        matches!(&self.turns()[at], Turn::Agent(agent) if !self.drawn_of(agent).items.is_empty())
                    })
                })
    }

    pub fn sync_history(&mut self) -> bool {
        let Some(segments) = self.open_history_segments() else {
            return false;
        };
        let mut items = Vec::new();
        let mut rows = Vec::new();
        for at in segments {
            let view = &self.turns()[at];
            let Turn::Agent(turn) = view else {
                continue;
            };
            let signature = identity(view);
            for item in 0..self.drawn_of(turn).items.len() {
                items.push(HistoryItem { turn: at, item });
                rows.push(Row {
                    key: format!("{}#{item}", turn.id),
                    signature,
                });
            }
        }
        self.history.items = items;
        self.history.feed.sync(rows);
        true
    }

    pub fn history_title(
        &self,
        ticked: Option<&Ticked<WorkStatus>>,
        theme: &Theme,
        now: Instant,
        reconnecting: bool,
    ) -> AnyElement {
        let Some(Turn::Agent(turn)) = self.history_index().map(|at| &self.turns()[at]) else {
            return div().into_any_element();
        };
        let title = match ticked.filter(|_| turn.state == TurnViewState::Running) {
            Some(ticked) => {
                let status = simple::simple_ticked(ticked).current;
                let head = self.head_of(turn, &ticked.current, false, now);
                let signals = simple::Signals {
                    reconnecting,
                    limited: self.limited,
                };
                LiveTitle {
                    turn_id: self.history_turn().unwrap_or(&turn.id).to_owned(),
                    session: self.session_id.clone(),
                    state: simple::feed_orb(head.state, &ticked.current, turn, signals),
                    status,
                    theme: *theme,
                }
                .into_any_element()
            }
            None => div()
                .min_w_0()
                .truncate()
                .text_color(theme.text_tertiary)
                .children(format_elapsed(
                    turn.duration_ms.and_then(|ms| i64::try_from(ms).ok()),
                ))
                .into_any_element(),
        };
        div()
            .debug_selector(|| HISTORY_TITLE.to_owned())
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(TITLE_GAP))
            .child(div().flex_none().child(HISTORY_NAME))
            .child(title)
            .into_any_element()
    }

    pub fn render_history_row(&self, row: usize, paint: &Paint) -> AnyElement {
        let Some(&HistoryItem { turn: index, item }) = self.history.items.get(row) else {
            return div().into_any_element();
        };
        let Some(Turn::Agent(turn)) = self.turns().get(index) else {
            return div().into_any_element();
        };
        let last = index + 1 == self.turns().len();
        let paint = Paint {
            history: true,
            anchor: None,
            rise: None,
            ticked: None,
            ..*paint
        };
        div()
            .w_full()
            .min_w_0()
            .text_step(TRANSCRIPT_TEXT)
            .line_height(px(TRANSCRIPT_LINE))
            .when(row == 0, |item| item.pt(px(BODY_PAD_TOP)))
            .when(row + 1 == self.history.items.len(), |item| {
                item.pb(px(BODY_PAD_BOTTOM))
            })
            .child(self.agent_turn(
                turn,
                (last, false),
                &paint,
                std::iter::empty::<AnyElement>(),
                std::iter::empty::<AnyElement>(),
                (Part::Item(item), None),
            ))
            .into_any_element()
    }
}

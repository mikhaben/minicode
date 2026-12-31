use std::ops::Range;

use super::*;

const FIT_SLACK: Pixels = px(1.);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowAnchor {
    Block(String),
    TurnTail {
        turn_id: String,
        block_id: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Whole,
    Item(usize),
    Tail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FeedRow {
    pub(super) turn: usize,
    pub(super) part: Part,
}

#[derive(Default)]
pub(super) struct TailFit {
    turn: String,
    split: bool,
}

pub(super) fn item_block_ids(item: &TurnItem) -> impl Iterator<Item = &str> {
    let blocks = match item {
        TurnItem::Block(block) => std::slice::from_ref(block),
        TurnItem::Activity(blocks) | TurnItem::Subagents(blocks) => blocks.as_slice(),
    };
    blocks.iter().map(|block| block.id())
}

impl Transcript {
    pub(super) fn row_start(&self, turn: usize) -> usize {
        self.turn_starts
            .get(turn)
            .copied()
            .unwrap_or(self.row_parts.len())
    }

    pub(super) fn feed_items(&self, agent: &AgentTurnView) -> Vec<usize> {
        let drawn = self.drawn_of(agent);
        let pick = simple::pick(agent, &drawn.items);
        (0..drawn.items.len())
            .filter(|at| pick.shows(*at, &drawn.items[*at]))
            .collect()
    }

    pub(super) fn turn_rows(&self, turn: &Turn) -> Vec<Row<String>> {
        let signature = identity(turn);
        match turn {
            Turn::User(_) => vec![Row {
                key: turn.id().to_owned(),
                signature,
            }],
            Turn::Agent(agent) => self
                .feed_items(agent)
                .into_iter()
                .map(|at| format!("{}#{at}", agent.id))
                .chain(std::iter::once(format!("{}#tail", agent.id)))
                .map(|key| Row { key, signature })
                .collect(),
        }
    }

    pub(super) fn index_rows(&mut self, turns: &[Turn]) {
        let mut starts = Vec::with_capacity(turns.len() + 1);
        let mut parts = Vec::with_capacity(self.feed.rows().len());
        self.agent_deliveries.clear_blocks();
        self.sticky_delivery_rows.clear();
        let mut owning_turn_terminal = !self.session_busy;
        let mut next_uncertain = HashSet::new();
        let mut user_rows: HashMap<String, usize> = HashMap::new();
        for (turn, view) in turns.iter().enumerate() {
            starts.push(parts.len());
            match view {
                Turn::User(user) => {
                    let row = parts.len();
                    let block = &user.block;
                    if let Some(record) = &block.turn {
                        owning_turn_terminal = !matches!(
                            record.state,
                            minicode_connection::minicode_protocol::sessions::TurnState::Submitted
                                | minicode_connection::minicode_protocol::sessions::TurnState::Running
                        );
                    } else if block.started_at.is_some() {
                        owning_turn_terminal = !self.session_busy;
                    }
                    if !block.agent_messages.is_empty()
                        && incoming::block_is_uncertain(block, owning_turn_terminal)
                    {
                        next_uncertain.insert(block.id.clone());
                    }
                    user_rows.insert(block.id.clone(), row);
                    self.agent_deliveries.add_block(block);
                    for message in &block.agent_messages {
                        if let Some(note_id) = sticky_note_delivery_id(message) {
                            self.sticky_delivery_rows.insert(note_id.to_owned(), row);
                        }
                    }
                    parts.push(FeedRow {
                        turn,
                        part: Part::Whole,
                    });
                }
                Turn::Agent(agent) => {
                    parts.extend(self.feed_items(agent).into_iter().map(|at| FeedRow {
                        turn,
                        part: Part::Item(at),
                    }));
                    parts.push(FeedRow {
                        turn,
                        part: Part::Tail,
                    });
                }
            }
        }
        starts.push(parts.len());
        self.turn_starts = starts;
        self.row_parts = parts;
        let next = self.answered_note_rows(turns);
        let mut affected = HashSet::new();
        for block_id in self.agent_deliveries.replace_uncertain(next_uncertain) {
            if let Some(&row) = user_rows.get(&block_id) {
                affected.insert(row);
            }
        }
        if self.answered_before_row != next {
            affected.extend(self.qa_affected_rows());
            self.answered_before_row = next;
            affected.extend(self.qa_affected_rows());
        }
        affected.extend(self.sync_stack(turns));
        affected.extend(self.sync_talk_runs(turns));
        for row in affected
            .into_iter()
            .filter(|&row| row < self.row_parts.len())
        {
            self.feed.state().remeasure_items(row..row + 1);
        }
    }

    pub(super) fn sync_stack(&mut self, turns: &[Turn]) -> Vec<usize> {
        let pending = &self.pending;
        self.stack.sync(
            turns,
            &self.turn_starts,
            &self.answered_before_row,
            |id| pending.is_pending(id),
            |user| pending.has_handoff(user),
        )
    }

    pub(super) fn answered_note_rows(&self, turns: &[Turn]) -> HashMap<usize, Vec<String>> {
        let mut answers: HashMap<_, Vec<_>> = HashMap::new();
        if self.answered_notes.is_empty() || turns.is_empty() {
            return answers;
        }
        let earliest_ts = turns.iter().find_map(|turn| match turn {
            Turn::User(user) => minicode_app_client::rules::session_turns::sent_at(&user.block),
            Turn::Agent(agent) => agent.started_at,
        });
        let timed_rows: Vec<_> = self
            .row_parts
            .iter()
            .enumerate()
            .filter_map(|(row, part)| {
                let at = match (&turns[part.turn], part.part) {
                    (Turn::User(user), Part::Whole) => {
                        minicode_app_client::rules::session_turns::sent_at(&user.block)?
                    }
                    (Turn::Agent(agent), Part::Item(item)) => {
                        let drawn = self.drawn_of(agent);
                        let TurnItem::Block(block) = &drawn.items[item] else {
                            return None;
                        };
                        let Block::System(system) = block.as_ref() else {
                            return None;
                        };
                        system.question_answer.as_ref()?.answered_at
                    }
                    _ => return None,
                };
                Some((row, at))
            })
            .collect();
        let after_last = self.row_parts.len();
        for note_id in &self.answered_note_order {
            let (_, resolved_at) = &self.answered_notes[note_id];
            let row = if let Some(at) = *resolved_at {
                if self.has_older_history && earliest_ts.is_some_and(|first| at < first) {
                    continue;
                }
                timed_rows
                    .iter()
                    .find(|(row, ts)| {
                        *ts > at
                            || (*ts == at && self.sticky_delivery_rows.get(note_id) == Some(row))
                    })
                    .map_or(after_last, |&(row, _)| row)
            } else {
                let delivery = format!("{}{note_id}", answered_question::STICKY_DELIVERY_PREFIX);
                if self.has_older_history || self.agent_deliveries.knows(&delivery) {
                    continue;
                }
                after_last
            };
            answers.entry(row).or_default().push(note_id.clone());
        }
        answers
    }

    pub(super) fn index_blocks(&mut self, turns: &[Turn], range: Range<usize>) {
        for index in range {
            let first = self.row_start(index);
            match &turns[index] {
                Turn::User(user) => {
                    self.block_rows.insert(user.block.id.clone(), first);
                }
                Turn::Agent(agent) => {
                    for block in &agent.blocks {
                        self.block_rows.insert(block.id().to_owned(), first);
                    }
                    let drawn = self.drawn_of(agent);
                    let shown = self.feed_items(agent);
                    let folded = simple::pick(agent, &drawn.items);
                    let tail = first + shown.len();
                    for (at, item) in drawn.items.iter().enumerate() {
                        let row = match shown.binary_search(&at) {
                            Ok(offset) => first + offset,
                            Err(offset) if offset > 0 && folded.images().folds(at, item) => {
                                first + offset - 1
                            }
                            Err(_) => tail,
                        };
                        for id in item_block_ids(item) {
                            self.block_rows.insert(id.to_owned(), row);
                        }
                    }
                }
            }
        }
    }

    fn tail_turn(&self) -> usize {
        let turns = self.turns();
        turns
            .iter()
            .rposition(|turn| matches!(turn, Turn::Agent(_)))
            .unwrap_or(turns.len().saturating_sub(1))
    }

    pub fn tail_row(&self) -> usize {
        self.row_start(self.tail_turn() + 1).saturating_sub(1)
    }

    pub fn turn_of_row(&self, row: usize) -> Option<usize> {
        self.row_parts.get(row).map(|row| row.turn)
    }

    pub fn row_anchor(&self, row: usize) -> Option<RowAnchor> {
        let FeedRow { turn, part } = self.row_parts.get(row).copied()?;
        match self.turns().get(turn)? {
            Turn::User(user) => Some(RowAnchor::Block(user.block.id.clone())),
            Turn::Agent(agent) => {
                if matches!(part, Part::Tail) {
                    return Some(RowAnchor::TurnTail {
                        turn_id: agent.id.clone(),
                        block_id: agent.blocks.last().map(|block| block.id().to_owned()),
                    });
                }
                if let Part::Item(at) = part {
                    let drawn = self.drawn_of(agent);
                    if let Some(item) = drawn.items.get(at)
                        && let Some(id) = item_block_ids(item).next()
                    {
                        return Some(RowAnchor::Block(id.to_owned()));
                    }
                }
                agent
                    .blocks
                    .last()
                    .map(|block| RowAnchor::Block(block.id().to_owned()))
                    .or_else(|| {
                        agent
                            .user
                            .as_ref()
                            .map(|user| RowAnchor::Block(user.id.clone()))
                    })
            }
        }
    }

    pub fn resolve_row_anchor(&self, anchor: &RowAnchor) -> Option<usize> {
        match anchor {
            RowAnchor::Block(block_id) => self.row_of_block(block_id),
            RowAnchor::TurnTail { turn_id, block_id } => {
                let turn = self
                    .turns()
                    .iter()
                    .position(|turn| turn.id() == turn_id.as_str())
                    .or_else(|| {
                        let row = self.row_of_block(block_id.as_deref()?)?;
                        let turn = self.turn_of_row(row)?;
                        matches!(self.turns().get(turn), Some(Turn::Agent(_))).then_some(turn)
                    })?;
                self.row_start(turn + 1).checked_sub(1)
            }
        }
    }

    fn incoming_before_unanswered_continuation(&self) -> Option<(usize, &UserTurnView)> {
        let turns = self.turns();
        let index = turns.len().checked_sub(2)?;
        match (&turns[index], &turns[index + 1]) {
            (Turn::User(user), Turn::Agent(reply))
                if reply.continuation
                    && reply.blocks.is_empty()
                    && self.draws_talks(&user.block) != Some(false)
                    && user.block.agent_messages.iter().any(|message| {
                        is_incoming_message(message) || sticky_note_delivery_id(message).is_some()
                    }) =>
            {
                Some((index, user))
            }
            _ => None,
        }
    }

    pub fn anchor_floor(&self) -> Option<Pixels> {
        let turns = self.turns();
        let index = turns.len().checked_sub(1)?;
        let prompt = match &turns[index] {
            Turn::User(user) => &user.block,
            Turn::Agent(agent) => agent.user.as_ref()?,
        };
        if is_compaction_turn(prompt) {
            return None;
        }
        let start = if prompt.agent_messages.iter().any(|message| {
            is_incoming_message(message) || sticky_note_delivery_id(message).is_some()
        }) {
            turns.iter().rposition(|turn| matches!(turn, Turn::User(user) if crate::prompt_history::is_prompt(&user.block)))?
        } else {
            turns
                .iter()
                .rposition(|turn| matches!(turn, Turn::User(user) if user.block.id == prompt.id))?
        };
        let rows = self.feed.rows();
        let (first, last) = (self.row_start(start), self.row_start(index));
        let kept: HashSet<&str> = rows[first..].iter().map(|row| row.key.as_str()).collect();
        let mut bounds = self.row_bounds.borrow_mut();
        bounds.retain(|key, _| kept.contains(key.as_str()));
        let height = |rows: &[Row<String>]| {
            rows.iter().try_fold(Pixels::ZERO, |sum, row| {
                bounds.get(&row.key).map(|row| sum + row.size.height)
            })
        };
        let above = height(&rows[first..last])?;
        let floor = (self.feed.state().viewport_bounds().size.height - above).max(Pixels::ZERO);
        let mut fit = self.tail_fit.borrow_mut();
        if fit.turn != turns[index].id() {
            *fit = TailFit {
                turn: turns[index].id().to_owned(),
                split: false,
            };
            self.tail_natural.set(None);
        }
        let splits = rows.len() - last > 1
            && if fit.split {
                height(&rows[last..]).is_none_or(|height| height >= floor - FIT_SLACK)
            } else {
                self.tail_natural
                    .get()
                    .is_some_and(|height| height >= floor)
            };
        if splits != fit.split {
            fit.split = splits;
            self.tail_natural.set(None);
            self.feed.state().remeasure_items(last..rows.len());
        }
        (!splits).then_some(floor)
    }

    pub fn render_row(&self, row: usize, paint: &Paint, tail: TurnTail) -> AnyElement {
        let TurnTail {
            accessory,
            pending,
            footer,
            approvals,
        } = tail;
        let approvals = (!approvals.is_empty()).then(|| {
            div()
                .debug_selector(|| "open-approvals".to_owned())
                .flex()
                .flex_col()
                .gap(px(APPROVALS_GAP))
                .px(px(APPROVALS_PAD_X))
                .pt(px(APPROVALS_PAD_TOP))
                .children(approvals)
        });
        let Some(FeedRow { turn: index, part }) = self.row_parts.get(row).copied() else {
            return div()
                .w_full()
                .child(
                    div()
                        .mx_auto()
                        .w_full()
                        .max_w(px(CONTENT_MAX))
                        .pb(px(CONTENT_PAD_BOTTOM))
                        .children(pending)
                        .children(footer)
                        .children(approvals),
                )
                .into_any_element();
        };
        let turns = self.turns();
        let last = index + 1 == turns.len();
        let final_row = row + 1 == self.row_parts.len();
        let whole = last && paint.anchor.is_some();
        let hidden = whole && matches!(part, Part::Item(_));
        let part = match part {
            Part::Tail if whole => Part::Whole,
            part => part,
        };
        let closes = !matches!(part, Part::Item(_));
        let incoming = self.incoming_before_unanswered_continuation();
        let displayed_in_tail = incoming.is_some_and(|(at, _)| at == index);
        let pad_bottom = closes
            && !displayed_in_tail
            && match &turns[index] {
                Turn::User(user) => self.draws_talks(&user.block).unwrap_or_else(|| {
                    user_foot(user).is_some() && !self.stack.meta(index).pos.has_next()
                }),
                Turn::Agent(agent) => !agent.continues,
            };
        let floor = paint.anchor.filter(|_| final_row);
        let measured = self.feed.rows().get(row).map(|row| {
            let (rows, key) = (self.row_bounds.clone(), row.key.clone());
            move |bounds: Vec<Bounds<Pixels>>, _: &mut Window, _: &mut App| {
                if let Some(row) = bounds.first() {
                    rows.borrow_mut().insert(key.clone(), *row);
                }
            }
        });
        let natural = floor.map(|_| {
            let natural = self.tail_natural.clone();
            move |bounds: Vec<Bounds<Pixels>>, _: &mut Window, _: &mut App| {
                if let (Some(first), Some(last)) = (bounds.first(), bounds.last()) {
                    natural.set(Some(last.bottom() - first.top() + px(CONTENT_PAD_BOTTOM)));
                }
            }
        });
        let sending = (closes && self.sends_last(index)).then(|| {
            let id = turns[index].id();
            simple::sending_line(
                id,
                self.head_tracks(),
                paint.theme,
                self.line_agents(id, paint.theme, paint.actions),
            )
        });
        let mut before_status = Vec::new();
        if final_row {
            if let Some((at, user)) = incoming {
                before_status.extend(self.sticky_answers_before(self.row_start(at), paint));
                before_status.push(self.user_turn(
                    at,
                    user,
                    stack::StackMeta::default(),
                    None,
                    paint,
                ));
            }
            before_status.extend(self.sticky_answers_before(self.row_parts.len(), paint));
        }
        before_status.extend(pending);
        let content = match turns.get(index) {
            _ if hidden || displayed_in_tail => div().into_any_element(),
            Some(Turn::User(turn))
                if accessory.is_none()
                    && before_status.is_empty()
                    && sending.is_none()
                    && !self.answered_before_row.contains_key(&row) =>
            {
                self.user_turn(index, turn, self.stack.meta(index), Some(row), paint)
            }
            Some(Turn::User(turn)) => div()
                .flex()
                .flex_col()
                .min_w_0()
                .children(self.sticky_answers_before(row, paint))
                .child(self.user_turn(index, turn, self.stack.meta(index), Some(row), paint))
                .children(accessory)
                .children(before_status)
                .children(sending)
                .into_any_element(),
            Some(Turn::Agent(turn)) => self.agent_turn(
                turn,
                (last, index == self.tail_turn()),
                paint,
                accessory,
                before_status,
                (part, Some(if whole { self.row_start(index) } else { row })),
            ),
            None => div().into_any_element(),
        };
        let leaving = turns
            .get(index)
            .and_then(|turn| self.leaving_frame(turn.id(), paint.now));
        let content = match leaving.or_else(|| self.rising(index, paint)) {
            Some((lift, opacity)) => div()
                .relative()
                .top(lift)
                .opacity(opacity)
                .child(content)
                .into_any_element(),
            None => content,
        };
        div()
            .w_full()
            .when_some(measured, |row, measured| {
                row.on_children_prepainted(measured)
            })
            .child(
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(CONTENT_MAX))
                    .min_w_0()
                    .text_step(TRANSCRIPT_TEXT)
                    .line_height(px(TRANSCRIPT_LINE))
                    .when_some(floor, |row, floor| row.min_h(floor))
                    .when_some(natural, |row, natural| row.on_children_prepainted(natural))
                    .when(pad_bottom, |row| row.pb(px(ROW_PAD_BOTTOM)))
                    .when(final_row, |row| row.pb(px(CONTENT_PAD_BOTTOM)))
                    .child(content)
                    .children(footer)
                    .children(approvals),
            )
            .into_any_element()
    }
}

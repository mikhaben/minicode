use super::*;

impl Conversation {
    fn reading(&self) -> bool {
        !self.feed.is_following() && !self.pinned
    }

    pub(super) fn read_place(&mut self, cx: &mut Context<Conversation>) {
        let live = self.live.read(cx);
        let showing = live.home.is_some();
        let on = showing && matches!(live.status, Status::Open { .. });
        let seen = live
            .seen_at
            .or(live.home.as_ref().and_then(|home| home.seen_at));
        let placing = showing.then_some(on);
        if placing != self.placed_for {
            self.placed_for = placing;
            if showing && !self.reading() && self.jump.is_none() && self.found.is_none() {
                self.place(seen);
            }
        }
        if on && !self.on && !self.placed_unread {
            self.mark(cx);
        }
        self.on = on;
        let arrived = self.turns.last().map(|turn| match turn {
            Turn::Agent(agent) => format!("{}:{:?}", agent.id, agent.state),
            Turn::User(user) => format!("{}:", user.id),
        });
        if arrived != self.arrived {
            let before = std::mem::replace(&mut self.arrived, arrived);
            if on && before.is_some() {
                self.mark(cx);
            }
        }
    }

    pub(super) fn place(&mut self, seen: Option<i64>) {
        let opening = opening_row(&self.turns, &self.starts, seen);
        self.placed_unread = opening.is_some();
        let Some(index) = opening else {
            return;
        };
        self.pin_at(index);
        self.below_header = Placement::Placed;
        self.away = true;
    }

    pub(super) fn pin_at(&mut self, item_ix: usize) {
        let state = self.feed.state();
        state.set_follow_mode(FollowMode::Normal);
        state.scroll_to(ListOffset {
            item_ix,
            offset_in_item: px(0.),
        });
        self.pinned = true;
        self.held = self.feed.rows().get(item_ix).map(|row| Hold {
            row: row.key.clone(),
            inset: px(0.),
        });
    }

    fn keep_held_place(&mut self) {
        let Some(hold) = &self.held else {
            return;
        };
        let state = self.feed.state();
        if !self.pinned {
            self.held = None;
            let at = state.logical_scroll_top();
            state.set_follow_mode(FollowMode::Tail);
            state.scroll_to(at);
            return;
        }
        if self.below_header != Placement::Settled {
            return;
        }
        let Some(item_ix) = self.feed.rows().iter().position(|row| row.key == hold.row) else {
            return;
        };
        state.scroll_to(ListOffset {
            item_ix,
            offset_in_item: px(0.),
        });
        state.scroll_by(hold.inset);
    }

    fn mark(&mut self, cx: &mut Context<Conversation>) {
        if self.away {
            return;
        }
        self.live.update(cx, |live, cx| live.mark_seen(cx));
    }

    pub(super) fn after_frame(&mut self, cx: &mut Context<Conversation>) {
        self.keep_held_place();
        if self.below_header == Placement::Drawn {
            self.below_header = Placement::Settled;
            self.feed.state().scroll_by(px(-FEED_EDGE));
            if let Some(hold) = &mut self.held {
                hold.inset = px(-FEED_EDGE);
            }
            cx.notify();
        }
        let away = self.feed.is_away();
        if away != self.away {
            self.away = away;
            cx.emit(AwayChanged);
        }
    }

    pub fn away(&self) -> bool {
        self.away && self.below_header == Placement::Settled
    }

    pub fn turns(&self) -> &[Turn] {
        &self.turns
    }

    pub fn placed_live(&self) -> bool {
        self.placed_for == Some(true) && self.below_header == Placement::Settled
    }

    pub fn set_open_cards(&mut self, open: Vec<CardKind>, cx: &mut Context<Conversation>) {
        if self.open_cards != open {
            self.open_cards = open;
            cx.notify();
        }
    }

    pub fn jump_to(&mut self, block_id: String, cx: &mut Context<Conversation>) {
        self.jump = Some(block_id);
        self.missed = false;
        self.try_jump(cx);
        cx.notify();
    }

    #[cfg(test)]
    pub fn landed_jump(&self) -> bool {
        self.found.is_some()
    }

    pub fn clear_missed(&mut self, cx: &mut Context<Conversation>) {
        if self.missed {
            self.missed = false;
            cx.notify();
        }
    }

    pub(super) fn try_jump(&mut self, cx: &mut Context<Conversation>) {
        let Some(block_id) = self.jump.clone() else {
            return;
        };
        let live = self.live.read(cx);
        if live.home.is_none() {
            return;
        }
        let open = matches!(live.status, Status::Open { .. });
        let start = self
            .turns
            .iter()
            .find(|turn| holds(turn, &block_id))
            .and_then(|turn| self.starts.iter().find(|(id, _)| id == turn.id()))
            .cloned();
        match start {
            Some((turn_id, index)) => {
                self.pin_at(index);
                self.below_header = Placement::Placed;
                self.jumps += 1;
                self.found = Some((turn_id, self.jumps));
                self.jump = None;
                self.away = true;
                cx.emit(AwayChanged);
                cx.notify();
            }
            None if open => {
                self.jump = None;
                self.found = None;
                self.missed = true;
                cx.notify();
            }
            None => {}
        }
    }

    pub(super) fn found_rows(&self) -> Option<(std::ops::Range<usize>, u64)> {
        let (turn, token) = self.found.as_ref()?;
        let at = self.starts.iter().position(|(id, _)| id == turn)?;
        let start = self.starts[at].1;
        let end = self
            .starts
            .get(at + 1)
            .map_or(self.items.len(), |(_, index)| *index);
        Some((start..end, *token))
    }

    pub fn jump_to_end(&mut self, cx: &mut Context<Conversation>) {
        self.pinned = false;
        self.held = None;
        self.feed.jump_to_end();
        self.away = false;
        cx.emit(AwayChanged);
        cx.notify();
    }
}

const JUMP_SIZE: f32 = 40.;
const JUMP_ICON: f32 = 18.;
const JUMP_END: f32 = 8. + (46. - JUMP_SIZE) / 2.;

pub fn jump_to_latest(
    conversation: &Entity<Conversation>,
    id: &str,
    t: &MiniTokens,
    cx: &App,
) -> Option<gpui::AnyElement> {
    if !conversation.read(cx).away() {
        return None;
    }
    let conversation = conversation.clone();
    let id = SharedString::from(id.to_owned());
    let selector = id.clone();
    Some(
        crate::app::glass_pill(t, px(JUMP_SIZE))
            .id(id)
            .debug_selector(move || selector.to_string())
            .named(gpui::Role::Button, "Jump to latest")
            .pressable(t)
            .w(px(JUMP_SIZE))
            .mr(px(JUMP_END))
            .justify_center()
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                conversation.update(cx, |conversation, cx| conversation.jump_to_end(cx));
            })
            .child(Icon::new(LucideIcon::ArrowDown, px(JUMP_ICON), t.ink))
            .into_any_element(),
    )
}

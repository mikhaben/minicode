use std::time::Instant;

use gpui::{Pixels, px};

use super::{Shifts, Span, room, slot_at};

pub const LIFT: Pixels = px(2.);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drop<K> {
    pub key: K,
    pub before: Option<K>,
}

struct Lift<K> {
    key: K,
    keys: Vec<K>,
    spans: Vec<Span>,
    from: usize,
    to: usize,
    press: f32,
    y: f32,
    lifted: bool,
    paused: bool,
    aimed: bool,
}

impl<K> Lift<K> {
    fn held(&self) -> f32 {
        let own = self.spans[self.from];
        let (first, last) = (self.spans[0], self.spans[self.spans.len() - 1]);
        let highest = first.top - own.top;
        let lowest = (last.bottom - own.bottom).max(highest);
        (self.y - self.press).clamp(highest, lowest)
    }

    fn pointed(&self) -> usize {
        if self.paused {
            self.from
        } else {
            slot_at(&self.spans, self.y)
        }
    }
}

pub struct ListDrag<K: Clone + Eq> {
    lift: Option<Lift<K>>,
    shifts: Shifts<K>,
}

impl<K: Clone + Eq> Default for ListDrag<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Clone + Eq> ListDrag<K> {
    pub fn new() -> Self {
        Self {
            lift: None,
            shifts: Shifts::default(),
        }
    }

    pub fn press(&mut self, key: K, y: Pixels, rows: &[(K, Span)]) {
        let y = f32::from(y);
        self.lift = rows
            .iter()
            .position(|(own, _)| *own == key)
            .map(|from| Lift {
                key,
                keys: rows.iter().map(|(key, _)| key.clone()).collect(),
                spans: rows.iter().map(|(_, span)| *span).collect(),
                from,
                to: from,
                press: y,
                y,
                lifted: false,
                paused: false,
                aimed: true,
            });
    }

    pub fn moved(&mut self, y: Pixels, now: Instant) -> bool {
        let Some(lift) = self.lift.as_mut() else {
            return false;
        };
        lift.y = f32::from(y);
        if !lift.lifted {
            if (lift.y - lift.press).abs() <= f32::from(LIFT) {
                return false;
            }
            lift.lifted = true;
            self.shifts.clear();
        }
        self.make_room(now);
        true
    }

    pub fn pause(&mut self, paused: bool) {
        if let Some(lift) = self.lift.as_mut()
            && lift.paused != paused
        {
            lift.paused = paused;
            lift.aimed = false;
        }
    }

    pub fn release(&mut self, now: Instant) -> Option<Drop<K>> {
        self.make_room(now);
        let lift = self.lift.take()?;
        if !lift.lifted {
            return None;
        }
        if lift.to == lift.from {
            self.settle_back(&lift, now);
            return None;
        }
        let placeholder = room(&lift.spans, lift.from, lift.to);
        let held = lift.held();
        for (index, key) in lift.keys.iter().enumerate() {
            if index == lift.from {
                self.shifts.seed(key, held - placeholder[index], 0., now);
            } else {
                self.shifts.rebase(key, placeholder[index]);
            }
        }
        let before = if lift.to < lift.from {
            Some(lift.keys[lift.to].clone())
        } else {
            lift.keys.get(lift.to + 1).cloned()
        };
        Some(Drop {
            key: lift.key,
            before,
        })
    }

    pub fn cancel(&mut self, now: Instant) {
        if let Some(lift) = self.lift.take()
            && lift.lifted
        {
            self.settle_back(&lift, now);
        }
    }

    pub fn retarget(&mut self, rows: &[(K, Span)]) {
        let Some(lift) = self.lift.as_mut() else {
            return;
        };
        let Some(from) = rows.iter().position(|(own, _)| *own == lift.key) else {
            self.lift = None;
            self.shifts.clear();
            return;
        };
        let keys = rows.iter().map(|(key, _)| key.clone()).collect::<Vec<_>>();
        self.shifts.shifts.retain(|(key, _)| keys.contains(key));
        lift.press += rows[from].1.top - lift.spans[lift.from].top;
        lift.keys = keys;
        lift.spans = rows.iter().map(|(_, span)| *span).collect();
        lift.from = from;
        lift.to = from;
        lift.aimed = false;
    }

    pub fn offset(&self, key: &K, now: Instant) -> Pixels {
        px(self.shifts.at(key, now))
    }

    pub fn target(&self, key: &K) -> Pixels {
        px(self.shifts.target(key))
    }

    pub fn moving(&self, key: &K, now: Instant) -> bool {
        self.shifts.moving(key, now)
    }

    pub fn lifted(&self) -> Option<&K> {
        self.lift
            .as_ref()
            .filter(|lift| lift.lifted)
            .map(|lift| &lift.key)
    }

    pub fn slot(&self) -> Option<(usize, usize)> {
        self.lift
            .as_ref()
            .filter(|lift| lift.lifted)
            .map(|lift| (lift.from, lift.to))
    }

    pub fn held(&self) -> Option<Pixels> {
        self.lift
            .as_ref()
            .filter(|lift| lift.lifted)
            .map(|lift| px(lift.held()))
    }

    pub fn shifted(&self) -> bool {
        !self.shifts.is_empty()
    }

    pub fn settle(&mut self, now: Instant) {
        self.shifts.settle(now);
    }

    pub fn land(&mut self) {
        self.shifts.jump();
    }

    fn make_room(&mut self, now: Instant) {
        let Some(lift) = self.lift.as_mut().filter(|lift| lift.lifted) else {
            return;
        };
        let to = lift.pointed();
        if lift.aimed && to == lift.to {
            return;
        }
        lift.to = to;
        lift.aimed = true;
        for (key, shift) in lift.keys.iter().zip(room(&lift.spans, lift.from, to)) {
            self.shifts.aim(key, shift, now);
        }
    }

    fn settle_back(&mut self, lift: &Lift<K>, now: Instant) {
        let held = lift.held();
        for (index, key) in lift.keys.iter().enumerate() {
            if index == lift.from {
                self.shifts.seed(key, held, 0., now);
            } else {
                self.shifts.aim(key, 0., now);
            }
        }
    }
}

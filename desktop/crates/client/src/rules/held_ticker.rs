pub const WORK_TICK_MS: i64 = 340;
pub const WORK_HOLD_MS: i64 = 850;
pub const WORK_WAVE_MS: i64 = 1600;
pub const WORK_WAVE_SPREAD: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickerFrame<T> {
    pub current: T,
    pub previous: Option<T>,
    pub sequence: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Due {
    at_ms: i64,
    order: u64,
}

struct Pending<T> {
    value: T,
    reduced: bool,
    due: Due,
}

pub struct HeldTicker<T> {
    frame: TickerFrame<T>,
    held: fn(&T) -> bool,
    last_tick_ms: i64,
    pending: Option<Pending<T>>,
    settling: Option<Due>,
    scheduled: u64,
}

impl<T: PartialEq> HeldTicker<T> {
    pub fn new(value: T, held: fn(&T) -> bool, now_ms: i64) -> HeldTicker<T> {
        HeldTicker {
            frame: TickerFrame {
                current: value,
                previous: None,
                sequence: 0,
            },
            held,
            last_tick_ms: now_ms,
            pending: None,
            settling: None,
            scheduled: 0,
        }
    }

    pub fn always_held(_: &T) -> bool {
        true
    }

    pub fn frame(&self) -> &TickerFrame<T> {
        &self.frame
    }

    pub fn next_deadline_ms(&self) -> Option<i64> {
        let pending = self.pending.as_ref().map(|pending| pending.due);
        pending
            .into_iter()
            .chain(self.settling)
            .min()
            .map(|due| due.at_ms)
    }

    pub fn push(&mut self, value: T, reduced: bool, now_ms: i64) -> bool {
        self.pending = None;
        if self.frame.current == value {
            return false;
        }
        let moving = if self.frame.previous.is_some() {
            WORK_TICK_MS
        } else {
            0
        };
        let hold = if (self.held)(&value) { WORK_HOLD_MS } else { 0 };
        let wait = if reduced {
            0
        } else {
            (moving.max(hold) - (now_ms - self.last_tick_ms)).max(0)
        };
        if wait == 0 {
            self.tick(value, reduced, now_ms);
            return true;
        }
        let due = self.schedule(now_ms + wait);
        self.pending = Some(Pending {
            value,
            reduced,
            due,
        });
        false
    }

    pub fn advance(&mut self, now_ms: i64) -> bool {
        let mut changed = false;
        loop {
            let pending = self.pending.as_ref().map(|pending| pending.due);
            let fire_pending = match (pending, self.settling) {
                (Some(pending), Some(settling)) => pending < settling,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => return changed,
            };
            let due = if fire_pending { pending } else { self.settling };
            let Some(due) = due.filter(|due| due.at_ms <= now_ms) else {
                return changed;
            };
            if fire_pending && let Some(pending) = self.pending.take() {
                self.tick(pending.value, pending.reduced, due.at_ms);
            } else {
                self.settling = None;
                self.frame.previous = None;
            }
            changed = true;
        }
    }

    pub fn stop(&mut self) -> bool {
        self.pending = None;
        self.settling = None;
        self.frame.previous.take().is_some()
    }

    fn schedule(&mut self, at_ms: i64) -> Due {
        self.scheduled += 1;
        Due {
            at_ms,
            order: self.scheduled,
        }
    }

    fn tick(&mut self, value: T, reduced: bool, at_ms: i64) {
        self.last_tick_ms = at_ms;
        let shown = std::mem::replace(&mut self.frame.current, value);
        self.frame.previous = (!reduced).then_some(shown);
        self.frame.sequence += 1;
        self.settling = self
            .frame
            .previous
            .is_some()
            .then(|| self.schedule(at_ms + WORK_TICK_MS));
    }
}

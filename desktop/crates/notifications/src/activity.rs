use std::time::{Duration, Instant};

pub const ACTIVITY_REPORT_MS: u64 = 30_000;

pub struct ActivityReporter {
    send: Box<dyn Fn()>,
    last: Option<Instant>,
    disposed: bool,
}

impl ActivityReporter {
    pub fn new(send: impl Fn() + 'static) -> Self {
        Self {
            send: Box::new(send),
            last: None,
            disposed: false,
        }
    }

    pub fn input(&mut self, now: Instant, focused: bool) {
        if self.disposed || !focused {
            return;
        }
        if self.last.is_some_and(|last| {
            now.saturating_duration_since(last) < Duration::from_millis(ACTIVITY_REPORT_MS)
        }) {
            return;
        }
        self.last = Some(now);
        (self.send)();
    }

    pub fn dispose(&mut self) {
        self.disposed = true;
    }
}

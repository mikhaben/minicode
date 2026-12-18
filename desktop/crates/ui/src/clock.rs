use std::time::{Instant, SystemTime, UNIX_EPOCH};

use gpui::App;

#[derive(Clone, Copy, Debug)]
pub struct ExecutorClock {
    started: Instant,
    at_ms: i64,
}

impl ExecutorClock {
    pub fn start(cx: &App) -> ExecutorClock {
        ExecutorClock {
            started: cx.background_executor().now(),
            at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as i64),
        }
    }

    pub fn now_ms(&self, cx: &App) -> i64 {
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(self.started);
        self.at_ms + elapsed.as_millis() as i64
    }
}

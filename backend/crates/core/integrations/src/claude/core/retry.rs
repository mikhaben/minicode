use std::time::Duration;

use super::*;

pub(super) const RETRY_WINDOW: Duration = Duration::from_secs(10 * 60);

const RETRY_WINDOW_EXPIRED: &str = "Claude could not reach its API for 10 minutes (retry_window=10m), so the turn was stopped. Check your internet connection and send the message again.";

impl Core {
    pub(super) fn api_retrying(&mut self, retry: &wire::ApiRetry, now: Instant, fx: &mut Effects) {
        if !self.settle.is_active() {
            return;
        }
        self.retry_since.get_or_insert(now);
        let text = match retry.status {
            None => "Can't reach Claude. Check your internet connection; retrying.".to_owned(),
            Some(429) => "Claude is rate limited; retrying.".to_owned(),
            Some(status) => format!("Claude API error {status}; retrying."),
        };
        self.turn_event(HarnessEvent::Status { text }, fx);
    }

    pub(crate) fn retry_deadline(&self) -> Option<Instant> {
        self.retry_since.map(|since| since + RETRY_WINDOW)
    }

    pub(super) fn retry_window_tick(&mut self, now: Instant, fx: &mut Effects) {
        if self.retry_deadline().is_none_or(|at| now < at) {
            return;
        }
        self.retry_since = None;
        if self.settle.end() {
            fx.writes.push(self.interrupt_line());
            self.close_turn(TurnOutcome::failed(RETRY_WINDOW_EXPIRED.into()), false, fx);
        }
    }
}

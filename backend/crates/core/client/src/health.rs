use tokio::time::{Duration, Instant};

pub(crate) const IDLE: Duration = Duration::from_secs(5);
pub(crate) const PONG_WITHIN: Duration = Duration::from_secs(10);

pub const LIVENESS_PAUSE_GAP: Duration = Duration::from_secs(2 * 10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Ping(u64),
    Expired,
}

#[derive(Debug)]
pub(crate) struct Health {
    last_received: Instant,
    observed: Instant,
    probe: Option<(u64, Instant)>,
    next_nonce: u64,
}

impl Health {
    pub(crate) fn new(now: Instant) -> Health {
        Health {
            last_received: now,
            observed: now,
            probe: None,
            next_nonce: 1,
        }
    }

    pub(crate) fn due(&self) -> Instant {
        match self.probe {
            Some((_, sent)) => sent + PONG_WITHIN,
            None => self.last_received + IDLE,
        }
    }

    pub(crate) fn action(&mut self, now: Instant) -> Option<Action> {
        self.observe(now);
        if now < self.due() {
            return None;
        }
        if self.probe.is_some() {
            return Some(Action::Expired);
        }
        let nonce = self.next_nonce;
        self.next_nonce = self.next_nonce.wrapping_add(1);
        self.probe = Some((nonce, now));
        Some(Action::Ping(nonce))
    }

    pub(crate) fn observe(&mut self, now: Instant) {
        let gap = now.saturating_duration_since(self.observed);
        self.observed = now;
        if gap > LIVENESS_PAUSE_GAP {
            self.resumed(now);
        }
    }

    pub(crate) fn received(&mut self, now: Instant) {
        self.last_received = now;
    }

    pub(crate) fn pong(&mut self, payload: &[u8], now: Instant) {
        self.last_received = now;
        let answered = <[u8; 8]>::try_from(payload)
            .ok()
            .map(u64::from_be_bytes)
            .is_some_and(|nonce| self.probe.is_some_and(|(sent, _)| sent == nonce));
        if answered {
            self.probe = None;
        }
    }

    pub(crate) fn resumed(&mut self, now: Instant) {
        self.last_received = now;
        self.observed = now;
        self.probe = None;
    }
}

pub(crate) fn ping_payload(nonce: u64) -> [u8; 8] {
    nonce.to_be_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rh_scheduling_gap_rebases_the_probe_but_observed_silence_expires() {
        let start = Instant::now();
        let mut health = Health::new(start);
        assert_eq!(health.action(start + IDLE), Some(Action::Ping(1)));
        let resumed = start + IDLE + LIVENESS_PAUSE_GAP + Duration::from_nanos(1);
        assert_eq!(health.action(resumed), None);
        assert_eq!(health.due(), resumed + IDLE);
        assert_eq!(health.action(resumed + IDLE), Some(Action::Ping(2)));
        health.observe(resumed + IDLE + PONG_WITHIN / 2);
        assert_eq!(
            health.action(resumed + IDLE + PONG_WITHIN),
            Some(Action::Expired)
        );

        let mut threshold = Health::new(start);
        assert_eq!(threshold.action(start + IDLE), Some(Action::Ping(1)));
        assert_eq!(
            threshold.action(start + IDLE + LIVENESS_PAUSE_GAP),
            Some(Action::Expired)
        );
    }
}

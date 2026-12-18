use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use jiff::tz::TimeZone;

use super::error::BackendError;

#[derive(Debug, Clone, Default)]
pub struct Clock {
    manual: Option<Arc<AtomicI64>>,
}

impl Clock {
    pub fn system() -> Clock {
        Clock { manual: None }
    }

    pub fn now_ms(&self) -> i64 {
        match &self.manual {
            Some(now) => now.load(Ordering::SeqCst),
            None => super::now_ms(),
        }
    }
}

#[derive(Debug)]
pub struct ManualClock {
    now: Arc<AtomicI64>,
}

impl ManualClock {
    pub fn new(start_ms: i64) -> ManualClock {
        ManualClock {
            now: Arc::new(AtomicI64::new(start_ms)),
        }
    }

    pub fn clock(&self) -> Clock {
        Clock {
            manual: Some(Arc::clone(&self.now)),
        }
    }

    pub fn set_ms(&self, now_ms: i64) {
        self.now.store(now_ms, Ordering::SeqCst);
    }
}

pub trait ZoneSource: Send + Sync {
    fn current(&self) -> Result<TimeZone, BackendError>;
}

impl ZoneSource for TimeZone {
    fn current(&self) -> Result<TimeZone, BackendError> {
        Ok(self.clone())
    }
}

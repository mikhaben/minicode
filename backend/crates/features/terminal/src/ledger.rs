use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::terminals::TerminalInputState;

pub(crate) const INPUT_STREAMS: usize = 1024;

pub(crate) const STREAM_ID_BYTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Admission {
    Apply,
    Duplicate { applied: u64 },
    Gap { applied: u64 },
    Invalid,
}

#[derive(Debug, Default)]
pub(crate) struct Ledger {
    streams: HashMap<String, Stream>,
    clock: u64,
}

#[derive(Debug)]
struct Stream {
    applied: u64,
    holders: usize,
    used: u64,
}

impl Ledger {
    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn register(&mut self, id: &str) -> Result<TerminalInputState, BackendError> {
        if id.is_empty() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "a terminal input stream id is empty",
            )
            .with_reason("invalid_input_stream"));
        }
        if id.len() > STREAM_ID_BYTES {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "terminal_input_stream_bytes",
                    limit: STREAM_ID_BYTES as u64,
                    actual: id.len() as u64,
                },
                "the terminal input stream id is too long:",
            ));
        }
        let used = self.tick();
        if let Some(stream) = self.streams.get_mut(id) {
            stream.holders += 1;
            stream.used = used;
            return Ok(TerminalInputState {
                applied: stream.applied,
                started: false,
            });
        }
        if self.streams.len() >= INPUT_STREAMS {
            self.forget_one()?;
        }
        self.streams.insert(
            id.to_owned(),
            Stream {
                applied: 0,
                holders: 1,
                used,
            },
        );
        Ok(TerminalInputState {
            applied: 0,
            started: true,
        })
    }

    fn forget_one(&mut self) -> Result<(), BackendError> {
        let oldest = self
            .streams
            .iter()
            .filter(|(_, stream)| stream.holders == 0)
            .min_by_key(|(_, stream)| stream.used)
            .map(|(id, _)| id.clone());
        let Some(oldest) = oldest else {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "terminal_input_streams",
                    limit: INPUT_STREAMS as u64,
                    actual: self.streams.len() as u64 + 1,
                },
                "every input stream this terminal keeps is in use:",
            ));
        };
        self.streams.remove(&oldest);
        Ok(())
    }

    fn release(&mut self, id: &str) {
        if let Some(stream) = self.streams.get_mut(id) {
            stream.holders = stream.holders.saturating_sub(1);
        }
    }

    pub(crate) fn admit(&mut self, id: &str, seq: u64) -> Admission {
        let used = self.tick();
        let stream = self.held(id);
        stream.used = used;
        match seq {
            0 => Admission::Invalid,
            seq if seq <= stream.applied => Admission::Duplicate {
                applied: stream.applied,
            },
            seq if seq == stream.applied + 1 => Admission::Apply,
            _ => Admission::Gap {
                applied: stream.applied,
            },
        }
    }

    pub(crate) fn record(&mut self, id: &str, seq: u64) {
        let stream = self.held(id);
        stream.applied = stream.applied.max(seq);
    }

    fn held(&mut self, id: &str) -> &mut Stream {
        self.streams
            .get_mut(id)
            .expect("a registration keeps its stream in the ledger")
    }
}

pub(crate) struct Registration {
    ledger: Arc<Mutex<Ledger>>,
    id: String,
}

impl Registration {
    pub(crate) fn open(
        ledger: &Arc<Mutex<Ledger>>,
        id: &str,
    ) -> Result<(Registration, TerminalInputState), BackendError> {
        let state = lock(ledger).register(id)?;
        let registration = Registration {
            ledger: Arc::clone(ledger),
            id: id.to_owned(),
        };
        Ok((registration, state))
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn ledger(&self) -> MutexGuard<'_, Ledger> {
        lock(&self.ledger)
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        lock(&self.ledger).release(&self.id);
    }
}

fn lock(ledger: &Mutex<Ledger>) -> MutexGuard<'_, Ledger> {
    ledger.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ledger() -> Arc<Mutex<Ledger>> {
        Arc::new(Mutex::new(Ledger::default()))
    }

    fn admit(registration: &Registration, seq: u64) -> Admission {
        registration.ledger().admit(registration.id(), seq)
    }

    fn apply(registration: &Registration, seq: u64) -> Admission {
        let mut ledger = registration.ledger();
        let admission = ledger.admit(registration.id(), seq);
        if admission == Admission::Apply {
            ledger.record(registration.id(), seq);
        }
        admission
    }

    #[test]
    fn units_apply_once_in_order_and_a_gap_is_refused() {
        let ledger = ledger();
        let (stream, state) = Registration::open(&ledger, "s").unwrap();
        assert_eq!(
            state,
            TerminalInputState {
                applied: 0,
                started: true
            }
        );
        assert_eq!(admit(&stream, 2), Admission::Gap { applied: 0 });
        assert_eq!(apply(&stream, 1), Admission::Apply);
        assert_eq!(apply(&stream, 2), Admission::Apply);
        assert_eq!(apply(&stream, 1), Admission::Duplicate { applied: 2 });
        assert_eq!(apply(&stream, 2), Admission::Duplicate { applied: 2 });
        assert_eq!(apply(&stream, 4), Admission::Gap { applied: 2 });
        assert_eq!(apply(&stream, 3), Admission::Apply);
        assert_eq!(apply(&stream, 4), Admission::Apply);
        assert_eq!(admit(&stream, 0), Admission::Invalid);
    }

    #[test]
    fn a_unit_admitted_and_not_recorded_is_admitted_again() {
        let ledger = ledger();
        let (stream, _) = Registration::open(&ledger, "s").unwrap();
        assert_eq!(admit(&stream, 1), Admission::Apply);
        assert_eq!(admit(&stream, 1), Admission::Apply);
        assert_eq!(admit(&stream, 2), Admission::Gap { applied: 0 });
    }

    #[test]
    fn a_second_subscription_of_a_stream_continues_it() {
        let ledger = ledger();
        let (first, _) = Registration::open(&ledger, "s").unwrap();
        apply(&first, 1);
        let (second, state) = Registration::open(&ledger, "s").unwrap();
        assert_eq!(
            state,
            TerminalInputState {
                applied: 1,
                started: false
            }
        );
        drop(first);
        assert_eq!(apply(&second, 1), Admission::Duplicate { applied: 1 });
        assert_eq!(apply(&second, 2), Admission::Apply);
        let (other, state) = Registration::open(&ledger, "t").unwrap();
        assert!(state.started);
        assert_eq!(apply(&other, 1), Admission::Apply);
        assert_eq!(apply(&second, 3), Admission::Apply);
    }

    #[test]
    fn stream_ids_are_checked() {
        let ledger = ledger();
        let empty = Registration::open(&ledger, "").err().unwrap();
        assert_eq!(
            (empty.code, empty.reason.as_deref()),
            (ErrorCode::BadRequest, Some("invalid_input_stream"))
        );
        assert!(Registration::open(&ledger, &"s".repeat(STREAM_ID_BYTES)).is_ok());
        let long = Registration::open(&ledger, &"s".repeat(STREAM_ID_BYTES + 1))
            .err()
            .unwrap();
        assert_eq!(long.code, ErrorCode::LimitExceeded);
        assert!(
            long.message
                .ends_with("terminal_input_stream_bytes=64, asked for 65"),
            "{}",
            long.message
        );
    }

    #[test]
    fn a_full_ledger_forgets_the_least_recently_used_stream_no_one_holds() {
        let ledger = ledger();
        let (held, _) = Registration::open(&ledger, "held").unwrap();
        apply(&held, 1);
        for n in 1..INPUT_STREAMS {
            let (released, _) = Registration::open(&ledger, &format!("s{n}")).unwrap();
            apply(&released, 1);
        }
        let (s1, state) = Registration::open(&ledger, "s1").unwrap();
        assert_eq!(state.applied, 1);
        drop(s1);
        let (_new, state) = Registration::open(&ledger, "new").unwrap();
        assert!(state.started);
        assert_eq!(lock(&ledger).streams.len(), INPUT_STREAMS);

        let (held_again, state) = Registration::open(&ledger, "held").unwrap();
        assert_eq!(
            state,
            TerminalInputState {
                applied: 1,
                started: false
            }
        );
        drop(held_again);
        let (s1, state) = Registration::open(&ledger, "s1").unwrap();
        assert!(!state.started);
        drop(s1);
        let (s2, state) = Registration::open(&ledger, "s2").unwrap();
        assert_eq!(
            state,
            TerminalInputState {
                applied: 0,
                started: true
            }
        );
        drop(s2);
    }

    #[test]
    fn a_ledger_whose_every_stream_is_held_refuses_a_new_one() {
        let ledger = ledger();
        let held: Vec<Registration> = (0..INPUT_STREAMS)
            .map(|n| Registration::open(&ledger, &format!("s{n}")).unwrap().0)
            .collect();
        let refused = Registration::open(&ledger, "new").err().unwrap();
        assert_eq!(refused.code, ErrorCode::LimitExceeded);
        assert!(
            refused
                .message
                .ends_with("terminal_input_streams=1024, asked for 1025"),
            "{}",
            refused.message
        );
        assert!(Registration::open(&ledger, "s0").is_ok());
        drop(held);
        assert!(Registration::open(&ledger, "new").is_ok());
    }
}

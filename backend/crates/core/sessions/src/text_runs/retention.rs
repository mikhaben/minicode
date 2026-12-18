use std::time::Duration;

use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_runtime::receipts::RETENTION_MS;
use tokio::time::Instant;

use super::State;

pub(super) const FINISHED_RETENTION: Duration = Duration::from_secs(15 * 60);

pub(super) const FINISHED_RUNS: usize = 256;

pub(super) const LARGEST_STORED_REPLY_BYTES: usize = 208_000;

const REPLY_COPIES_PER_VIEW: usize = 2;

pub(super) const FINISHED_RUN_BYTES: usize =
    FINISHED_RUNS * LARGEST_STORED_REPLY_BYTES * REPLY_COPIES_PER_VIEW;

const EVICTED_RETENTION: Duration = Duration::from_millis(RETENTION_MS as u64);

pub(super) struct Evicted {
    pub signature: String,
    at: Instant,
    bytes_held: Option<usize>,
}

impl State {
    pub(super) fn evict(&mut self, now: Instant) {
        let mut finished: Vec<(Instant, String, usize)> = self
            .runs
            .iter()
            .filter_map(|(id, run)| run.finished_at.map(|at| (at, id.clone(), run.bytes())))
            .collect();
        finished.sort();
        let over = finished.len().saturating_sub(FINISHED_RUNS);
        let newest = finished.len().saturating_sub(1);
        let mut held: usize = finished.iter().map(|(_, _, bytes)| bytes).sum();
        for (index, (at, id, bytes)) in finished.into_iter().enumerate() {
            let expired = index < over || now.saturating_duration_since(at) >= FINISHED_RETENTION;
            let too_heavy = held > FINISHED_RUN_BYTES && index < newest;
            if !expired && !too_heavy {
                continue;
            }
            let bytes_held = (!expired).then_some(held);
            if let Some(held) = bytes_held {
                tracing::info!(
                    event = "sessions.text_run_evicted",
                    subsystem = "sessions",
                    run = %id,
                    "released a finished text run: {}",
                    finished_bytes(held)
                );
            }
            held -= bytes;
            if let Some(run) = self.runs.remove(&id) {
                let signature = run.signature;
                self.evicted.insert(
                    id,
                    Evicted {
                        signature,
                        at: now,
                        bytes_held,
                    },
                );
            }
        }
        self.evicted
            .retain(|_, run| now.saturating_duration_since(run.at) < EVICTED_RETENTION);
    }

    pub(super) fn unknown_run(&self, run_id: &str) -> BackendError {
        let held = self.evicted.get(run_id).and_then(|run| run.bytes_held);
        let message = match held {
            Some(held) => format!(
                "text run {run_id} was released to make room for newer ones: {}",
                finished_bytes(held)
            ),
            None => format!("no text run {run_id}"),
        };
        let mut error =
            BackendError::new(ErrorCode::NotFound, message).with_reason("text_run_not_found");
        error.limit = held.map(|held| Box::new(finished_bytes(held).into()));
        error
    }
}

fn finished_bytes(held: usize) -> LimitExceeded {
    LimitExceeded {
        name: "finished_text_run_bytes",
        limit: FINISHED_RUN_BYTES as u64,
        actual: held as u64,
    }
}

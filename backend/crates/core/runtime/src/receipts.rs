use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use super::registry::Admitted;
use minicode_kernel::CommandId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::lock;

pub const RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

const IN_MEMORY_RETENTION: Duration = Duration::from_millis(RETENTION_MS.unsigned_abs());

pub fn signature<P: Serialize>(method: &str, params: &P) -> String {
    let mut hash = HashWriter(Sha256::new());
    hash.0.update(method.as_bytes());
    hash.0.update([0]);
    serde_json::to_writer(&mut hash, params)
        .expect("command params serialize to JSON: wire types have string map keys");
    hex::encode(hash.0.finalize())
}

pub fn lookup<R: DeserializeOwned>(
    tx: &Transaction<'_>,
    command_id: &CommandId,
    signature: &str,
) -> Result<Option<R>, BackendError> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT signature, result_json FROM receipts WHERE command_id = ?1",
            [&command_id.0],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(storage)?;
    let Some((stored, result)) = row else {
        return Ok(None);
    };
    if stored != signature {
        return Err(mismatch(command_id));
    }
    serde_json::from_str(&result).map(Some).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!(
                "cannot decode the receipt of command {}: {error}",
                command_id.0
            ),
        )
    })
}

pub fn record<R: Serialize>(
    tx: &Transaction<'_>,
    command_id: &CommandId,
    signature: &str,
    result: &R,
    now: i64,
) -> Result<(), BackendError> {
    let result = serde_json::to_string(result).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!(
                "cannot encode the receipt of command {}: {error}",
                command_id.0
            ),
        )
    })?;
    tx.execute(
        "INSERT INTO receipts (command_id, signature, result_json, created_at) \
         VALUES (?1, ?2, ?3, ?4)",
        params![command_id.0, signature, result, now],
    )
    .map_err(storage)?;
    Ok(())
}

pub fn stored(tx: &Transaction<'_>, command_id: &CommandId) -> Result<bool, BackendError> {
    tx.prepare_cached("SELECT 1 FROM receipts WHERE command_id = ?1")
        .and_then(|mut statement| statement.exists([&command_id.0]))
        .map_err(storage)
}

pub fn complete<R: Serialize>(
    tx: &Transaction<'_>,
    command_id: &CommandId,
    signature: &str,
    result: &R,
) -> Result<(), BackendError> {
    let json = serde_json::to_string(result).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode receipt for {}: {error}", command_id.0),
        )
    })?;
    let changed = tx
        .execute(
            "UPDATE receipts SET result_json = ?3 WHERE command_id = ?1 AND signature = ?2",
            params![command_id.0, signature, json],
        )
        .map_err(storage)?;
    if changed != 1 {
        return Err(mismatch(command_id));
    }
    Ok(())
}

pub fn prune(tx: &Transaction<'_>, older_than_ms: i64) -> Result<u64, BackendError> {
    let deleted = tx
        .execute(
            "DELETE FROM receipts WHERE created_at < ?1",
            [older_than_ms],
        )
        .map_err(storage)?;
    Ok(deleted as u64)
}

type Outcome<R> = Result<R, BackendError>;

pub struct InFlight<R> {
    entries: Arc<Mutex<Entries<R>>>,
}

struct Entries<R> {
    map: HashMap<CommandId, Entry<R>>,
    closed: bool,
    forget_finished: bool,
}

struct Entry<R> {
    signature: String,
    state: State<R>,
}

enum State<R> {
    Running(Shared<BoxFuture<'static, Outcome<R>>>),
    Finished {
        outcome: Outcome<R>,
        at: tokio::time::Instant,
    },
}

impl<R: Clone + Send + Sync + 'static> InFlight<R> {
    pub fn new() -> InFlight<R> {
        InFlight::with(false)
    }

    pub fn forgetting_finished() -> InFlight<R> {
        InFlight::with(true)
    }

    fn with(forget_finished: bool) -> InFlight<R> {
        InFlight {
            entries: Arc::new(Mutex::new(Entries {
                map: HashMap::new(),
                closed: false,
                forget_finished,
            })),
        }
    }

    pub fn admit(
        &self,
        id: &CommandId,
        signature: String,
        effect: impl FnOnce() -> BoxFuture<'static, Outcome<R>>,
    ) -> Result<Admitted<R>, BackendError> {
        let mut entries = lock(&self.entries);
        let now = tokio::time::Instant::now();
        entries.map.retain(|_, entry| match &entry.state {
            State::Running(_) => true,
            State::Finished { at, .. } => now.duration_since(*at) < IN_MEMORY_RETENTION,
        });
        if let Some(entry) = entries.map.get(id) {
            if entry.signature != signature {
                return Err(mismatch(id));
            }
            return match &entry.state {
                State::Running(running) => Ok(Admitted::Effect(running.clone().boxed())),
                State::Finished {
                    outcome: Ok(result),
                    ..
                } => Ok(Admitted::Done(result.clone())),
                State::Finished {
                    outcome: Err(error),
                    ..
                } => Err(error.clone()),
            };
        }
        if entries.closed {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                "the daemon is stopping; the command was not run",
            )
            .with_reason("stopping"));
        }
        let task = tokio::spawn({
            let entries = Arc::clone(&self.entries);
            let id = id.clone();
            let effect = effect();
            async move {
                let outcome = effect.await;
                finish(&entries, &id, &outcome);
                outcome
            }
        });
        let running = async move {
            task.await.unwrap_or_else(|error| {
                Err(BackendError::new(
                    ErrorCode::Internal,
                    format!("the command's effect failed: {error}"),
                )
                .uncertain())
            })
        }
        .boxed()
        .shared();
        entries.map.insert(
            id.clone(),
            Entry {
                signature,
                state: State::Running(running.clone()),
            },
        );
        Ok(Admitted::Effect(running.boxed()))
    }

    pub fn close_and_drain(&self) -> BoxFuture<'static, ()> {
        let running: Vec<_> = {
            let mut entries = lock(&self.entries);
            entries.closed = true;
            entries
                .map
                .values()
                .filter_map(|entry| match &entry.state {
                    State::Running(running) => Some(running.clone()),
                    State::Finished { .. } => None,
                })
                .collect()
        };
        async move {
            for effect in running {
                let _ = effect.await;
            }
        }
        .boxed()
    }
}

impl<R: Clone + Send + Sync + 'static> Default for InFlight<R> {
    fn default() -> InFlight<R> {
        InFlight::new()
    }
}

fn finish<R: Clone>(entries: &Mutex<Entries<R>>, id: &CommandId, outcome: &Outcome<R>) {
    let mut entries = lock(entries);
    let forget = entries.forget_finished;
    match outcome {
        Err(error) if !error.uncertain => {
            entries.map.remove(id);
        }
        _ if forget => {
            entries.map.remove(id);
        }
        _ => {
            if let Some(entry) = entries.map.get_mut(id) {
                entry.state = State::Finished {
                    outcome: outcome.clone(),
                    at: tokio::time::Instant::now(),
                };
            }
        }
    }
}

fn mismatch(id: &CommandId) -> BackendError {
    BackendError::new(
        ErrorCode::Conflict,
        format!(
            "command id {} was already used with a different payload",
            id.0
        ),
    )
    .with_reason("command_signature_mismatch")
}

fn storage(error: rusqlite::Error) -> BackendError {
    BackendError::new(
        ErrorCode::Internal,
        format!("cannot read or write command receipts: {error}"),
    )
}

struct HashWriter(Sha256);

impl io::Write for HashWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    fn effect(
        runs: &Arc<AtomicUsize>,
        outcome: Outcome<u32>,
    ) -> impl FnOnce() -> BoxFuture<'static, Outcome<u32>> + use<> {
        let runs = Arc::clone(runs);
        move || {
            async move {
                runs.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_secs(300)).await;
                outcome
            }
            .boxed()
        }
    }

    async fn outcome(admitted: Result<Admitted<u32>, BackendError>) -> Outcome<u32> {
        match admitted? {
            Admitted::Done(result) => Ok(result),
            Admitted::Effect(effect) => effect.await,
        }
    }

    fn id(id: &str) -> CommandId {
        CommandId(id.to_owned())
    }

    #[tokio::test(start_paused = true)]
    async fn in_flight_joins_then_replays() {
        let receipts = InFlight::<u32>::new();
        let runs = Arc::new(AtomicUsize::new(0));

        let first = receipts.admit(&id("c1"), "sig".into(), effect(&runs, Ok(7)));
        let joined = receipts.admit(&id("c1"), "sig".into(), effect(&runs, Ok(8)));
        let Ok(Admitted::Effect(first)) = first else {
            panic!("a new command id runs its effect");
        };
        drop(first);
        assert_eq!(outcome(joined).await, Ok(7));
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        let Ok(Admitted::Done(replayed)) =
            receipts.admit(&id("c1"), "sig".into(), effect(&runs, Ok(9)))
        else {
            panic!("a finished command replays its result");
        };
        assert_eq!(replayed, 7);
        let Err(conflict) = receipts.admit(&id("c1"), "other".into(), effect(&runs, Ok(9))) else {
            panic!("another signature conflicts");
        };
        assert_eq!(conflict.code, ErrorCode::Conflict);
        assert_eq!(
            conflict.reason.as_deref(),
            Some("command_signature_mismatch")
        );
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        let refused = BackendError::new(ErrorCode::Unavailable, "not now");
        let failed = receipts.admit(&id("c2"), "sig".into(), effect(&runs, Err(refused.clone())));
        assert_eq!(outcome(failed).await, Err(refused));
        let retried = receipts.admit(&id("c2"), "sig".into(), effect(&runs, Ok(3)));
        assert_eq!(outcome(retried).await, Ok(3));
        assert_eq!(runs.load(Ordering::SeqCst), 3);

        let lost = BackendError::new(ErrorCode::Internal, "the link dropped").uncertain();
        let uncertain = receipts.admit(&id("c3"), "sig".into(), effect(&runs, Err(lost.clone())));
        assert_eq!(outcome(uncertain).await, Err(lost.clone()));
        let again = receipts.admit(&id("c3"), "sig".into(), effect(&runs, Ok(4)));
        assert_eq!(outcome(again).await, Err(lost));
        assert_eq!(runs.load(Ordering::SeqCst), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn a_finished_receipt_goes_after_its_retention() {
        let receipts = InFlight::<u32>::new();
        let runs = Arc::new(AtomicUsize::new(0));
        let first = receipts.admit(&id("c1"), "sig".into(), effect(&runs, Ok(7)));
        assert_eq!(outcome(first).await, Ok(7));
        tokio::time::advance(Duration::from_millis(RETENTION_MS.unsigned_abs() - 1)).await;
        let kept = receipts.admit(&id("c1"), "sig".into(), effect(&runs, Ok(8)));
        assert!(matches!(kept, Ok(Admitted::Done(7))));
        tokio::time::advance(Duration::from_millis(2)).await;
        let again = receipts.admit(&id("c1"), "sig".into(), effect(&runs, Ok(8)));
        assert_eq!(outcome(again).await, Ok(8));
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }
}

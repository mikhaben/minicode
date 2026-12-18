use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use minicode_kernel::LogCause;
use minicode_kernel::error::BackendError;
use minicode_platform::capacity;
use minicode_protocol::backend::{MachineStorage, StorageLevel};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

pub const GIB: u64 = 1 << 30;

pub const LOW_BYTES: u64 = 25 * GIB;

pub const CRITICAL_BYTES: u64 = 2 * GIB;

pub const SAMPLE_EVERY: Duration = Duration::from_secs(10);

const PURGEABLE_REFRESH: Duration = Duration::from_secs(60);

const SHOWN_STEP: u64 = GIB / 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    pub total: u64,
    pub available: u64,
}

pub trait FreeSpace: Send + Sync {
    fn read(&self) -> io::Result<Space>;

    fn forget_estimates(&self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageUse {
    Worktree,
    AutomationRun,
    AgentSession,
}

impl StorageUse {
    fn needs(self) -> &'static str {
        match self {
            StorageUse::Worktree => "create worktrees",
            StorageUse::AutomationRun => "start automation runs",
            StorageUse::AgentSession => "start agent sessions",
        }
    }
}

pub fn level(previous: Option<StorageLevel>, available: u64) -> StorageLevel {
    let held = |threshold: u64, kept: bool| {
        available < threshold || (kept && available < threshold + threshold / 10)
    };
    let was_critical = previous == Some(StorageLevel::Critical);
    let was_low = was_critical || previous == Some(StorageLevel::Low);
    if held(CRITICAL_BYTES, was_critical) {
        StorageLevel::Critical
    } else if held(LOW_BYTES, was_low) {
        StorageLevel::Low
    } else {
        StorageLevel::Ok
    }
}

pub fn gib_text(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / GIB as f64)
}

pub fn refusal(
    machine: &str,
    storage: &MachineStorage,
    what: StorageUse,
) -> Result<(), BackendError> {
    if storage.level != StorageLevel::Critical {
        return Ok(());
    }
    let (free, needs) = (
        gib_text(storage.available_bytes),
        gib_text(storage.critical_bytes),
    );
    Err(capacity::refused(format!(
        "Disk full on {machine}: {free} free, Minicode needs {needs} to {what} \
         (storage_critical={needs}, free={free}). Free space, for example the build output \
         in ~/.minicode/worktrees/<project>/<worktree>/target, then retry.",
        what = what.needs(),
    )))
}

#[derive(Clone)]
pub struct Storage {
    inner: Arc<Inner>,
}

struct Inner {
    machine: String,
    source: Option<Arc<dyn FreeSpace>>,
    state: watch::Sender<Option<MachineStorage>>,
    reading: Mutex<Reading>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    NotYet,
    Level(StorageLevel),
    Unreadable,
}

impl Storage {
    pub fn new(machine: String, source: Arc<dyn FreeSpace>) -> Storage {
        let storage = Storage::with_source(machine, Some(source));
        storage.sample();
        storage
    }

    pub fn unmeasured() -> Storage {
        Storage::with_source(String::new(), None)
    }

    fn with_source(machine: String, source: Option<Arc<dyn FreeSpace>>) -> Storage {
        Storage {
            inner: Arc::new(Inner {
                machine,
                source,
                state: watch::Sender::new(None),
                reading: Mutex::new(Reading::NotYet),
            }),
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<Option<MachineStorage>> {
        self.inner.state.subscribe()
    }

    pub fn current(&self) -> Option<MachineStorage> {
        *self.inner.state.borrow()
    }

    pub fn sample(&self) -> Option<MachineStorage> {
        let source = self.inner.source.as_ref()?;
        let mut reading = self
            .inner
            .reading
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let next = match source.read() {
            Ok(space) => {
                let previous = match *reading {
                    Reading::Level(level) => Some(level),
                    Reading::NotYet | Reading::Unreadable => None,
                };
                let level = level(previous, space.available);
                if previous != Some(level) {
                    tracing::info!(
                        event = "storage.level",
                        subsystem = "storage",
                        level = ?level,
                        available_bytes = space.available,
                        "the home volume has {} free",
                        gib_text(space.available)
                    );
                }
                *reading = Reading::Level(level);
                Some(MachineStorage {
                    level,
                    available_bytes: space.available / SHOWN_STEP * SHOWN_STEP,
                    total_bytes: space.total / SHOWN_STEP * SHOWN_STEP,
                    low_bytes: LOW_BYTES,
                    critical_bytes: CRITICAL_BYTES,
                })
            }
            Err(error) => {
                if *reading != Reading::Unreadable {
                    tracing::warn!(
                        event = "storage.sample",
                        subsystem = "storage",
                        outcome = "error",
                        error_kind = %error.cause(),
                        "cannot read the free space of the home volume, so its level is unknown: {error}"
                    );
                }
                *reading = Reading::Unreadable;
                None
            }
        };
        self.inner.state.send_if_modified(|current| {
            let changed = *current != next;
            *current = next;
            changed
        });
        next
    }

    pub fn admit(&self, what: StorageUse) -> Result<(), BackendError> {
        match self.sample() {
            Some(storage) => refusal(&self.inner.machine, &storage, what),
            None => Ok(()),
        }
    }

    pub fn explained(&self, mut error: BackendError) -> BackendError {
        if error.reason.as_deref() != Some(capacity::STORAGE_FULL) {
            return error;
        }
        if let Some(storage) = self.sighted() {
            error.message = format!(
                "Disk full on {}: {} free of {}. {}. Free space, then retry.",
                self.inner.machine,
                gib_text(storage.available_bytes),
                gib_text(storage.total_bytes),
                error.message
            );
        }
        error
    }

    pub fn sighted(&self) -> Option<MachineStorage> {
        let source = self.inner.source.as_ref()?;
        source.forget_estimates();
        *self
            .inner
            .reading
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Reading::Level(StorageLevel::Critical);
        self.sample()
    }

    pub async fn run(self, stop: CancellationToken) {
        if self.inner.source.is_none() {
            return;
        }
        let mut sightings = capacity::sightings();
        loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => return,
                () = tokio::time::sleep(SAMPLE_EVERY) => {
                    self.sample();
                }
                changed = sightings.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    self.sighted();
                }
            }
        }
    }
}

pub struct HomeVolume {
    home: PathBuf,
    purgeable: Mutex<Option<(Instant, u64)>>,
    purgeable_unreadable: AtomicBool,
}

impl HomeVolume {
    pub fn new(home: PathBuf) -> HomeVolume {
        HomeVolume {
            home,
            purgeable: Mutex::new(None),
            purgeable_unreadable: AtomicBool::new(false),
        }
    }

    fn purgeable(&self) -> u64 {
        let mut cached = self
            .purgeable
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((read_at, bytes)) = *cached
            && read_at.elapsed() < PURGEABLE_REFRESH
        {
            return bytes;
        }
        let bytes = match minicode_platform::disk_purgeable(&self.home) {
            Ok(bytes) => {
                self.purgeable_unreadable.store(false, Ordering::Relaxed);
                bytes
            }
            Err(error) => {
                if !self.purgeable_unreadable.swap(true, Ordering::Relaxed) {
                    tracing::warn!(
                        event = "storage.sample",
                        subsystem = "storage",
                        outcome = "error",
                        error_kind = %error.cause(),
                        "cannot read the home volume's purgeable space, so only its free space counts: {error}"
                    );
                }
                0
            }
        };
        *cached = Some((Instant::now(), bytes));
        bytes
    }
}

impl FreeSpace for HomeVolume {
    fn read(&self) -> io::Result<Space> {
        let (total, available) = minicode_platform::disk_usage(&self.home)?;
        Ok(Space {
            total,
            available: available.saturating_add(self.purgeable()).min(total),
        })
    }

    fn forget_estimates(&self) {
        *self
            .purgeable
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }
}

pub const SYNTHETIC_SPACE_FILE: &str = "free-space";

pub struct SyntheticVolume {
    file: PathBuf,
}

impl SyntheticVolume {
    pub fn in_test_root() -> Result<SyntheticVolume, BackendError> {
        let root = minicode_kernel::testing::test_root().map_err(|error| {
            BackendError::new(
                minicode_kernel::error::ErrorCode::Internal,
                format!("a synthetic volume needs the test root: {error}"),
            )
        })?;
        Ok(SyntheticVolume {
            file: root.join(SYNTHETIC_SPACE_FILE),
        })
    }
}

impl FreeSpace for SyntheticVolume {
    fn read(&self) -> io::Result<Space> {
        let text = match std::fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Space {
                    total: 1024 * GIB,
                    available: 512 * GIB,
                });
            }
            Err(error) => return Err(error),
        };
        let unreadable = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{} must hold `<available> <total>` in bytes",
                    self.file.display()
                ),
            )
        };
        let mut numbers = text.split_whitespace().map(str::parse::<u64>);
        match (numbers.next(), numbers.next()) {
            (Some(Ok(available)), Some(Ok(total))) => Ok(Space { total, available }),
            _ => Err(unreadable()),
        }
    }

    fn forget_estimates(&self) {}
}

#[cfg(test)]
mod tests;

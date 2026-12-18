use std::sync::atomic::{AtomicU64, Ordering};

use minicode_kernel::error::ErrorCode;

use super::*;

const MIB: u64 = 1 << 20;

struct FakeVolume {
    available: AtomicU64,
}

const UNREADABLE: u64 = u64::MAX;

impl FakeVolume {
    fn new(available: u64) -> Arc<FakeVolume> {
        Arc::new(FakeVolume {
            available: AtomicU64::new(available),
        })
    }

    fn set(&self, available: u64) {
        self.available.store(available, Ordering::SeqCst);
    }
}

impl FreeSpace for FakeVolume {
    fn read(&self) -> io::Result<Space> {
        match self.available.load(Ordering::SeqCst) {
            UNREADABLE => Err(io::Error::other("synthetic unreadable volume")),
            available => Ok(Space {
                total: 926 * GIB + 300 * MIB,
                available,
            }),
        }
    }

    fn forget_estimates(&self) {}
}

struct PurgeableVolume {
    free: AtomicU64,
    purgeable: AtomicU64,
    cached_purgeable: Mutex<Option<u64>>,
}

impl PurgeableVolume {
    fn new(free: u64, purgeable: u64) -> Arc<PurgeableVolume> {
        Arc::new(PurgeableVolume {
            free: AtomicU64::new(free),
            purgeable: AtomicU64::new(purgeable),
            cached_purgeable: Mutex::new(None),
        })
    }
}

impl FreeSpace for PurgeableVolume {
    fn read(&self) -> io::Result<Space> {
        let mut cached = self.cached_purgeable.lock().unwrap();
        let purgeable = *cached.get_or_insert(self.purgeable.load(Ordering::SeqCst));
        Ok(Space {
            total: 926 * GIB,
            available: self.free.load(Ordering::SeqCst) + purgeable,
        })
    }

    fn forget_estimates(&self) {
        *self.cached_purgeable.lock().unwrap() = None;
    }
}

#[test]
fn thresholds_are_25_gib_low_and_2_gib_critical_with_ten_percent_hysteresis() {
    assert_eq!((LOW_BYTES, CRITICAL_BYTES), (25 * GIB, 2 * GIB));
    let cases = [
        (None, 30 * GIB, StorageLevel::Ok),
        (None, 25 * GIB, StorageLevel::Ok),
        (None, 25 * GIB - 1, StorageLevel::Low),
        (None, 2 * GIB, StorageLevel::Low),
        (None, 2 * GIB - 1, StorageLevel::Critical),
        (
            Some(StorageLevel::Critical),
            2 * GIB + 200 * MIB,
            StorageLevel::Critical,
        ),
        (
            Some(StorageLevel::Critical),
            2 * GIB + GIB / 5 + 1,
            StorageLevel::Low,
        ),
        (Some(StorageLevel::Critical), 27 * GIB, StorageLevel::Low),
        (Some(StorageLevel::Low), 27 * GIB, StorageLevel::Low),
        (
            Some(StorageLevel::Low),
            25 * GIB + 25 * GIB / 10,
            StorageLevel::Ok,
        ),
        (Some(StorageLevel::Low), 2 * GIB + MIB, StorageLevel::Low),
        (Some(StorageLevel::Ok), 26 * GIB, StorageLevel::Ok),
        (Some(StorageLevel::Ok), GIB, StorageLevel::Critical),
    ];
    for (previous, available, expected) in cases {
        assert_eq!(
            level(previous, available),
            expected,
            "{previous:?} with {available} bytes free"
        );
    }
}

#[test]
fn the_state_follows_the_volume_rounded_down_to_64_mib() {
    let volume = FakeVolume::new(40 * GIB);
    let storage = Storage::new("desk".to_owned(), volume.clone());
    let mut changes = storage.subscribe();
    assert_eq!(
        *changes.borrow_and_update(),
        Some(MachineStorage {
            level: StorageLevel::Ok,
            available_bytes: 40 * GIB / SHOWN_STEP * SHOWN_STEP,
            total_bytes: (926 * GIB + 300 * MIB) / SHOWN_STEP * SHOWN_STEP,
            low_bytes: LOW_BYTES,
            critical_bytes: CRITICAL_BYTES,
        })
    );
    volume.set(40 * GIB + MIB);
    storage.sample();
    assert!(
        !changes.has_changed().unwrap(),
        "a change under 64 MiB was sent"
    );

    volume.set(GIB + 450 * MIB);
    let critical = storage.sample().unwrap();
    assert_eq!(
        (critical.level, critical.available_bytes),
        (StorageLevel::Critical, GIB + 448 * MIB)
    );
    volume.set(2 * GIB + 100 * MIB);
    assert_eq!(storage.sample().unwrap().level, StorageLevel::Critical);
    volume.set(3 * GIB);
    assert_eq!(storage.sample().unwrap().level, StorageLevel::Low);
    volume.set(28 * GIB);
    assert_eq!(storage.sample().unwrap().level, StorageLevel::Ok);
}

#[test]
fn unreadable_space_reports_no_level_and_refuses_nothing() {
    let volume = FakeVolume::new(UNREADABLE);
    let storage = Storage::new("desk".to_owned(), volume.clone());
    assert_eq!(storage.current(), None);
    assert!(storage.admit(StorageUse::Worktree).is_ok());
    volume.set(GIB);
    assert_eq!(storage.sample().unwrap().level, StorageLevel::Critical);
    volume.set(UNREADABLE);
    assert_eq!(storage.sample(), None);
    assert_eq!(storage.current(), None);
}

#[test]
fn a_critical_disk_refuses_each_use_with_one_typed_error_naming_the_limit_and_the_ask() {
    let volume = FakeVolume::new(30 * GIB);
    let storage = Storage::new("desk".to_owned(), volume.clone());
    for what in [
        StorageUse::Worktree,
        StorageUse::AutomationRun,
        StorageUse::AgentSession,
    ] {
        assert!(storage.admit(what).is_ok());
    }
    volume.set(10 * GIB);
    assert!(
        storage.admit(StorageUse::Worktree).is_ok(),
        "low still admits"
    );

    volume.set(GIB + 450 * MIB);
    let refused = |what| storage.admit(what).unwrap_err();
    let worktree = refused(StorageUse::Worktree);
    assert_eq!(
        (worktree.code, worktree.reason.as_deref()),
        (ErrorCode::Unavailable, Some("storage_full"))
    );
    assert_eq!(
        worktree.message,
        "Disk full on desk: 1.4 GiB free, Minicode needs 2.0 GiB to create worktrees \
         (storage_critical=2.0 GiB, free=1.4 GiB). Free space, for example the build output in \
         ~/.minicode/worktrees/<project>/<worktree>/target, then retry."
    );
    for (what, needs) in [
        (StorageUse::AutomationRun, "to start automation runs"),
        (StorageUse::AgentSession, "to start agent sessions"),
    ] {
        let error = refused(what);
        assert_eq!(error.reason.as_deref(), Some("storage_full"));
        assert!(error.message.contains(needs), "{}", error.message);
    }

    volume.set(3 * GIB);
    assert!(
        storage.admit(StorageUse::Worktree).is_ok(),
        "freed space admits again"
    );
}

#[test]
fn an_unmeasured_gate_reports_nothing_and_admits_everything() {
    let storage = Storage::unmeasured();
    assert_eq!(storage.sample(), None);
    assert!(storage.admit(StorageUse::AgentSession).is_ok());
}

#[tokio::test(start_paused = true)]
async fn the_volume_is_read_every_ten_seconds_and_at_once_after_a_storage_full_error() {
    let volume = FakeVolume::new(30 * GIB);
    let storage = Storage::new("desk".to_owned(), volume.clone());
    let mut changes = storage.subscribe();
    changes.borrow_and_update();
    let stop = CancellationToken::new();
    let running = tokio::spawn(storage.clone().run(stop.clone()));
    tokio::task::yield_now().await;

    volume.set(10 * GIB);
    tokio::time::advance(SAMPLE_EVERY - Duration::from_millis(1)).await;
    tokio::task::yield_now().await;
    assert!(!changes.has_changed().unwrap(), "read before ten seconds");
    tokio::time::advance(Duration::from_millis(1)).await;
    changes.changed().await.unwrap();
    assert_eq!(
        changes.borrow_and_update().unwrap().level,
        StorageLevel::Low
    );

    volume.set(GIB);
    capacity::storage_full("cannot write");
    changes.changed().await.unwrap();
    assert_eq!(
        changes.borrow_and_update().unwrap().level,
        StorageLevel::Critical
    );

    stop.cancel();
    running.await.unwrap();
}

#[test]
fn a_seen_full_disk_stays_critical_until_a_fresh_purgeable_read_shows_recovery() {
    let volume = PurgeableVolume::new(10 * GIB, 30 * GIB);
    let storage = Storage::new("desk".to_owned(), volume.clone());
    assert_eq!(storage.current().unwrap().level, StorageLevel::Ok);

    volume.free.store(0, Ordering::SeqCst);
    volume.purgeable.store(GIB, Ordering::SeqCst);
    assert_eq!(
        storage.sample().unwrap().level,
        StorageLevel::Ok,
        "the cached purgeable figure still hides the full disk"
    );
    assert_eq!(storage.sighted().unwrap().level, StorageLevel::Critical);
    assert!(storage.admit(StorageUse::Worktree).is_err());

    volume.free.store(GIB + GIB / 10, Ordering::SeqCst);
    assert_eq!(
        storage.sample().unwrap().level,
        StorageLevel::Critical,
        "2.1 GiB is past the threshold but not its hysteresis"
    );
    volume.free.store(2 * GIB, Ordering::SeqCst);
    assert_eq!(storage.sample().unwrap().level, StorageLevel::Low);
}

#[test]
fn a_sighting_with_space_actually_free_leaves_critical_at_once() {
    let volume = PurgeableVolume::new(40 * GIB, 0);
    let storage = Storage::new("desk".to_owned(), volume.clone());
    assert_eq!(storage.sighted().unwrap().level, StorageLevel::Ok);
}

#[test]
fn a_remote_machines_refusal_names_it_and_is_not_a_local_sighting() {
    let mut sightings = capacity::sightings();
    sightings.borrow_and_update();
    let there = MachineStorage {
        level: StorageLevel::Critical,
        available_bytes: GIB,
        total_bytes: 926 * GIB,
        low_bytes: LOW_BYTES,
        critical_bytes: CRITICAL_BYTES,
    };
    let error = refusal("box", &there, StorageUse::AutomationRun).unwrap_err();
    assert!(
        error.message.starts_with(
            "Disk full on box: 1.0 GiB free, Minicode needs 2.0 GiB to start automation runs"
        ),
        "{}",
        error.message
    );
    assert!(!sightings.has_changed().unwrap());
    let fine = MachineStorage {
        level: StorageLevel::Low,
        ..there
    };
    assert!(refusal("box", &fine, StorageUse::AutomationRun).is_ok());
}

#[test]
fn a_full_write_is_explained_with_the_free_space_and_other_errors_pass_through() {
    let volume = FakeVolume::new(GIB);
    let storage = Storage::new("desk".to_owned(), volume.clone());
    let full = storage.explained(capacity::storage_full("cannot write /data/blobs/a"));
    assert_eq!(full.reason.as_deref(), Some("storage_full"));
    assert_eq!(
        full.message,
        "Disk full on desk: 1.0 GiB free of 926.2 GiB. cannot write /data/blobs/a. Free space, \
         then retry."
    );
    let other = storage.explained(BackendError::new(ErrorCode::Internal, "cannot open"));
    assert_eq!(other.message, "cannot open");
}

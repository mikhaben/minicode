use minicode_kernel::LogCause;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rusqlite::OptionalExtension;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use minicode_kernel::ClientId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_platform::store::{Store, StoreError};

const RESERVATION_KEY: &str = "updateReservation";

const RESERVE_AFTER_COUNT: &str = "fence.reserve.after_count";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct WorkKind(&'static str);

impl WorkKind {
    pub const fn new(name: &'static str) -> WorkKind {
        WorkKind(name)
    }

    pub fn as_str(self) -> &'static str {
        self.0
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkCounts {
    counts: BTreeMap<WorkKind, u32>,
}

impl WorkCounts {
    pub fn get(&self, kind: WorkKind) -> u32 {
        self.counts.get(&kind).copied().unwrap_or(0)
    }

    pub fn total(&self) -> u32 {
        self.counts.values().sum()
    }

    pub fn iter(&self) -> impl Iterator<Item = (WorkKind, u32)> + '_ {
        self.counts.iter().map(|(kind, count)| (*kind, *count))
    }

    fn add_one(&mut self, kind: WorkKind) {
        *self.counts.entry(kind).or_insert(0) += 1;
    }

    fn raise(&mut self, kind: WorkKind, at_least: u32) {
        if at_least == 0 {
            return;
        }
        let count = self.counts.entry(kind).or_insert(0);
        *count = (*count).max(at_least);
    }
}

pub type Floor = fn(&rusqlite::Connection) -> Result<u32, StoreError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReserveOutcome {
    Reserved,
    Declined {
        reason: DeclineReason,
        running: WorkCounts,
        holders: Vec<(WorkKind, String)>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclineReason {
    RunningWork,
    AlreadyReserved,
}

impl DeclineReason {
    pub fn as_str(self) -> &'static str {
        match self {
            DeclineReason::RunningWork => "running_work",
            DeclineReason::AlreadyReserved => "already_reserved",
        }
    }
}

pub struct ReservationHolder {
    pub client: ClientId,
    pub connection: u64,
    pub gone: CancellationToken,
}

struct Held {
    client: ClientId,
    connection: u64,
    generation: u64,
    stopping: bool,
}

#[derive(Clone)]
pub struct WorkFence {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    gate: tokio::sync::Mutex<bool>,
    leases: Mutex<Leases>,
    floors: Mutex<BTreeMap<WorkKind, Floor>>,
    changes: watch::Sender<()>,
    holder: Mutex<(Option<Held>, u64)>,
}

#[derive(Default)]
struct Leases {
    next_id: u64,
    live: HashMap<u64, (WorkKind, String)>,
}

impl Inner {
    fn leases(&self) -> MutexGuard<'_, Leases> {
        self.leases.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        self.changes.send_replace(());
    }

    fn holder(&self) -> MutexGuard<'_, (Option<Held>, u64)> {
        self.holder.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl WorkFence {
    pub async fn open(store: Store) -> Result<WorkFence, BackendError> {
        let reserved = store
            .read(|conn| Ok(reservation(conn)?.is_some()))
            .await
            .map_err(store_error)?;
        Ok(WorkFence {
            inner: Arc::new(Inner {
                store,
                gate: tokio::sync::Mutex::new(reserved),
                leases: Mutex::new(Leases::default()),
                floors: Mutex::new(BTreeMap::new()),
                changes: watch::Sender::new(()),
                holder: Mutex::new((None, 0)),
            }),
        })
    }

    pub async fn admit(&self, kind: WorkKind, label: &str) -> Result<WorkLease, BackendError> {
        let reserved = self.inner.gate.lock().await;
        if *reserved {
            return Err(reserved_error());
        }
        Ok(self.insert(kind, label))
    }

    pub async fn lease_admitted(&self, kind: WorkKind, label: &str) -> WorkLease {
        self.insert(kind, label)
    }

    pub async fn running(&self) -> Result<WorkCounts, BackendError> {
        let leases = self.lease_counts();
        let floors = self.floors();
        if floors.is_empty() {
            return Ok(leases);
        }
        self.inner
            .store
            .read(move |conn| with_floors(leases, &floors, conn))
            .await
            .map_err(store_error)
    }

    pub async fn reserved(&self) -> bool {
        *self.inner.gate.lock().await
    }

    pub fn changes(&self) -> watch::Receiver<()> {
        self.inner.changes.subscribe()
    }

    pub fn add_floor(&self, kind: WorkKind, floor: Floor, mut ticks: watch::Receiver<()>) {
        {
            let mut floors = self
                .inner
                .floors
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(
                floors.insert(kind, floor).is_none(),
                "a floor for {} work is registered twice",
                kind.as_str()
            );
        }
        let inner = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            while ticks.changed().await.is_ok() {
                let Some(inner) = inner.upgrade() else {
                    return;
                };
                inner.changed();
            }
        });
    }

    pub async fn reserve(&self, build_id: &str) -> Result<ReserveOutcome, BackendError> {
        self.reserve_for(build_id, None).await
    }

    pub async fn reserve_held(
        &self,
        build_id: &str,
        holder: ReservationHolder,
    ) -> Result<ReserveOutcome, BackendError> {
        self.reserve_for(build_id, Some(holder)).await
    }

    pub fn keep_through_stop(&self, connection: u64) {
        if let (Some(held), _) = &mut *self.inner.holder()
            && held.connection == connection
        {
            held.stopping = true;
        }
    }

    async fn reserve_for(
        &self,
        build_id: &str,
        holder: Option<ReservationHolder>,
    ) -> Result<ReserveOutcome, BackendError> {
        let mut reserved = self.inner.gate.lock().await;
        let leases = self.lease_counts();
        let holders = self.holders();
        let floors = self.floors();
        let build_id = build_id.to_owned();
        let outcome = self
            .inner
            .store
            .write(move |tx| {
                let running = with_floors(leases, &floors, tx)?;
                testing::pause(RESERVE_AFTER_COUNT);
                if running.total() > 0 {
                    return Ok(ReserveOutcome::Declined {
                        reason: DeclineReason::RunningWork,
                        running,
                        holders,
                    });
                }
                if reservation(tx)?.is_some() {
                    return Ok(ReserveOutcome::Declined {
                        reason: DeclineReason::AlreadyReserved,
                        running,
                        holders,
                    });
                }
                tx.execute(
                    "INSERT INTO metadata (key, value) VALUES (?1, ?2)",
                    [RESERVATION_KEY, build_id.as_str()],
                )?;
                Ok(ReserveOutcome::Reserved)
            })
            .await
            .map_err(store_error)?;
        if outcome == ReserveOutcome::Reserved {
            *reserved = true;
            if let Some(holder) = holder {
                self.hold(holder);
            }
            self.inner.changed();
        }
        let kinds = match &outcome {
            ReserveOutcome::Reserved => String::new(),
            ReserveOutcome::Declined { running, .. } => running
                .iter()
                .map(|(kind, count)| format!("{}:{count}", kind.as_str()))
                .collect::<Vec<_>>()
                .join(","),
        };
        tracing::info!(
            event = "fence.reserve",
            subsystem = "fence",
            outcome = match &outcome {
                ReserveOutcome::Reserved => "reserved",
                ReserveOutcome::Declined { reason, .. } => reason.as_str(),
            },
            kinds,
            "update reservation"
        );
        Ok(outcome)
    }

    fn hold(&self, holder: ReservationHolder) {
        let ReservationHolder {
            client,
            connection,
            gone,
        } = holder;
        let generation = {
            let mut held = self.inner.holder();
            held.1 += 1;
            let generation = held.1;
            held.0 = Some(Held {
                client,
                connection,
                generation,
                stopping: false,
            });
            generation
        };
        let inner = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            gone.cancelled().await;
            let Some(inner) = inner.upgrade() else {
                return;
            };
            WorkFence { inner }.release_departed(generation).await;
        });
    }

    async fn release_departed(&self, generation: u64) {
        let mut reserved = self.inner.gate.lock().await;
        let client = match &self.inner.holder().0 {
            Some(held) if held.generation == generation && !held.stopping => held.client.clone(),
            _ => return,
        };
        tracing::info!(
            event = "fence.holder_departed",
            subsystem = "fence",
            client = %client,
            "the connection that reserved the update closed without asking backend.stop"
        );
        if let Err(error) = self.release_under(&mut reserved).await {
            tracing::error!(
                error_kind = %error.cause(),
                event = "fence.release",
                subsystem = "fence",
                outcome = "error",
                "cannot release the update reservation of a departed connection: {}",
                error.message
            );
        }
    }

    pub async fn release(&self) -> Result<(), BackendError> {
        let mut reserved = self.inner.gate.lock().await;
        self.release_under(&mut reserved).await
    }

    async fn release_under(&self, reserved: &mut bool) -> Result<(), BackendError> {
        self.inner
            .store
            .write(|tx| {
                tx.execute("DELETE FROM metadata WHERE key = ?1", [RESERVATION_KEY])?;
                Ok(())
            })
            .await
            .map_err(store_error)?;
        self.inner.holder().0 = None;
        if std::mem::replace(reserved, false) {
            self.inner.changed();
        }
        tracing::info!(
            event = "fence.release",
            subsystem = "fence",
            outcome = "released",
            "update reservation released"
        );
        Ok(())
    }

    fn insert(&self, kind: WorkKind, label: &str) -> WorkLease {
        let id = {
            let mut leases = self.inner.leases();
            leases.next_id += 1;
            let id = leases.next_id;
            leases.live.insert(id, (kind, label.to_owned()));
            id
        };
        self.inner.changed();
        tracing::debug!(
            event = "fence.lease",
            subsystem = "fence",
            kind = kind.as_str(),
            label,
            "work admitted"
        );
        WorkLease {
            inner: Arc::clone(&self.inner),
            id,
        }
    }

    fn lease_counts(&self) -> WorkCounts {
        let mut counts = WorkCounts::default();
        for (kind, _) in self.inner.leases().live.values() {
            counts.add_one(*kind);
        }
        counts
    }

    fn holders(&self) -> Vec<(WorkKind, String)> {
        let leases = self.inner.leases();
        let mut live: Vec<_> = leases.live.iter().collect();
        live.sort_by_key(|(id, _)| **id);
        live.into_iter().map(|(_, held)| held.clone()).collect()
    }

    fn floors(&self) -> Vec<(WorkKind, Floor)> {
        let floors = self
            .inner
            .floors
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        floors.iter().map(|(kind, floor)| (*kind, *floor)).collect()
    }
}

pub struct WorkLease {
    inner: Arc<Inner>,
    id: u64,
}

impl WorkLease {
    pub fn release(&self) {
        let released = self.inner.leases().live.remove(&self.id).is_some();
        if released {
            self.inner.changed();
        }
    }
}

impl Drop for WorkLease {
    fn drop(&mut self) {
        self.release();
    }
}

pub fn assert_not_reserved(tx: &rusqlite::Connection) -> Result<(), BackendError> {
    match reservation(tx) {
        Ok(None) => Ok(()),
        Ok(Some(_)) => Err(reserved_error()),
        Err(error) => Err(store_error(error)),
    }
}

fn reservation(conn: &rusqlite::Connection) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT value FROM metadata WHERE key = ?1",
            [RESERVATION_KEY],
            |row| row.get(0),
        )
        .optional()?)
}

fn with_floors(
    mut counts: WorkCounts,
    floors: &[(WorkKind, Floor)],
    conn: &rusqlite::Connection,
) -> Result<WorkCounts, StoreError> {
    for (kind, floor) in floors {
        counts.raise(*kind, floor(conn)?);
    }
    Ok(counts)
}

fn reserved_error() -> BackendError {
    BackendError::new(
        ErrorCode::Busy,
        "the backend update is reserved; new work starts once it is released",
    )
    .with_reason("update_reserved")
}

fn store_error(error: StoreError) -> BackendError {
    error.internal("the work fence cannot use the store")
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::pin::pin;
    use std::time::{Duration, Instant};

    use futures::FutureExt;

    use super::*;
    use crate::backend::SCHEMA;

    const BUILD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    const SESSION: WorkKind = WorkKind::new("session");
    const TERMINAL: WorkKind = WorkKind::new("terminal");
    const TEXT_RUN: WorkKind = WorkKind::new("textRun");
    const ACCOUNT_OPERATION: WorkKind = WorkKind::new("accountOperation");
    const ACCOUNT_REFRESH: WorkKind = WorkKind::new("accountRefresh");
    const AUTOMATION_LAUNCH: WorkKind = WorkKind::new("automationLaunch");

    const KINDS: [WorkKind; 6] = [
        SESSION,
        TERMINAL,
        TEXT_RUN,
        ACCOUNT_OPERATION,
        ACCOUNT_REFRESH,
        AUTOMATION_LAUNCH,
    ];

    const PROBE: &str = "MINICODE_FENCE_PROBE";

    const WAIT: Duration = Duration::from_secs(10);

    async fn fence_in(dir: &Path) -> WorkFence {
        let store = Store::open(
            &dir.join("host.db"),
            &[minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap();
        WorkFence::open(store).await.unwrap()
    }

    fn assert_reserved_error(result: Result<WorkLease, BackendError>) {
        let error = result.err().expect("the admission went through");
        assert_eq!(error.code, ErrorCode::Busy);
        assert_eq!(error.reason.as_deref(), Some("update_reserved"));
    }

    fn running_work(total_of: WorkKind, label: &str) -> ReserveOutcome {
        let mut running = WorkCounts::default();
        running.add_one(total_of);
        ReserveOutcome::Declined {
            reason: DeclineReason::RunningWork,
            running,
            holders: vec![(total_of, label.to_owned())],
        }
    }

    #[tokio::test]
    async fn refuses_a_reservation_while_work_runs_and_releases_each_lease_once() {
        for kind in KINDS {
            let dir = tempfile::tempdir().unwrap();
            let fence = fence_in(dir.path()).await;
            let lease = fence.admit(kind, "test").await.unwrap();
            assert_eq!(fence.running().await.unwrap().get(kind), 1, "{kind:?}");
            assert_eq!(
                fence.reserve(BUILD).await.unwrap(),
                running_work(kind, "test")
            );

            lease.release();
            lease.release();
            drop(lease);
            assert_eq!(fence.running().await.unwrap().total(), 0, "{kind:?}");
            assert_eq!(
                fence.reserve(BUILD).await.unwrap(),
                ReserveOutcome::Reserved
            );
            assert_reserved_error(fence.admit(kind, "blocked").await);
            assert_eq!(fence.running().await.unwrap().total(), 0, "{kind:?}");
        }
    }

    #[tokio::test]
    async fn an_admission_first_declines_the_reservation() {
        let dir = tempfile::tempdir().unwrap();
        let fence = fence_in(dir.path()).await;
        let _lease = fence.admit(ACCOUNT_REFRESH, "refresh").await.unwrap();
        let outcome = fence.reserve(BUILD).await.unwrap();
        assert_eq!(outcome, running_work(ACCOUNT_REFRESH, "refresh"));
        let ReserveOutcome::Declined { running, .. } = outcome else {
            unreachable!()
        };
        assert_eq!(running.total(), 1);
    }

    #[tokio::test]
    async fn a_declined_reservation_names_each_live_lease_in_admission_order() {
        let dir = tempfile::tempdir().unwrap();
        let fence = fence_in(dir.path()).await;
        let _terminal = fence.admit(TERMINAL, "t").await.unwrap();
        let review = fence.admit(SESSION, "review").await.unwrap();
        let _build = fence.admit(SESSION, "build").await.unwrap();
        let ReserveOutcome::Declined { holders, .. } = fence.reserve(BUILD).await.unwrap() else {
            panic!("the reservation went through while work ran");
        };
        assert_eq!(
            holders,
            [
                (TERMINAL, "t".to_owned()),
                (SESSION, "review".to_owned()),
                (SESSION, "build".to_owned()),
            ]
        );

        drop(review);
        let ReserveOutcome::Declined { holders, .. } = fence.reserve(BUILD).await.unwrap() else {
            panic!("the reservation went through while work ran");
        };
        assert_eq!(
            holders,
            [(TERMINAL, "t".to_owned()), (SESSION, "build".to_owned())]
        );
    }

    #[test]
    fn a_reservation_first_refuses_the_admission_that_waits_for_it() {
        if std::env::var_os(PROBE).is_none() {
            return run_paused("a_reservation_first_refuses_the_admission_that_waits_for_it");
        }
        let root = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let fence = fence_in(&root).await;
            let reserving = tokio::spawn({
                let fence = fence.clone();
                async move { fence.reserve(BUILD).await }
            });
            wait_for_pause(&root).await;

            let mut admit = pin!(fence.admit(TEXT_RUN, "blocked"));
            let first = (&mut admit).now_or_never();
            std::fs::write(
                root.join("pause")
                    .join(format!("{RESERVE_AFTER_COUNT}.release")),
                b"",
            )
            .unwrap();
            assert_eq!(reserving.await.unwrap().unwrap(), ReserveOutcome::Reserved);
            let admitted = match first {
                Some(admitted) => admitted,
                None => admit.await,
            };
            assert_reserved_error(admitted);
            assert_eq!(fence.running().await.unwrap().total(), 0);
        });
    }

    #[tokio::test]
    async fn releasing_the_reservation_lets_work_start_again() {
        let dir = tempfile::tempdir().unwrap();
        let fence = fence_in(dir.path()).await;
        assert_eq!(
            fence.reserve(BUILD).await.unwrap(),
            ReserveOutcome::Reserved
        );
        assert_eq!(
            fence.reserve(BUILD).await.unwrap(),
            ReserveOutcome::Declined {
                reason: DeclineReason::AlreadyReserved,
                running: WorkCounts::default(),
                holders: Vec::new(),
            }
        );
        fence.release().await.unwrap();
        let _lease = fence.admit(TERMINAL, "terminal").await.unwrap();
    }

    #[tokio::test]
    async fn a_reservation_outlives_the_fence_that_made_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            &dir.path().join("host.db"),
            &[minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap();
        let fence = WorkFence::open(store.clone()).await.unwrap();
        assert_eq!(
            fence.reserve(BUILD).await.unwrap(),
            ReserveOutcome::Reserved
        );
        drop(fence);
        let reopened = WorkFence::open(store).await.unwrap();
        assert_reserved_error(reopened.admit(SESSION, "after restart").await);
    }

    fn two_running(_conn: &rusqlite::Connection) -> Result<u32, StoreError> {
        Ok(2)
    }

    #[tokio::test]
    async fn floors_bound_the_counts_and_admission_jobs_see_the_reservation() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            &dir.path().join("host.db"),
            &[minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap();
        let fence = WorkFence::open(store.clone()).await.unwrap();
        let (_ticks, ticks) = watch::channel(());
        fence.add_floor(SESSION, two_running, ticks);
        let _lease = fence.lease_admitted(SESSION, "turn").await;
        let running = fence.running().await.unwrap();
        assert_eq!((running.get(SESSION), running.total()), (2, 2));
        drop(_lease);

        let check = || store.write(|tx| Ok(assert_not_reserved(tx)));
        check().await.unwrap().unwrap();
        let fence_without_floor = WorkFence::open(store.clone()).await.unwrap();
        assert_eq!(
            fence_without_floor.reserve(BUILD).await.unwrap(),
            ReserveOutcome::Reserved
        );
        let error = check().await.unwrap().unwrap_err();
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Busy, Some("update_reserved"))
        );
        fence_without_floor.release().await.unwrap();
        check().await.unwrap().unwrap();
    }

    fn run_paused(test: &str) {
        let root = tempfile::tempdir().unwrap();
        let (_, module) = module_path!().split_once("::").unwrap();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([&format!("{module}::{test}"), "--exact"])
            .env_clear()
            .env("HOME", root.path())
            .env("MINICODE_TEST", "1")
            .env("MINICODE_TEST_ROOT", root.path())
            .env("MINICODE_TEST_PAUSE", RESERVE_AFTER_COUNT)
            .env(PROBE, "1");
        if let Some(run) = std::env::var_os("MINICODE_TEST_RUN") {
            command.env("MINICODE_TEST_RUN", run);
        }
        let output = command.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{test} failed in its paused process\n{stdout}\n{stderr}"
        );
    }

    async fn wait_for_pause(root: &Path) {
        let reached = root
            .join("pause")
            .join(format!("{RESERVE_AFTER_COUNT}.reached"));
        let deadline = Instant::now() + WAIT;
        while !reached.exists() {
            assert!(
                Instant::now() < deadline,
                "the reservation never reached {RESERVE_AFTER_COUNT}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

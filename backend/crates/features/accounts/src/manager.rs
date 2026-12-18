use minicode_kernel::LogCause;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use tokio::sync::{OwnedMutexGuard, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior, interval_at};
use tokio_util::sync::CancellationToken;

use minicode_platform::fs::{FileLock, LockError, ensure_private_dir};
use minicode_protocol::accounts::{CredentialManagerView, ManagerState};
use minicode_protocol::common::Namespace;

use super::env::AccountsEnv;
use super::error::AccountsError;
use super::lock;
use super::store::AccountStore;

const RETRY: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
pub struct AccountsLock(Arc<tokio::sync::Mutex<()>>);

pub struct AccountsGuard {
    _held: OwnedMutexGuard<()>,
}

impl AccountsLock {
    pub fn new() -> AccountsLock {
        AccountsLock::default()
    }

    pub(crate) async fn lock(&self) -> AccountsGuard {
        AccountsGuard {
            _held: Arc::clone(&self.0).lock_owned().await,
        }
    }

    pub(crate) fn try_lock(&self) -> Option<AccountsGuard> {
        Arc::clone(&self.0)
            .try_lock_owned()
            .ok()
            .map(|_held| AccountsGuard { _held })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ManagerStatus {
    Initializing,
    Managing,
    ManagedElsewhere {
        namespace: Option<String>,
        pid: Option<u32>,
    },
    Unmanaged,
}

impl ManagerStatus {
    pub(crate) fn view(&self) -> CredentialManagerView {
        let (status, namespace, pid) = match self {
            ManagerStatus::Initializing => (ManagerState::Initializing, None, None),
            ManagerStatus::Managing => (ManagerState::Managing, None, None),
            ManagerStatus::ManagedElsewhere { namespace, pid } => {
                (ManagerState::ManagedElsewhere, namespace.clone(), *pid)
            }
            ManagerStatus::Unmanaged => (ManagerState::Unmanaged, None, None),
        };
        CredentialManagerView {
            status,
            namespace,
            pid,
        }
    }
}

pub struct LockHeld<'a> {
    guard: &'a AccountsGuard,
}

impl LockHeld<'_> {
    pub(crate) fn guard(&self) -> &AccountsGuard {
        self.guard
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reconciled {
    Resolved,
    FencedUnreadable { places: Vec<String> },
}

pub trait Initialize: Send + Sync {
    fn initialize<'a>(
        &'a self,
        held: &'a LockHeld<'a>,
    ) -> BoxFuture<'a, Result<Reconciled, AccountsError>>;
}

#[derive(Clone)]
pub struct CredentialManager {
    inner: Arc<Inner>,
}

struct Inner {
    namespace: Namespace,
    lock_path: PathBuf,
    accounts: AccountsLock,
    store: AccountStore,
    initialize: Arc<dyn Initialize>,
    allowed: watch::Receiver<bool>,
    status: watch::Sender<ManagerStatus>,
    tenure: Mutex<String>,
    held: Mutex<Option<FileLock>>,
    stop: CancellationToken,
    retry: Mutex<Option<JoinHandle<()>>>,
}

impl CredentialManager {
    pub async fn start(
        env: &AccountsEnv,
        namespace: Namespace,
        accounts: AccountsLock,
        store: AccountStore,
        initialize: Arc<dyn Initialize>,
        allowed: watch::Receiver<bool>,
    ) -> Result<CredentialManager, AccountsError> {
        let manager = CredentialManager {
            inner: Arc::new(Inner {
                namespace,
                lock_path: env.manager_lock_path()?,
                accounts,
                store,
                initialize,
                allowed: allowed.clone(),
                status: watch::Sender::new(ManagerStatus::Unmanaged),
                tenure: Mutex::new(String::new()),
                held: Mutex::new(None),
                stop: CancellationToken::new(),
                retry: Mutex::new(None),
            }),
        };
        manager.attempt().await;
        let retry = tokio::spawn(manager.clone().retry(allowed));
        *lock(&manager.inner.retry) = Some(retry);
        Ok(manager)
    }

    pub(crate) fn status(&self) -> ManagerStatus {
        self.inner.status.borrow().clone()
    }

    pub(crate) fn maintenance_tenure(&self) -> Option<String> {
        (self.status() == ManagerStatus::Managing).then(|| lock(&self.inner.tenure).clone())
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<ManagerStatus> {
        self.inner.status.subscribe()
    }

    pub(crate) fn require(&self, _guard: &AccountsGuard) -> Result<(), AccountsError> {
        match self.status() {
            ManagerStatus::Managing => Ok(()),
            ManagerStatus::Initializing => Err(AccountsError::ManagerInitializing),
            ManagerStatus::ManagedElsewhere { namespace, pid } => {
                Err(AccountsError::ManagedElsewhere { namespace, pid })
            }
            ManagerStatus::Unmanaged => Err(AccountsError::Unmanaged),
        }
    }

    pub async fn stop(&self) {
        self.inner.stop.cancel();
        let retry = lock(&self.inner.retry).take();
        if let Some(retry) = retry {
            let _ = retry.await;
        }
        let _guard = self.inner.accounts.lock().await;
        if let Some(held) = lock(&self.inner.held).take() {
            held.release();
        }
        self.inner.status.send_replace(ManagerStatus::Unmanaged);
    }

    async fn retry(self, mut allowed: watch::Receiver<bool>) {
        let mut ticker = interval_at(Instant::now() + RETRY, RETRY);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut watching = true;
        loop {
            tokio::select! {
                () = self.inner.stop.cancelled() => return,
                _ = ticker.tick() => {}
                changed = allowed.changed(), if watching => match changed {
                    Ok(()) if !*allowed.borrow_and_update() => continue,
                    Ok(()) => {}
                    Err(_) => {
                        watching = false;
                        continue;
                    }
                },
            }
            self.attempt().await;
        }
    }

    async fn attempt(&self) {
        if self.status() == ManagerStatus::Managing {
            return;
        }
        let guard = self.inner.accounts.lock().await;
        if self.inner.stop.is_cancelled() {
            return;
        }
        if lock(&self.inner.held).is_some() {
            self.initialize(&guard).await;
            return;
        }
        let path = self.inner.lock_path.clone();
        if !*self.inner.allowed.borrow() {
            let observed = off_thread(move || observe(&path), || ManagerStatus::Unmanaged).await;
            self.inner.status.send_replace(observed);
            return;
        }
        let note = self.inner.namespace.as_str();
        let taken = off_thread(move || take(&path, note), || Err(ManagerStatus::Unmanaged)).await;
        match taken {
            Ok(held) => {
                *lock(&self.inner.held) = Some(held);
                self.inner.status.send_replace(ManagerStatus::Initializing);
                self.initialize(&guard).await;
            }
            Err(status) => {
                self.inner.status.send_replace(status);
            }
        }
    }

    async fn initialize(&self, guard: &AccountsGuard) {
        let held = LockHeld { guard };
        let prepared = match self.inner.initialize.initialize(&held).await {
            Ok(reconciled) => self
                .inner
                .store
                .discard_tracked()
                .await
                .map(|()| reconciled),
            Err(error) => Err(error),
        };
        match prepared {
            Ok(Reconciled::Resolved) => {}
            Ok(Reconciled::FencedUnreadable { places }) => tracing::warn!(
                event = "accounts.manager",
                subsystem = "accounts",
                outcome = "partial",
                "operations on unreadable places stay pending and fenced: {}",
                places.join(", ")
            ),
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "accounts.manager",
                    subsystem = "accounts",
                    outcome = "error",
                    "the credential manager isn't ready yet: {error}"
                );
                return;
            }
        }
        *lock(&self.inner.tenure) = uuid::Uuid::now_v7().to_string();
        self.inner.status.send_replace(ManagerStatus::Managing);
        tracing::info!(
            event = "accounts.manager",
            subsystem = "accounts",
            outcome = "ok",
            namespace = self.inner.namespace.as_str(),
            "this daemon manages provider credentials"
        );
    }
}

fn take(path: &std::path::Path, namespace: &str) -> Result<FileLock, ManagerStatus> {
    if let Some(folder) = path.parent()
        && let Err(error) = ensure_private_dir(folder)
    {
        tracing::warn!(
            error_kind = %error.cause(),
            event = "accounts.manager",
            subsystem = "accounts",
            outcome = "error",
            "cannot create the credential lock's folder {}: {error}",
            folder.display()
        );
        return Err(ManagerStatus::Unmanaged);
    }
    match FileLock::acquire_noted(path, namespace) {
        Ok(held) => Ok(held),
        Err(LockError::Held { pid }) => Err(ManagerStatus::ManagedElsewhere {
            namespace: FileLock::holder_note(path),
            pid,
        }),
        Err(error) => {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "accounts.manager",
                subsystem = "accounts",
                outcome = "error",
                "cannot take the credential lock: {error}"
            );
            Err(ManagerStatus::Unmanaged)
        }
    }
}

fn observe(path: &std::path::Path) -> ManagerStatus {
    match FileLock::is_held(path) {
        Ok(true) => ManagerStatus::ManagedElsewhere {
            namespace: FileLock::holder_note(path),
            pid: FileLock::holder(path),
        },
        Ok(false) => ManagerStatus::Unmanaged,
        Err(error) => {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "accounts.manager",
                subsystem = "accounts",
                outcome = "error",
                "cannot tell who holds the credential lock: {error}"
            );
            ManagerStatus::Unmanaged
        }
    }
}

async fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    failed: impl FnOnce() -> T,
) -> T {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|_| failed())
}

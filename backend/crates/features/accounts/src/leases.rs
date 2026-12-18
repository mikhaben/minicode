use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use minicode_harness::admission::{OccupantOwner, StopOccupant};
use minicode_harness::api::HarnessRegistry;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{
    EnvMap, ProcessIdentity, SpawnAdmission, SpawnRetention, StopSpawn, testing,
};
use minicode_protocol::HarnessId;

use super::env::AccountsEnv;

const AFTER_RESOLVE: &str = "accounts.lease.after_resolve";

const AFTER_FENCE: &str = "accounts.fence.after_register";

#[derive(Clone)]
pub(crate) struct LeaseOccupant {
    pub folder: PathBuf,
    pub harness: HarnessId,
    pub key: String,
    pub label: String,
    pub catalog: bool,
    pub process: Option<ProcessIdentity>,
    pub owner_stop: StopOccupant,
    pub process_stop: Option<StopSpawn>,
}

impl fmt::Debug for LeaseOccupant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LeaseOccupant")
            .field("folder", &self.folder)
            .field("harness", &self.harness)
            .field("key", &self.key)
            .field("label", &self.label)
            .field("process", &self.process)
            .finish_non_exhaustive()
    }
}

struct Lease {
    folder: PathBuf,
    harness: HarnessId,
    owner: OccupantOwner,
    process: Option<ProcessIdentity>,
    process_stop: Option<StopSpawn>,
}

impl Lease {
    fn occupant(&self) -> LeaseOccupant {
        LeaseOccupant {
            folder: self.folder.clone(),
            harness: self.harness,
            key: self.owner.key(),
            label: self.owner.label(),
            catalog: matches!(self.owner, OccupantOwner::Catalog { .. }),
            process: self.process.clone(),
            owner_stop: self.owner.stop(),
            process_stop: self.process_stop.clone(),
        }
    }
}

struct Fence {
    folders: Vec<PathBuf>,
    paths: Vec<PathBuf>,
}

#[derive(Default)]
struct Watched {
    folders: BTreeSet<PathBuf>,
    all: bool,
}

impl Watched {
    fn touches(&self, plain: &Path, folder: &Path) -> bool {
        self.all || self.folders.contains(plain) || self.folders.contains(folder)
    }
}

#[derive(Default)]
struct Table {
    next: u64,
    leases: BTreeMap<u64, Lease>,
    fences: BTreeMap<u64, Fence>,
    watches: BTreeMap<u64, Watched>,
    changes: u64,
}

impl Table {
    fn maintenance_stamp(&self, epoch: &str) -> Option<String> {
        (self.fences.is_empty() && self.changes != u64::MAX)
            .then(|| format!("{epoch}:{}", self.changes))
    }

    fn next_id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn touch(&mut self, folders: &[PathBuf]) {
        self.changes = self.changes.saturating_add(1);
        for watched in self.watches.values_mut() {
            watched.folders.extend(folders.iter().cloned());
        }
    }

    fn occupants_of(&self, folders: &[PathBuf]) -> Vec<LeaseOccupant> {
        self.leases
            .values()
            .filter(|lease| folders.contains(&lease.folder))
            .map(Lease::occupant)
            .collect()
    }
}

fn lock(table: &Mutex<Table>) -> MutexGuard<'_, Table> {
    table.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct AccountLeases {
    epoch: String,
    env: Arc<AccountsEnv>,
    table: Arc<Mutex<Table>>,
}

impl AccountLeases {
    pub fn new(env: Arc<AccountsEnv>) -> AccountLeases {
        AccountLeases {
            epoch: uuid::Uuid::now_v7().to_string(),
            env,
            table: Arc::default(),
        }
    }

    pub(crate) fn maintenance_stamp(&self) -> Option<String> {
        let table = lock(&self.table);
        table.maintenance_stamp(&self.epoch)
    }

    pub(crate) fn is_fenced(&self, path: &Path) -> Result<bool, super::error::AccountsError> {
        let folder = canonical_folder(&self.env, path)?;
        Ok(lock(&self.table)
            .fences
            .values()
            .any(|fence| fence.folders.contains(&folder)))
    }

    pub(crate) fn acquire(
        &self,
        harness: HarnessId,
        env: &EnvMap,
        owner: OccupantOwner,
        watch: Option<&BindingWatch>,
    ) -> Result<Option<SpawnLease>, BackendError> {
        let Some(path) = self.folder_of(harness, env)? else {
            return Ok(None);
        };
        let folder = canonical_folder(&self.env, &path)?;
        let plain_path = plain(&path).unwrap_or_else(|| path.clone());
        testing::pause(AFTER_RESOLVE);
        let mut table = lock(&self.table);
        if table
            .fences
            .values()
            .any(|fence| fence.folders.contains(&folder))
        {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!(
                    "account change in progress for {}; retry in a moment",
                    folder.display()
                ),
            )
            .retryable());
        }
        if let Some(watch) = watch {
            if !Arc::ptr_eq(&watch.table, &self.table) {
                return Err(BackendError::new(
                    ErrorCode::Internal,
                    "a binding watch from another lease table",
                ));
            }
            let touched = table
                .watches
                .get(&watch.id)
                .is_none_or(|watched| watched.touches(&plain_path, &folder));
            if touched {
                return Err(BackendError::new(
                    ErrorCode::Conflict,
                    format!(
                        "an account change touched {} after this process was prepared; retry in \
                         a moment",
                        folder.display()
                    ),
                )
                .with_reason("account_changed")
                .retryable());
            }
        }
        let id = table.next_id();
        table.leases.insert(
            id,
            Lease {
                folder,
                harness,
                owner,
                process: None,
                process_stop: None,
            },
        );
        Ok(Some(SpawnLease {
            table: self.table.clone(),
            id,
            started: false,
        }))
    }

    pub(crate) fn occupants(&self) -> Vec<LeaseOccupant> {
        lock(&self.table)
            .leases
            .values()
            .map(Lease::occupant)
            .collect()
    }

    pub(crate) async fn fence(&self, folders: &[PathBuf]) -> Result<MutationFence, BackendError> {
        let env = self.env.clone();
        let table = self.table.clone();
        let paths = folders.to_vec();
        tokio::task::spawn_blocking(move || -> Result<MutationFence, BackendError> {
            let folders = paths
                .iter()
                .map(|path| canonical_folder(&env, path))
                .collect::<Result<Vec<_>, _>>()?;
            let plain_paths: Vec<PathBuf> = paths.iter().filter_map(|path| plain(path)).collect();
            let id = {
                let mut locked = lock(&table);
                let id = locked.next_id();
                locked.touch(&folders);
                locked.touch(&plain_paths);
                locked.fences.insert(
                    id,
                    Fence {
                        folders: folders.clone(),
                        paths: plain_paths,
                    },
                );
                id
            };
            let fence = MutationFence { table, id, folders };
            testing::pause(AFTER_FENCE);
            Ok(fence)
        })
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot fence the account folders: {error}"),
            )
        })?
    }

    pub(crate) fn watch(&self) -> BindingWatch {
        let mut table = lock(&self.table);
        let id = table.next_id();
        let mut watched = Watched::default();
        for fence in table.fences.values() {
            watched.folders.extend(fence.folders.iter().cloned());
            watched.folders.extend(fence.paths.iter().cloned());
        }
        table.watches.insert(id, watched);
        BindingWatch {
            table: self.table.clone(),
            id,
        }
    }

    pub(crate) async fn invalidate(&self, paths: &[PathBuf]) {
        let env = self.env.clone();
        let paths = paths.to_vec();
        let resolved = tokio::task::spawn_blocking(move || {
            let mut folders = Vec::new();
            let mut unresolved = false;
            for path in &paths {
                match (plain(path), canonical_folder(&env, path)) {
                    (Some(plain_path), Ok(folder)) => folders.extend([plain_path, folder]),
                    _ => unresolved = true,
                }
            }
            (folders, unresolved)
        })
        .await;
        let (folders, unresolved) = resolved.unwrap_or_else(|_| (Vec::new(), true));
        let mut table = lock(&self.table);
        table.touch(&folders);
        if unresolved {
            tracing::warn!(
                event = "accounts.lease",
                subsystem = "accounts",
                outcome = "partial",
                "an invalidated account folder couldn't be resolved; prepared processes start over"
            );
            for watched in table.watches.values_mut() {
                watched.all = true;
            }
        }
    }

    pub(crate) fn harnesses(&self) -> &HarnessRegistry {
        &self.env.harnesses
    }

    pub(crate) fn admission(
        self: &Arc<Self>,
        harness: HarnessId,
        owner: OccupantOwner,
        watch: Option<Arc<BindingWatch>>,
    ) -> Arc<dyn SpawnAdmission> {
        Arc::new(LeaseAdmission {
            leases: self.clone(),
            harness,
            owner,
            watch,
        })
    }

    fn folder_of(&self, harness: HarnessId, env: &EnvMap) -> Result<Option<PathBuf>, BackendError> {
        if let Some(folder) = self.env.folders.fixed_folder_in(harness, env) {
            return Ok(Some(folder));
        }
        let Some(descriptor) = self.env.harnesses.get(harness) else {
            return Err(BackendError::new(
                ErrorCode::Internal,
                "an unknown harness has no account folder",
            ));
        };
        let Some(folder) = descriptor.account_folder else {
            return Ok(None);
        };
        let (name, fallback) = (folder.env, folder.default_rel);
        let raw = match env.0.get(OsStr::new(name)).map(|value| value.to_str()) {
            None => None,
            Some(Some(raw)) => Some(raw),
            Some(None) => {
                return Err(BackendError::new(
                    ErrorCode::Unavailable,
                    format!("cannot find the account folder: {name} isn't UTF-8"),
                )
                .with_reason(FOLDER_UNAVAILABLE));
            }
        };
        let home = &self.env.home;
        Ok(Some(
            raw.and_then(|raw| folder.named_by(raw, home))
                .unwrap_or_else(|| home.join(fallback)),
        ))
    }
}

const FOLDER_UNAVAILABLE: &str = "account_folder_unavailable";

fn canonical_folder(env: &AccountsEnv, path: &Path) -> Result<PathBuf, BackendError> {
    let plain = plain(path).ok_or_else(|| {
        BackendError::new(
            ErrorCode::Unavailable,
            format!(
                "cannot use the account folder {}: it isn't absolute",
                path.display()
            ),
        )
        .with_reason(FOLDER_UNAVAILABLE)
    })?;
    env.guard_live(&plain)?;
    resolve(&plain).map_err(|error| {
        BackendError::new(
            ErrorCode::Unavailable,
            format!(
                "cannot inspect the account folder {}: {error}",
                plain.display()
            ),
        )
        .with_reason(FOLDER_UNAVAILABLE)
    })
}

pub(crate) fn plain(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut plain = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                plain.pop();
            }
            Component::CurDir => {}
            other => plain.push(other),
        }
    }
    Some(plain)
}

pub(crate) fn resolve(path: &Path) -> io::Result<PathBuf> {
    let mut existing = path;
    let mut missing = Vec::new();
    loop {
        match fs::symlink_metadata(existing) {
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
                    return Err(error);
                };
                missing.push(name);
                existing = parent;
            }
            Err(error) => return Err(error),
        }
    }
    let mut real = fs::canonicalize(existing)?;
    real.extend(missing.iter().rev());
    Ok(real)
}

pub(crate) struct SpawnLease {
    table: Arc<Mutex<Table>>,
    id: u64,
    started: bool,
}

impl SpawnRetention for SpawnLease {
    fn started(&mut self, process: ProcessIdentity, stop: StopSpawn) {
        self.started = true;
        if let Some(lease) = lock(&self.table).leases.get_mut(&self.id) {
            lease.process = Some(process);
            lease.process_stop = Some(stop);
        }
    }

    fn exited(self: Box<Self>) {
        lock(&self.table).leases.remove(&self.id);
    }
}

impl Drop for SpawnLease {
    fn drop(&mut self) {
        if !self.started {
            lock(&self.table).leases.remove(&self.id);
        }
    }
}

pub(crate) struct MutationFence {
    table: Arc<Mutex<Table>>,
    id: u64,
    folders: Vec<PathBuf>,
}

impl MutationFence {
    pub(crate) fn folders(&self) -> &[PathBuf] {
        &self.folders
    }

    pub(crate) fn occupants(&self) -> Vec<LeaseOccupant> {
        lock(&self.table).occupants_of(&self.folders)
    }
}

impl Drop for MutationFence {
    fn drop(&mut self) {
        lock(&self.table).fences.remove(&self.id);
    }
}

pub struct BindingWatch {
    table: Arc<Mutex<Table>>,
    id: u64,
}

impl Drop for BindingWatch {
    fn drop(&mut self) {
        lock(&self.table).watches.remove(&self.id);
    }
}

struct LeaseAdmission {
    leases: Arc<AccountLeases>,
    harness: HarnessId,
    owner: OccupantOwner,
    watch: Option<Arc<BindingWatch>>,
}

impl SpawnAdmission for LeaseAdmission {
    fn admit(&self, env: &EnvMap, _cwd: &Path) -> Result<Box<dyn SpawnRetention>, BackendError> {
        let lease =
            self.leases
                .acquire(self.harness, env, self.owner.clone(), self.watch.as_deref())?;
        let retention: Box<dyn SpawnRetention> = match lease {
            Some(lease) => Box::new(lease),
            None => Box::new(Unleased),
        };
        Ok(retention)
    }
}

struct Unleased;

impl SpawnRetention for Unleased {
    fn started(&mut self, _process: ProcessIdentity, _stop: StopSpawn) {}

    fn exited(self: Box<Self>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maintenance_provenance_changes_without_an_open_binding_watch() {
        let mut table = Table::default();
        let first = table.maintenance_stamp("daemon").unwrap();
        let folder = PathBuf::from("isolated-account-place");
        table.touch(std::slice::from_ref(&folder));
        let second = table.maintenance_stamp("daemon").unwrap();
        assert_ne!(first, second);
        table.touch(std::slice::from_ref(&folder));
        assert_ne!(second, table.maintenance_stamp("daemon").unwrap());
        table.fences.insert(
            1,
            Fence {
                folders: vec![folder.clone()],
                paths: vec![folder],
            },
        );
        assert!(table.maintenance_stamp("daemon").is_none());
        table.fences.clear();
        assert!(table.maintenance_stamp("daemon").is_some());
        let before_unknown = table.maintenance_stamp("daemon").unwrap();
        table.touch(&[]);
        assert_ne!(before_unknown, table.maintenance_stamp("daemon").unwrap());
    }
}

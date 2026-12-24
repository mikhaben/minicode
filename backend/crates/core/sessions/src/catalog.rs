mod models;
mod topic;
pub(crate) use models::agent_models;
pub(crate) use topic::ModelsHandler;

use futures::future::{BoxFuture, Shared};
use futures::{FutureExt, StreamExt};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{AgentModel, HostModelCatalog};
use minicode_runtime::{Events, TopicItem};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;
use tokio::sync::{oneshot, watch};
use tracing::Instrument;

pub const CATALOG_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15 * 60);

const MAX_CATALOG_RESTARTS: usize = 1;

pub trait CatalogSource: Send + Sync {
    fn home(&self) -> Result<PathBuf, BackendError> {
        minicode_kernel::testing::user_home()?.ok_or_else(|| {
            BackendError::new(ErrorCode::Unavailable, "this machine names no home folder")
        })
    }
    fn close(&self) -> BoxFuture<'_, ()> {
        futures::future::ready(()).boxed()
    }
    fn harnesses(&self) -> Vec<HarnessId>;
    fn binary(&self, id: HarnessId) -> BoxFuture<'_, Result<PathBuf, BackendError>>;
    fn scope<'a>(
        &'a self,
        _id: HarnessId,
        _binary: &'a Path,
        _cwd: &'a Path,
        _models: &'a mut Vec<AgentModel>,
    ) -> BoxFuture<'a, ()> {
        futures::future::ready(()).boxed()
    }
    fn discover(
        &self,
        id: HarnessId,
        binary: PathBuf,
        cwd: PathBuf,
    ) -> BoxFuture<'static, Result<Discovered, BackendError>>;
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Discovered {
    pub models: Vec<AgentModel>,
    pub listed: Vec<AgentModel>,
    pub default: Option<String>,
}

type Discovery = Shared<BoxFuture<'static, Result<Discovered, BackendError>>>;

#[derive(Clone, Copy)]
enum Refresh {
    Requested,
    Scheduled,
    Replacement,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    path: PathBuf,
    modified: Option<SystemTime>,
}

struct Entry {
    stamp: Option<Stamp>,
    value: Option<Discovered>,
    error: Option<BackendError>,
    dirty: bool,
    replacement_pending: bool,
    refreshing: Option<Discovery>,
    serial: u64,
    transient_failures: u32,
    retry_at: Option<tokio::time::Instant>,
}

#[derive(Clone, Default)]
pub struct CatalogInvalidation {
    accounts: Option<watch::Receiver<()>>,
    account_changes: Option<Arc<dyn Fn() -> Option<HashSet<HarnessId>> + Send + Sync>>,
    account_scoped_catalog: Option<HarnessId>,
    settings: Option<watch::Receiver<TopicItem>>,
    updates: Option<watch::Receiver<BTreeMap<HarnessId, u64>>>,
}

impl CatalogInvalidation {
    pub fn new<E: Clone + Send + 'static>(
        accounts: &Events<E>,
        harness: fn(E) -> HarnessId,
        settings: watch::Receiver<TopicItem>,
    ) -> Self {
        let events = Mutex::new(accounts.subscribe());
        Self {
            accounts: Some(accounts.ticks()),
            account_changes: Some(Arc::new(move || {
                let mut events = events.lock().unwrap_or_else(PoisonError::into_inner);
                let mut changed = Some(HashSet::new());
                loop {
                    match events.try_recv() {
                        Ok(event) => {
                            if let Some(changed) = &mut changed {
                                changed.insert(harness(event));
                            }
                        }
                        Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                            changed = None
                        }
                        Err(_) => return changed,
                    }
                }
            })),
            account_scoped_catalog: None,
            settings: Some(settings),
            updates: None,
        }
    }

    pub fn with_account_scoped_catalog(mut self, id: HarnessId) -> Self {
        self.account_scoped_catalog = Some(id);
        self
    }

    pub fn with_updates(mut self, updates: watch::Receiver<BTreeMap<HarnessId, u64>>) -> Self {
        self.updates = Some(updates);
        self
    }
}

#[derive(Default)]
struct State {
    entries: HashMap<HarnessId, Entry>,
    generations: HashMap<HarnessId, u64>,
    invalidated: HashSet<HarnessId>,
    invalidation: CatalogInvalidation,
    settings: Vec<Value>,
    updates: BTreeMap<HarnessId, u64>,
    closing: bool,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    #[cfg(test)]
    after_account_observation: Option<Box<dyn FnOnce() + Send>>,
}

impl State {
    fn synchronize(&mut self) {
        #[cfg(test)]
        let interleave = self.after_account_observation.take();
        let accounts_changed = self.invalidation.accounts.as_mut().is_some_and(|accounts| {
            let changed = accounts.has_changed().unwrap_or(false);
            #[cfg(test)]
            if let Some(interleave) = interleave {
                interleave();
            }
            if changed {
                accounts.borrow_and_update();
            }
            changed
        });
        let settings_changed = self.invalidation.settings.as_mut().is_some_and(|settings| {
            let current = settings.borrow_and_update().data.to_value();
            let values = [
                "providers.binaryPaths",
                "providers.dataFolders",
                "providers.claudeHooks",
                "agents.disableBuiltinSubagents",
            ]
            .map(|key| current["settings"][key].clone())
            .to_vec();
            let changed = self.settings != values;
            self.settings = values;
            changed
        });
        let mut affected = if accounts_changed {
            self.invalidation
                .account_changes
                .as_ref()
                .and_then(|changes| changes())
        } else {
            Some(HashSet::new())
        };
        if let Some(id) = self.invalidation.account_scoped_catalog
            && affected.as_ref().is_none_or(|ids| ids.contains(&id))
            && let Some(entry) = self.entries.get_mut(&id)
        {
            entry.value = None;
        }
        if let Some(updates) = self.invalidation.updates.as_mut() {
            let current = updates.borrow_and_update();
            if let Some(affected) = &mut affected {
                affected.extend(current.iter().filter_map(|(id, revision)| {
                    (self.updates.get(id) != Some(revision)).then_some(*id)
                }));
            }
            self.updates = current.clone();
        }
        let affected = if settings_changed || affected.is_none() {
            self.generations.keys().copied().collect()
        } else {
            affected.unwrap_or_default()
        };
        for id in affected {
            *self.generations.entry(id).or_default() += 1;
            self.invalidated.insert(id);
            if let Some(entry) = self.entries.get_mut(&id) {
                entry.dirty = true;
                entry.refreshing = None;
                entry.replacement_pending = false;
                entry.transient_failures = 0;
                entry.retry_at = None;
            }
        }
    }

    fn generation(&self, id: HarnessId) -> u64 {
        self.generations.get(&id).copied().unwrap_or_default()
    }

    fn current(&self, version: &CatalogVersion) -> bool {
        !self.closing
            && self.generation(version.key) == version.generation
            && self
                .entries
                .get(&version.key)
                .is_some_and(|entry| entry.serial == version.serial)
    }
}

#[derive(Clone)]
pub(crate) struct CatalogVersion {
    key: HarnessId,
    serial: u64,
    generation: u64,
}

pub(crate) type CatalogUpdate =
    Arc<dyn Fn(HarnessId, Discovered, CatalogVersion) -> BoxFuture<'static, ()> + Send + Sync>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Listed {
    pub catalog: HostModelCatalog,
    pub discovered: Vec<(HarnessId, Vec<AgentModel>)>,
    pub defaults: Vec<(HarnessId, String)>,
}

#[derive(Clone)]
pub struct Catalogs {
    state: Arc<Mutex<State>>,
    serial: Arc<AtomicU64>,
    draining: Arc<tokio::sync::Mutex<()>>,
    changes: watch::Sender<std::collections::BTreeMap<HarnessId, u64>>,
    replacements: watch::Sender<BTreeMap<HarnessId, u64>>,
}

impl Catalogs {
    pub fn new() -> Catalogs {
        Catalogs {
            state: Arc::new(Mutex::new(State::default())),
            serial: Arc::new(AtomicU64::new(0)),
            draining: Arc::new(tokio::sync::Mutex::new(())),
            changes: watch::Sender::new(Default::default()),
            replacements: watch::Sender::new(Default::default()),
        }
    }

    pub(crate) fn with_invalidation(self, invalidation: CatalogInvalidation) -> Self {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .invalidation = invalidation;
        self
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<std::collections::BTreeMap<HarnessId, u64>> {
        self.changes.subscribe()
    }

    pub(crate) async fn scope(
        &self,
        source: &dyn CatalogSource,
        cwd: &Path,
        catalog: &mut HostModelCatalog,
    ) {
        for (id, models) in &mut catalog.models {
            let binary = self
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entries
                .get(id)
                .and_then(|entry| entry.stamp.as_ref().map(|stamp| stamp.path.clone()));
            if let Some(binary) = binary {
                source.scope(*id, &binary, cwd, models).await;
            }
        }
    }

    pub async fn refresh(&self, source: &dyn CatalogSource, home: &Path) {
        self.refresh_with_update(source, home, None).await;
        let pending: Vec<_> = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .values()
            .filter_map(|entry| entry.refreshing.clone())
            .collect();
        futures::future::join_all(pending).await;
    }

    async fn refresh_with_update(
        &self,
        source: &dyn CatalogSource,
        home: &Path,
        update: Option<CatalogUpdate>,
    ) {
        futures::future::join_all(
            source
                .harnesses()
                .into_iter()
                .map(|id| self.one(source, home, id, update.clone(), Refresh::Scheduled)),
        )
        .await;
    }

    pub(crate) async fn maintain(
        &self,
        source: &dyn CatalogSource,
        home: &Path,
        update: Option<CatalogUpdate>,
        stop: tokio_util::sync::CancellationToken,
    ) {
        let mut invalidation = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .invalidation
            .clone();
        let mut timer = tokio::time::interval(CATALOG_REFRESH_INTERVAL);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut pending = futures::stream::FuturesUnordered::<BoxFuture<'_, ()>>::new();
        let mut replacements = self.replacements.subscribe();
        let mut replaced = BTreeMap::new();
        loop {
            let force = tokio::select! {
                () = stop.cancelled() => break,
                _ = timer.tick() => true,
                _ = pending.next(), if !pending.is_empty() => continue,
                () = changed(&mut invalidation.accounts) => false,
                () = changed(&mut invalidation.settings) => false,
                () = changed(&mut invalidation.updates) => false,
                result = replacements.changed() => {
                    if result.is_err() {
                        break;
                    }
                    let current = replacements.borrow_and_update().clone();
                    for (&id, revision) in &current {
                        if replaced.get(&id) != Some(revision) {
                            let update = update.clone();
                            pending.push(async move {
                                self.one(source, home, id, update, Refresh::Replacement).await;
                            }.boxed());
                        }
                    }
                    replaced = current;
                    continue;
                },
            };
            let affected: Vec<_> = {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.synchronize();
                std::mem::take(&mut state.invalidated).into_iter().collect()
            };
            if force {
                pending.push(
                    self.refresh_with_update(source, home, update.clone())
                        .boxed(),
                );
            } else if !affected.is_empty() {
                let update = update.clone();
                pending.push(
                    async move {
                        self.list_with_update(source, home, Some(&affected), update)
                            .await;
                    }
                    .boxed(),
                );
            }
        }
    }

    fn remove(&self, id: HarnessId) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.entries.remove(&id).is_some() {
            self.changes
                .send_modify(|revisions| *revisions.entry(id).or_default() += 1);
        }
    }

    pub(crate) fn with_current(&self, version: &CatalogVersion, update: impl FnOnce()) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.synchronize();
        if !state.current(version) {
            return false;
        }
        update();
        true
    }

    pub(crate) fn begin_stop(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.closing = true;
        state.entries.clear();
    }

    pub(crate) async fn drain(&self) {
        let _draining = self.draining.lock().await;
        let tasks = std::mem::take(
            &mut self
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .tasks,
        );
        for task in tasks {
            let _ = task.await;
        }
    }

    pub async fn list(
        &self,
        source: &dyn CatalogSource,
        cwd: &Path,
        requested: Option<&[HarnessId]>,
    ) -> Listed {
        self.list_with_update(source, cwd, requested, None).await
    }

    pub(crate) async fn list_with_update(
        &self,
        source: &dyn CatalogSource,
        cwd: &Path,
        requested: Option<&[HarnessId]>,
        update: Option<CatalogUpdate>,
    ) -> Listed {
        let wanted: Vec<HarnessId> = source
            .harnesses()
            .into_iter()
            .filter(|id| requested.is_none_or(|requested| requested.contains(id)))
            .collect();
        let mut restarts = 0;
        loop {
            let found = futures::future::join_all(
                wanted
                    .iter()
                    .copied()
                    .map(|id| self.one(source, cwd, id, update.clone(), Refresh::Requested)),
            )
            .await;
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.synchronize();
            let invalid = |models: &Result<Discovered, BackendError>, version: &CatalogVersion| {
                (models.is_ok() && state.generation(version.key) != version.generation)
                    || models
                        .as_ref()
                        .is_err_and(|error| error.reason.as_deref() == Some("catalog_invalidated"))
            };
            if !state.closing
                && restarts < MAX_CATALOG_RESTARTS
                && found
                    .iter()
                    .flatten()
                    .any(|(_, models, _, version)| invalid(models, version))
            {
                restarts += 1;
                drop(state);
                continue;
            }
            let mut listed = Listed::default();
            for (id, models, fresh, version) in found.into_iter().flatten() {
                let models = if invalid(&models, &version) {
                    Err(invalidated())
                } else {
                    models
                };
                match models {
                    Ok(Discovered {
                        models,
                        listed: shown,
                        default,
                    }) => {
                        if fresh && !models.is_empty() {
                            listed.discovered.push((id, models));
                            if let Some(default) = default {
                                listed.defaults.push((id, default));
                            }
                        }
                        listed.catalog.models.insert(id, shown);
                    }
                    Err(error) => {
                        listed.catalog.errors.insert(id, error.message);
                    }
                }
                if let Some(error) = state
                    .entries
                    .get(&id)
                    .and_then(|entry| entry.error.as_ref())
                {
                    listed.catalog.errors.insert(id, error.message.clone());
                }
            }
            return listed;
        }
    }

    async fn one(
        &self,
        source: &dyn CatalogSource,
        cwd: &Path,
        id: HarnessId,
        update: Option<CatalogUpdate>,
        refresh: Refresh,
    ) -> Option<(
        HarnessId,
        Result<Discovered, BackendError>,
        bool,
        CatalogVersion,
    )> {
        let started = tokio::time::Instant::now();
        let force = matches!(refresh, Refresh::Scheduled);
        let key = id;
        let generation = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.synchronize();
            if matches!(refresh, Refresh::Replacement)
                && !state
                    .entries
                    .get(&key)
                    .is_some_and(|entry| entry.replacement_pending)
            {
                return None;
            }
            if state.closing {
                return Some((
                    id,
                    Err(super::catalog_work::stopping()),
                    false,
                    CatalogVersion {
                        key,
                        serial: 0,
                        generation: state.generation(key),
                    },
                ));
            }
            *state.generations.entry(key).or_default()
        };
        let observed = CatalogVersion {
            key,
            serial: 0,
            generation,
        };
        let binary = match source.binary(id).await {
            Ok(binary) => binary,
            Err(error)
                if matches!(
                    error.reason.as_deref(),
                    Some("harness_not_installed" | "harness_lookup_disabled")
                ) =>
            {
                self.remove(id);
                return None;
            }
            Err(error) => return Some(self.failed_probe(id, error, observed)),
        };
        let Some(stamp) = stamp(&binary) else {
            return Some(
                self.failed_probe(
                    id,
                    BackendError::new(
                        ErrorCode::Unavailable,
                        "harness binary identity could not be read",
                    )
                    .with_reason("harness_binary_invalid"),
                    observed,
                ),
            );
        };
        let (models, fresh, version, served) = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.synchronize();
            if state.closing {
                return Some((id, Err(super::catalog_work::stopping()), false, observed));
            }
            if state.generation(key) != generation {
                return Some((id, Err(invalidated()), false, observed));
            }
            if matches!(refresh, Refresh::Replacement)
                && !state
                    .entries
                    .get(&key)
                    .is_some_and(|entry| entry.replacement_pending)
            {
                return None;
            }
            if let Some(entry) = state.entries.get_mut(&key)
                && entry.stamp.as_ref() != Some(&stamp)
            {
                entry.dirty = true;
                entry.refreshing = None;
                entry.transient_failures = 0;
                entry.retry_at = None;
            }
            let generation = state.generation(key);
            let now = tokio::time::Instant::now();
            if let Some(entry) = state.entries.get(&key) {
                let version = CatalogVersion {
                    key,
                    serial: entry.serial,
                    generation,
                };
                let retry_due = entry
                    .error
                    .as_ref()
                    .is_some_and(transient_discovery_failure)
                    && entry.retry_at.is_some_and(|at| now >= at);
                if let Some(value) = &entry.value
                    && !entry.dirty
                    && !force
                    && !retry_due
                {
                    log_served(id, "ok", "cached", started);
                    return Some((id, Ok(value.clone()), false, version));
                }
                if let Some(refreshing) = &entry.refreshing {
                    if let Some(value) = &entry.value {
                        log_served(id, "ok", "stale_refresh", started);
                        return Some((id, Ok(value.clone()), false, version));
                    }
                    if let Some(error) = &entry.error
                        && retry_due
                        && !force
                    {
                        log_served(id, "error", "stale_error_refresh", started);
                        return Some((id, Err(error.clone()), false, version));
                    }
                    (refreshing.clone(), false, version, "waited")
                } else {
                    if !force
                        && !entry.dirty
                        && !retry_due
                        && let Some(error) = &entry.error
                    {
                        return Some((id, Err(error.clone()), false, version));
                    }
                    self.start(
                        &mut state,
                        source,
                        cwd,
                        (key, binary, stamp),
                        update,
                        refresh,
                    )
                }
            } else {
                self.start(
                    &mut state,
                    source,
                    cwd,
                    (key, binary, stamp),
                    update,
                    refresh,
                )
            }
        };
        let models = models.await;
        let models = if models.is_ok() && !self.with_current(&version, || {}) {
            Err(invalidated())
        } else {
            models
        };
        log_served(
            id,
            if models.is_ok() { "ok" } else { "error" },
            served,
            started,
        );
        Some((id, models, fresh, version))
    }

    fn failed_probe(
        &self,
        id: HarnessId,
        error: BackendError,
        mut version: CatalogVersion,
    ) -> (
        HarnessId,
        Result<Discovered, BackendError>,
        bool,
        CatalogVersion,
    ) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.synchronize();
        if state.closing || state.generation(id) != version.generation {
            return (id, Err(invalidated()), false, version);
        }
        let entry = state.entries.entry(id).or_insert_with(|| Entry {
            stamp: None,
            value: None,
            error: None,
            dirty: false,
            replacement_pending: false,
            refreshing: None,
            serial: 0,
            transient_failures: 0,
            retry_at: None,
        });
        let changed = entry.error.as_ref().map(|error| &error.message) != Some(&error.message);
        entry.serial = self.serial.fetch_add(1, Ordering::Relaxed);
        entry.refreshing = None;
        entry.replacement_pending = false;
        entry.transient_failures = 0;
        entry.retry_at = None;
        entry.dirty |= held_by_accounts(&error);
        entry.error = Some(error.clone());
        version.serial = entry.serial;
        let value = if held_by_accounts(&error) {
            Err(error)
        } else {
            entry.value.clone().ok_or(error)
        };
        if changed {
            self.changes
                .send_modify(|revisions| *revisions.entry(id).or_default() += 1);
        }
        (id, value, false, version)
    }

    fn start(
        &self,
        state: &mut State,
        source: &dyn CatalogSource,
        cwd: &Path,
        identity: (HarnessId, PathBuf, Stamp),
        update: Option<CatalogUpdate>,
        refresh: Refresh,
    ) -> (Discovery, bool, CatalogVersion, &'static str) {
        let (key, binary, stamp) = identity;
        let refresh = if state
            .entries
            .get(&key)
            .is_some_and(|entry| entry.replacement_pending)
        {
            Refresh::Replacement
        } else {
            refresh
        };
        let generation = state.generation(key);
        let serial = self.serial.fetch_add(1, Ordering::Relaxed);
        let version = CatalogVersion {
            key,
            serial,
            generation,
        };
        let previous = state
            .entries
            .get(&key)
            .and_then(|entry| entry.value.clone());
        let previous_error = state
            .entries
            .get(&key)
            .and_then(|entry| entry.error.clone());
        let previous_failures = state
            .entries
            .get(&key)
            .map_or(0, |entry| entry.transient_failures);
        let retry_at = state
            .entries
            .get(&key)
            .filter(|entry| !entry.dirty && matches!(refresh, Refresh::Requested))
            .and_then(|entry| entry.retry_at);
        let require_fresh = previous_error.as_ref().is_some_and(held_by_accounts);
        let served = if previous.is_some() {
            "stale_refresh"
        } else {
            "fresh"
        };
        let discovery = source.discover(key, binary.clone(), cwd.to_owned());
        let (done, result) = oneshot::channel();
        let refreshing = async move { result.await.unwrap_or_else(|_| Err(invalidated())) }
            .boxed()
            .shared();
        state.entries.insert(
            key,
            Entry {
                stamp: Some(stamp.clone()),
                value: previous.clone(),
                error: previous_error.clone(),
                dirty: false,
                replacement_pending: false,
                refreshing: Some(refreshing.clone()),
                serial,
                transient_failures: previous_failures,
                retry_at,
            },
        );
        let catalogs = self.clone();
        let updating_version = version.clone();
        state.tasks.retain(|task| !task.is_finished());
        state.tasks.push(tokio::spawn(
            async move {
                let started = tokio::time::Instant::now();
                let result = discovery.await;
                let accepted = {
                    let mut state = catalogs
                        .state
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    state.synchronize();
                    if !state.current(&updating_version) {
                        false
                    } else if super::catalog::stamp(&binary).as_ref() != Some(&stamp) {
                        if let Some(entry) = state
                            .entries
                            .get_mut(&key)
                            .filter(|entry| entry.serial == serial)
                        {
                            entry.dirty = true;
                            entry.refreshing = None;
                            if !matches!(refresh, Refresh::Replacement) {
                                entry.replacement_pending = true;
                                catalogs.replacements.send_modify(|revisions| {
                                    *revisions.entry(key).or_default() += 1;
                                });
                            }
                        }
                        false
                    } else if let Some(entry) = state
                        .entries
                        .get_mut(&key)
                        .filter(|entry| entry.serial == serial)
                    {
                        entry.refreshing = None;
                        let before = (
                            entry.value.as_ref().map(|value| value.listed.clone()),
                            entry.error.as_ref().map(|error| error.message.clone()),
                        );
                        if let Ok(value) = &result {
                            entry.value = Some(value.clone());
                            entry.transient_failures = 0;
                            entry.retry_at = None;
                        } else if let Err(error) = &result
                            && transient_discovery_failure(error)
                        {
                            let delay = crate::core::sending::retry_after(entry.transient_failures);
                            entry.transient_failures = entry.transient_failures.saturating_add(1);
                            entry.retry_at = Some(tokio::time::Instant::now() + delay);
                        } else {
                            entry.transient_failures = 0;
                            entry.retry_at = None;
                        }
                        entry.error = result.as_ref().err().cloned();
                        entry.dirty |= entry.error.as_ref().is_some_and(held_by_accounts);
                        let after = (
                            entry.value.as_ref().map(|value| value.listed.clone()),
                            entry.error.as_ref().map(|error| error.message.clone()),
                        );
                        if before != after {
                            catalogs
                                .changes
                                .send_modify(|revisions| *revisions.entry(key).or_default() += 1);
                        }
                        true
                    } else {
                        false
                    }
                };
                let result = if accepted { result } else { Err(invalidated()) };
                if let (Ok(value), Some(update)) = (&result, update) {
                    update(key, value.clone(), updating_version).await;
                }
                log_catalog(
                    key,
                    if result.is_ok() { "ok" } else { "error" },
                    served,
                    started,
                );
                let _ = done.send(result);
            }
            .in_current_span(),
        ));
        if let Some(previous) = previous.filter(|_| !require_fresh) {
            (
                futures::future::ready(Ok(previous)).boxed().shared(),
                false,
                version,
                served,
            )
        } else if let Some(previous_error) = previous_error.filter(|_| retry_at.is_some()) {
            (
                futures::future::ready(Err(previous_error)).boxed().shared(),
                false,
                version,
                "stale_error_refresh",
            )
        } else {
            (refreshing, true, version, served)
        }
    }
}

impl Default for Catalogs {
    fn default() -> Self {
        Self::new()
    }
}

async fn changed<T>(receiver: &mut Option<watch::Receiver<T>>) {
    if let Some(receiver) = receiver
        && receiver.changed().await.is_ok()
    {
        return;
    }
    futures::future::pending().await
}

fn invalidated() -> BackendError {
    BackendError::new(
        ErrorCode::Cancelled,
        "model catalog context changed; try again",
    )
    .with_reason("catalog_invalidated")
    .retryable()
}

fn log_catalog(id: HarnessId, outcome: &str, served: &str, started: tokio::time::Instant) {
    tracing::info!(
        event = "sessions.catalog",
        harness = id.as_str(),
        outcome,
        served,
        duration_ms = started.elapsed().as_millis() as u64
    );
}

fn log_served(id: HarnessId, outcome: &str, served: &str, started: tokio::time::Instant) {
    tracing::debug!(
        event = "sessions.catalog_served",
        harness = id.as_str(),
        outcome,
        served,
        duration_ms = started.elapsed().as_millis() as u64
    );
}

fn held_by_accounts(error: &BackendError) -> bool {
    match error.reason.as_deref() {
        Some("harness_not_installed" | "harness_lookup_disabled" | "harness_binary_invalid") => {
            false
        }
        None => error.code != ErrorCode::Unavailable,
        Some(_) => true,
    }
}

fn transient_discovery_failure(error: &BackendError) -> bool {
    !held_by_accounts(error) && error.retryable && error.code == ErrorCode::Unavailable
}

fn stamp(binary: &Path) -> Option<Stamp> {
    let path = std::fs::canonicalize(binary).ok()?;
    let modified = std::fs::metadata(&path).ok()?.modified().ok();
    Some(Stamp { path, modified })
}

#[cfg(test)]
mod tests;

use minicode_kernel::LogCause;
use minicode_kernel::lock;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, join_all};
use rusqlite::{Transaction, params};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, Interval, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use super::filters::{fetch_state, time_floor, visible_keys};
use super::helpers::{inbox_item_key, same_project_path};
use super::observation::{
    Tracker, WatchChange, WatchMember, Watermarks, banner_id, event_key, listed_state,
    observe_watch, project_id, project_name, revision_ms, watch_event_key,
};
use super::seen;
use super::self_activity::SelfActivityItem;
use super::work_items::{Listing, WorkItems, list_cache_key};
use minicode_display::paths::path_key;
use minicode_forges::forge::{ASSIGNED_TO_ME, REVIEW_REQUESTED, appeared};
use minicode_forges::paced::Outcome;
use minicode_forges::{ForgeDescriptor, Forges, WorkItemEvent, WorkItemEventSink, stopped};
use minicode_kernel::Clock;
use minicode_kernel::clock::ZoneSource;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_notifications::service::{NewNotification, NotificationService};
use minicode_organization::Organization;
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::AppId;
use minicode_protocol::inbox::{
    InboxItem, InboxKind, InboxList, InboxQuery, InboxSeen, InboxSeenEntry, InboxSnapshot,
    InboxSnapshotItem, ItemRef, StateFilter, WorkItemKind,
};
use minicode_protocol::notifications::NotificationKind;
use minicode_protocol::sessions::WorkItemKind as LinkedKind;
use minicode_protocol::settings::NotificationCategory;
use minicode_protocol::{ForgeId, Namespace};
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{ModuleContext, TopicItem};
use minicode_sessions::api::read as session_reads;

const POLL: Duration = Duration::from_secs(30);
const FALLBACK_REFRESH_MS: i64 = 60_000;
const MAX_CONCURRENT_LOOKUPS: usize = 3;
const SEEN_RETENTION_MS: i64 = 30 * 24 * 60 * 60_000;

const DISPLAY_SCOPE: &str = "display:";
const TRIGGER_SCOPE: &str = "trigger:";

fn watch_scope(event: &str) -> String {
    format!("watch:{event}:")
}

#[derive(Default)]
struct WatchState {
    members: HashMap<(String, String), HashMap<String, WatchMember>>,
    primed: HashSet<(String, String)>,
}

#[derive(Default)]
struct WatchWrites {
    events: Vec<(String, String, String, String)>,
    upsert: Vec<(String, String, String, WatchMember)>,
    remove: Vec<(String, String, String)>,
    primed: Vec<(String, String)>,
}

pub struct PollServices {
    pub settings: SettingsService,
    pub organization: Organization,
    pub notifications: NotificationService,
    pub events: Arc<dyn WorkItemEventSink>,
    pub zone: Arc<dyn ZoneSource>,
}

struct PollerDeps {
    store: Store,
    clock: Clock,
    work_items: WorkItems,
    settings: SettingsService,
    organization: Organization,
    notifications: NotificationService,
    events: Arc<dyn WorkItemEventSink>,
    zone: Arc<dyn ZoneSource>,
}

#[derive(Clone)]
pub(crate) struct Poller {
    inner: Arc<Inner>,
}

struct Inner {
    deps: PollerDeps,
    stop: CancellationToken,
    closed: AtomicBool,
    epoch: AtomicU64,
    context: OnceLock<ModuleContext>,
    state: Mutex<State>,
    requests: Mutex<Requests>,
    wake: Notify,
    seen_writes: tokio::sync::Mutex<()>,
    topic: watch::Sender<TopicItem>,
}

#[derive(Default)]
struct State {
    items: Vec<InboxItem>,
    visible: Option<HashSet<String>>,
    errors: BTreeMap<String, String>,
    linked: Vec<(String, InboxItem)>,
    seen: Option<InboxSeen>,
    revision: u64,
    tracker: Tracker,
    trigger_tracker: Tracker,
    fallback_at: HashMap<String, i64>,
}

#[derive(Default)]
struct Requests {
    start: bool,
    pull: Option<bool>,
}

struct Target {
    repo: String,
    kind: WorkItemKind,
    number: u64,
    cwd: String,
}

impl Poller {
    pub(crate) fn new(
        store: Store,
        clock: Clock,
        work_items: WorkItems,
        services: PollServices,
        stop: CancellationToken,
    ) -> Poller {
        let deps = PollerDeps {
            store,
            clock,
            work_items,
            settings: services.settings,
            organization: services.organization,
            notifications: services.notifications,
            events: services.events,
            zone: services.zone,
        };
        let placeholder = TopicItem {
            data: serde_json::Value::Null.into(),
            cursor: String::new(),
        };
        Poller {
            inner: Arc::new(Inner {
                deps,
                stop,
                closed: AtomicBool::new(false),
                epoch: AtomicU64::new(0),
                context: OnceLock::new(),
                state: Mutex::new(State::default()),
                requests: Mutex::new(Requests::default()),
                wake: Notify::new(),
                seen_writes: tokio::sync::Mutex::new(()),
                topic: watch::channel(placeholder).0,
            }),
        }
    }

    pub(crate) fn start(&self, ctx: &ModuleContext) {
        let inner = &self.inner;
        let _ = inner.context.set(ctx.clone());
        if inner.closed.load(Ordering::SeqCst) {
            return;
        }
        inner.ask(|requests| requests.start = true);
    }

    pub(crate) async fn run(&self) {
        Worker::new(Arc::clone(&self.inner)).run().await;
    }

    pub(crate) fn pull(&self, force: bool) {
        self.inner.ask(|requests| {
            requests.pull = Some(requests.pull.unwrap_or(false) || force);
        });
    }

    pub(crate) async fn subscribe(
        &self,
    ) -> Result<(TopicItem, watch::Receiver<TopicItem>), BackendError> {
        self.inner.ask(|requests| requests.start = true);
        self.inner.load_seen().await?;
        let mut receiver = self.inner.topic.subscribe();
        let current = receiver.borrow_and_update().clone();
        Ok((current, receiver))
    }

    pub(crate) async fn mark_seen(
        &self,
        entries: Vec<InboxSeenEntry>,
    ) -> Result<InboxSeen, BackendError> {
        if entries.iter().any(|entry| entry.key.is_empty()) {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "a seen entry needs a key",
            ));
        }
        let now = self.inner.deps.clock.now_ms();
        let seen = self
            .inner
            .write_seen(move |tx| seen::mark(tx, &entries, now).map(Some), true)
            .await?
            .unwrap_or_default();
        Ok(seen)
    }

    pub(crate) fn republish(&self) {
        self.inner.publish();
    }

    pub(crate) fn close(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        self.inner.epoch.fetch_add(1, Ordering::SeqCst);
        self.inner.wake.notify_one();
    }
}

impl Inner {
    fn ask(&self, request: impl FnOnce(&mut Requests)) {
        request(&mut lock(&self.requests));
        self.wake.notify_one();
    }

    fn allowed(&self) -> bool {
        if self.closed.load(Ordering::SeqCst) {
            return false;
        }
        let Some(ctx) = self.context.get() else {
            return false;
        };
        ctx.namespace != Namespace::Dev || self.desktop_attached()
    }

    fn desktop_attached(&self) -> bool {
        self.context.get().is_some_and(|ctx| {
            ctx.requests
                .attached(None)
                .iter()
                .any(|client| client.kind.is_interactive())
        })
    }

    fn current(&self, epoch: u64) -> bool {
        self.allowed() && self.epoch.load(Ordering::SeqCst) == epoch
    }

    async fn load_seen(&self) -> Result<(), BackendError> {
        if lock(&self.state).seen.is_some() {
            return Ok(());
        }
        let _writes = self.seen_writes.lock().await;
        if lock(&self.state).seen.is_some() {
            return Ok(());
        }
        let loaded = self
            .deps
            .store
            .read(seen::load)
            .await
            .map_err(store_failed)?;
        let mut state = lock(&self.state);
        state.seen = Some(loaded);
        self.publish_locked(&mut state);
        Ok(())
    }

    async fn write_seen<F>(&self, job: F, publish: bool) -> Result<Option<InboxSeen>, BackendError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<Option<InboxSeen>, StoreError> + Send + 'static,
    {
        let _writes = self.seen_writes.lock().await;
        let committed = self.deps.store.write(job).await.map_err(store_failed)?;
        if let Some(seen) = &committed {
            let mut state = lock(&self.state);
            let first = state.seen.is_none();
            state.seen = Some(seen.clone());
            if publish || first {
                self.publish_locked(&mut state);
            }
        }
        Ok(committed)
    }

    fn publish(&self) {
        self.publish_locked(&mut lock(&self.state));
    }

    fn publish_locked(&self, state: &mut State) {
        let Some(seen) = &state.seen else {
            return;
        };
        let work_items = &self.deps.work_items;
        let value = snapshot(
            state,
            seen,
            |provider| work_items.notifies(provider),
            |items| work_items.settle(items),
        );
        let data = match serde_json::to_value(value) {
            Ok(data) => data,
            Err(error) => {
                tracing::error!(
                    error_kind = %error.cause(),
                    event = "inbox.poll",
                    subsystem = "inbox",
                    outcome = "error",
                    "cannot encode the inbox: {error}"
                );
                return;
            }
        };
        state.revision += 1;
        self.topic.send_replace(TopicItem {
            data: data.into(),
            cursor: state.revision.to_string(),
        });
    }

    async fn refresh(self: Arc<Self>, force: bool, epoch: u64) -> Result<(), BackendError> {
        self.load_seen().await?;
        if let Err(error) = self.observe_triggers(epoch).await {
            poll_failed(
                "the automation triggers' items could not be observed",
                &error,
            );
        }
        for (event, query) in watch_queries() {
            if let Err(error) = self.observe_watch_list(event, &query, epoch).await {
                poll_failed("a watch list could not be observed", &error);
            }
        }
        match self.offer_events(epoch).await {
            Ok(true) => {}
            Ok(false) => return Ok(()),
            Err(error) => poll_failed("the stored automation events could not be read", &error),
        }
        self.refresh_display(force, epoch).await
    }

    async fn observe_triggers(&self, epoch: u64) -> Result<(), BackendError> {
        let paths: Vec<String> = self
            .deps
            .events
            .trigger_projects()
            .await?
            .into_iter()
            .filter(|path| !path.starts_with("remote://"))
            .collect();
        if !self.current(epoch) {
            return Ok(());
        }
        let keys: Vec<String> = paths.iter().map(|path| path_key(path)).collect();
        self.forget_watermarks(&keys).await?;
        if paths.is_empty() {
            return Ok(());
        }
        let query = InboxQuery {
            assigned_to_me: false,
            state: StateFilter::All,
            search: String::new(),
            review_requested: false,
        };
        let listing = self.deps.work_items.list_uncached(&paths, &query).await;
        let list = &listing.list;
        if !self.current(epoch) {
            return Ok(());
        }
        let now = self.deps.clock.now_ms();
        let watermarks = self.watermarks(TRIGGER_SCOPE).await?;
        if !self.current(epoch) {
            return Ok(());
        }
        let forges = self.deps.work_items.forges();
        let failed = failed_forges(self.deps.work_items.forges(), list);
        if failed.is_empty() {
            tracing::debug!(
                event = "inbox.poll.triggers",
                outcome = "ok",
                projects = paths.len() as u64,
                items = list.items.len() as u64,
                failed_forges = 0u64
            );
        } else {
            tracing::warn!(
                event = "inbox.poll.triggers",
                outcome = "partial",
                projects = paths.len() as u64,
                items = list.items.len() as u64,
                failed_forges = failed.len() as u64
            );
        }
        let scope_key = list_cache_key(&paths, &query);
        let mut tracker = lock(&self.state).trigger_tracker.clone();
        let observed = tracker.observe(forges, &list.items, &scope_key, &failed, &watermarks);
        let appeared: Vec<&InboxItem> = observed
            .appeared
            .iter()
            .map(|&index| &list.items[index])
            .collect();
        let whole = whole_forges(&listing, &failed);
        self.store_events(&appeared, TRIGGER_SCOPE, &keys, &whole, now)
            .await?;
        if self.current(epoch) {
            lock(&self.state).trigger_tracker = tracker;
        }
        Ok(())
    }

    async fn observe_watch_list(
        &self,
        event: &'static str,
        query: &InboxQuery,
        epoch: u64,
    ) -> Result<(), BackendError> {
        let paths: Vec<String> = self
            .deps
            .events
            .event_projects(event)
            .await?
            .into_iter()
            .filter(|path| !path.starts_with("remote://"))
            .collect();
        if !self.current(epoch) {
            return Ok(());
        }
        let mut keys: Vec<String> = paths.iter().map(|path| path_key(path)).collect();
        keys.sort();
        keys.dedup();
        let prefix = watch_scope(event);
        let state = self.watch_state(&prefix).await?;
        self.forget_watch_lists(&state, &prefix, &keys).await?;
        if paths.is_empty() {
            return Ok(());
        }
        let listing = self.deps.work_items.list_all(&paths, query).await;
        if !self.current(epoch) {
            return Ok(());
        }
        let now = self.deps.clock.now_ms();
        let list = &listing.list;
        let mut writes = WatchWrites::default();
        let mut appeared_count = 0u64;
        for forge in self.deps.work_items.forges().iter() {
            let descriptor = forge.descriptor();
            if !descriptor.events.watched().any(|word| word == event) {
                continue;
            }
            let id = descriptor.id;
            let listed = listed_state(id, &listing);
            for key in &keys {
                let scope = format!("{prefix}{key}");
                let items: Vec<&InboxItem> = list
                    .items
                    .iter()
                    .filter(|item| item.provider == id && path_key(&item.project_path) == *key)
                    .collect();
                let place = (id.as_str().to_owned(), scope);
                let members = state.members.get(&place).cloned().unwrap_or_default();
                let primed = state.primed.contains(&place);
                let change = observe_watch(&members, primed, &items, listed, now);
                appeared_count += change.appeared.len() as u64;
                writes.add(event, &place, &items, change, primed, now)?;
            }
        }
        let failed = failed_forges(self.deps.work_items.forges(), list);
        let capped = list.capped.len() as u64;
        if failed.is_empty() && capped == 0 {
            tracing::debug!(
                event = "inbox.poll.watch",
                outcome = "ok",
                projects = keys.len() as u64,
                items = list.items.len() as u64,
                appeared = appeared_count,
                failed_forges = 0u64,
                capped_forges = 0u64
            );
        } else {
            let caps = list.capped.values().cloned().collect::<Vec<_>>().join("; ");
            let why = if caps.is_empty() {
                "a forge failed"
            } else {
                caps.as_str()
            };
            tracing::warn!(
                event = "inbox.poll.watch",
                outcome = "partial",
                projects = keys.len() as u64,
                items = list.items.len() as u64,
                appeared = appeared_count,
                failed_forges = failed.len() as u64,
                capped_forges = capped,
                "a watch list isn't whole: {why}"
            );
        }
        self.store_watch(writes, now).await
    }

    async fn watch_state(&self, prefix: &str) -> Result<WatchState, BackendError> {
        let pattern = format!("{prefix}%");
        self.deps
            .store
            .read(move |conn| {
                let mut state = WatchState::default();
                let mut members = conn.prepare_cached(
                    "SELECT forge, scope, item_key, seen_at, missing_since \
                     FROM inbox_watch_members WHERE scope LIKE ?1",
                )?;
                let rows = members.query_map([&pattern], |row| {
                    Ok((
                        (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
                        row.get::<_, String>(2)?,
                        WatchMember {
                            seen_at: row.get(3)?,
                            missing_since: row.get(4)?,
                        },
                    ))
                })?;
                for row in rows {
                    let (place, key, member) = row?;
                    state.members.entry(place).or_default().insert(key, member);
                }
                let mut primed = conn.prepare_cached(
                    "SELECT forge, scope FROM inbox_watermarks WHERE scope LIKE ?1",
                )?;
                let rows = primed.query_map([&pattern], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                for row in rows {
                    state.primed.insert(row?);
                }
                Ok(state)
            })
            .await
            .map_err(store_failed)
    }

    async fn forget_watch_lists(
        &self,
        state: &WatchState,
        prefix: &str,
        keys: &[String],
    ) -> Result<(), BackendError> {
        let mut stale: Vec<String> = state
            .members
            .keys()
            .chain(state.primed.iter())
            .map(|(_, scope)| scope)
            .filter(|scope| {
                scope
                    .strip_prefix(prefix)
                    .is_none_or(|key| !keys.iter().any(|known| known == key))
            })
            .cloned()
            .collect();
        stale.sort();
        stale.dedup();
        if stale.is_empty() {
            return Ok(());
        }
        self.deps
            .store
            .write(move |tx| {
                let mut members =
                    tx.prepare_cached("DELETE FROM inbox_watch_members WHERE scope = ?1")?;
                let mut primed =
                    tx.prepare_cached("DELETE FROM inbox_watermarks WHERE scope = ?1")?;
                for scope in &stale {
                    members.execute([scope])?;
                    primed.execute([scope])?;
                }
                Ok(())
            })
            .await
            .map_err(store_failed)
    }

    async fn store_watch(&self, writes: WatchWrites, now: i64) -> Result<(), BackendError> {
        if writes.is_empty() {
            return Ok(());
        }
        self.deps
            .store
            .write(move |tx| {
                let mut insert = tx.prepare_cached(
                    "INSERT OR IGNORE INTO inbox_pending_events \
                     (key, source, event_key, payload_json, created_at, event) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )?;
                for (source, event, key, payload) in &writes.events {
                    let row = format!("inbox/event/{key}");
                    insert.execute(params![row, source, key, payload, now, event])?;
                }
                let mut upsert = tx.prepare_cached(
                    "INSERT INTO inbox_watch_members \
                     (forge, scope, item_key, seen_at, missing_since) \
                     VALUES (?1, ?2, ?3, ?4, ?5) \
                     ON CONFLICT (forge, scope, item_key) DO UPDATE \
                     SET seen_at = excluded.seen_at, missing_since = excluded.missing_since",
                )?;
                for (forge, scope, key, member) in &writes.upsert {
                    upsert.execute(params![
                        forge,
                        scope,
                        key,
                        member.seen_at,
                        member.missing_since
                    ])?;
                }
                let mut remove = tx.prepare_cached(
                    "DELETE FROM inbox_watch_members \
                     WHERE forge = ?1 AND scope = ?2 AND item_key = ?3",
                )?;
                for (forge, scope, key) in &writes.remove {
                    remove.execute(params![forge, scope, key])?;
                }
                let mut primed = tx.prepare_cached(
                    "INSERT OR IGNORE INTO inbox_watermarks (forge, scope, watermark) \
                     VALUES (?1, ?2, ?3)",
                )?;
                for (forge, scope) in &writes.primed {
                    primed.execute(params![forge, scope, now])?;
                }
                Ok(())
            })
            .await
            .map_err(store_failed)
    }
}

async fn tick(timer: &mut Option<Interval>) {
    match timer {
        Some(timer) => {
            timer.tick().await;
        }
        None => std::future::pending().await,
    }
}

async fn finished(pulling: &mut Option<BoxFuture<'static, ()>>) {
    match pulling {
        Some(pulling) => pulling.await,
        None => std::future::pending().await,
    }
}

fn snapshot(
    state: &State,
    marks: &InboxSeen,
    notifies: impl Fn(ForgeId) -> bool,
    settle: impl Fn(&mut [InboxItem]),
) -> InboxSnapshot {
    let mut items = state.items.clone();
    settle(&mut items);
    InboxSnapshot {
        items: items
            .into_iter()
            .map(|item| {
                let key = inbox_item_key(&item);
                let shown = state
                    .visible
                    .as_ref()
                    .is_none_or(|keys| keys.contains(&key));
                let unseen = shown
                    && if notifies(item.provider) {
                        item.unread == Some(true)
                    } else {
                        seen::unseen(marks, &key, &item.updated_at)
                    };
                InboxSnapshotItem { item, unseen }
            })
            .collect(),
        seen: marks.clone(),
        errors: state.errors.clone(),
        linked_items: state.linked.iter().map(|(_, item)| item.clone()).collect(),
    }
}

fn failed_forges(forges: &Forges, list: &InboxList) -> Vec<ForgeId> {
    list.errors
        .keys()
        .filter_map(|name| {
            forges
                .iter()
                .map(|forge| forge.descriptor().id)
                .find(|id| *name == id.as_str())
        })
        .collect()
}

fn whole_forges(listing: &Listing, failed: &[ForgeId]) -> Vec<ForgeId> {
    listing
        .complete
        .iter()
        .copied()
        .filter(|forge| !failed.contains(forge))
        .collect()
}

fn entry(item: &InboxItem) -> InboxSeenEntry {
    InboxSeenEntry {
        key: inbox_item_key(item),
        updated_at: item.updated_at.clone(),
    }
}

fn self_item(item: &InboxItem) -> SelfActivityItem {
    SelfActivityItem {
        provider: item.provider,
        kind: item.kind,
        repo: item.repo.clone(),
        number: item.number,
        project_path: item.project_path.clone(),
    }
}

fn linked_key(repo: &str, kind: WorkItemKind, number: u64) -> String {
    format!("{}:{}:{number}", repo.trim().to_lowercase(), kind.as_str())
}

fn upsert(entries: &mut Vec<(String, InboxItem)>, key: String, item: InboxItem) {
    match entries.iter_mut().find(|(known, _)| *known == key) {
        Some((_, known)) => *known = item,
        None => entries.push((key, item)),
    }
}

fn decode_event(
    forges: &Forges,
    source: &str,
    event: String,
    key: String,
    payload: &str,
    created_at: i64,
) -> Result<WorkItemEvent, BackendError> {
    let source: ForgeId = source.parse().map_err(|error| {
        BackendError::new(
            ErrorCode::BadRequest,
            format!("the stored source {source:?} is not a forge: {error}"),
        )
    })?;
    let payload = serde_json::from_str(payload).map_err(|error| {
        BackendError::new(
            ErrorCode::BadRequest,
            format!("the stored item doesn't decode: {error}"),
        )
    })?;
    let watched = forges.get(source).is_some_and(|forge| {
        forge
            .descriptor()
            .events
            .watched()
            .any(|word| word == event)
    });
    Ok(WorkItemEvent {
        source,
        event,
        key,
        payload,
        seen_at: watched.then_some(created_at),
    })
}

fn watch_queries() -> [(&'static str, InboxQuery); 2] {
    let open = InboxQuery {
        assigned_to_me: false,
        state: StateFilter::Open,
        search: String::new(),
        review_requested: false,
    };
    [
        (
            REVIEW_REQUESTED,
            InboxQuery {
                review_requested: true,
                ..open.clone()
            },
        ),
        (
            ASSIGNED_TO_ME,
            InboxQuery {
                assigned_to_me: true,
                ..open
            },
        ),
    ]
}

impl WatchWrites {
    fn is_empty(&self) -> bool {
        self.events.is_empty()
            && self.upsert.is_empty()
            && self.remove.is_empty()
            && self.primed.is_empty()
    }

    fn add(
        &mut self,
        event: &str,
        place: &(String, String),
        items: &[&InboxItem],
        change: WatchChange,
        primed: bool,
        now: i64,
    ) -> Result<(), BackendError> {
        let (forge, scope) = place;
        for index in change.appeared {
            let item = items[index];
            let payload = serde_json::to_string(item).map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot encode an inbox event: {error}"),
                )
            })?;
            self.events.push((
                forge.clone(),
                event.to_owned(),
                watch_event_key(event, now, item),
                payload,
            ));
        }
        for (key, member) in change.upsert {
            self.upsert
                .push((forge.clone(), scope.clone(), key, member));
        }
        for key in change.remove {
            self.remove.push((forge.clone(), scope.clone(), key));
        }
        if change.primed && !primed {
            self.primed.push(place.clone());
        }
        Ok(())
    }
}

fn permanent(error: &BackendError) -> bool {
    matches!(error.code, ErrorCode::BadRequest | ErrorCode::LimitExceeded)
}

fn poll_failed(what: &str, error: &BackendError) {
    tracing::warn!(
        error_kind = %error.cause(),
        event = "inbox.poll",
        subsystem = "inbox",
        outcome = "error",
        "{what}: {error}"
    );
}

fn store_failed(error: StoreError) -> BackendError {
    error.internal("cannot read or write the inbox poll's state")
}

mod display;

mod worker;
use worker::*;

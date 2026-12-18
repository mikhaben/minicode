use minicode_kernel::LogCause;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::FutureExt;
use futures::future::{BoxFuture, Shared, join_all};

use super::helpers::{dedupe_inbox_items, group_projects_by_repo};
use super::self_activity::{SelfActivity, SelfActivityTarget};
use minicode_forges::forge::{ForgeCaps, repo_item_ref, repo_pr_ref};
use minicode_forges::helpers::{normalize_project_path, parse_timestamp_ms};
use minicode_forges::paced::{Outcome, Paced};
use minicode_forges::{
    CodeHost, Forge, ForgeError, ForgeResult, Forges, WorkItemSource, unsupported,
};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, LimitExceeded};
use minicode_protocol::ForgeId;
use minicode_protocol::inbox::{
    GithubCheckDetails, GithubChecks, InboxCommentParams, InboxConfigureParams, InboxDiff,
    InboxItem, InboxKind, InboxList, InboxQuery, InboxThread, ItemDetails, ItemQuery, ItemRef,
    ItemScope, PrAction, ProviderStatus, StateFilter, WorkItemKind,
};

const FRESH_MS: i64 = 30_000;
const ALL_LIMIT: u32 = 100;
const WATCH_PAGE: u32 = 100;
const WATCH_CAP: &str = "max_inbox_watch_page";
const NOTIFICATIONS_FRESH_MS: i64 = 60_000;
const MAX_MARK_READ: usize = 100;
const READ_HOLD_MS: i64 = 60_000 + NOTIFICATIONS_FRESH_MS;

const INBOX_MEMO_ENTRIES: usize = 16;

type Running<T> = Shared<BoxFuture<'static, ForgeResult<T>>>;

struct Pending<T> {
    id: u64,
    future: Running<T>,
}

struct Cached<T> {
    value: T,
    at: i64,
    used: u64,
}

struct Memo<T> {
    values: HashMap<String, Cached<T>>,
    running: HashMap<String, Pending<T>>,
    uses: u64,
}

impl<T> Default for Memo<T> {
    fn default() -> Memo<T> {
        Memo {
            values: HashMap::new(),
            running: HashMap::new(),
            uses: 0,
        }
    }
}

impl<T: Clone> Memo<T> {
    fn clear(&mut self) {
        self.values.clear();
        self.running.clear();
    }

    fn get(&mut self, key: &str, fresh: impl Fn(i64) -> bool) -> Option<T> {
        let cached = self.values.get_mut(key).filter(|cached| fresh(cached.at))?;
        self.uses += 1;
        cached.used = self.uses;
        Some(cached.value.clone())
    }

    fn insert(&mut self, key: String, value: T, at: i64) {
        self.uses += 1;
        let used = self.uses;
        self.values.insert(key, Cached { value, at, used });
        while self.values.len() > INBOX_MEMO_ENTRIES {
            let Some(oldest) = self
                .values
                .iter()
                .min_by_key(|(_, cached)| cached.used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.values.remove(&oldest);
        }
    }
}

#[derive(Clone, Copy)]
enum Reuse {
    Any,
    MaxAge(Option<u64>),
    Fresh,
}

struct ListEntry {
    key: String,
    list: Listing,
    fetched_at: i64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Listing {
    pub list: InboxList,
    pub complete: Vec<ForgeId>,
}

#[derive(Default)]
struct Cache {
    generation: u64,
    list: Option<ListEntry>,
    lists: HashMap<String, (u64, Shared<BoxFuture<'static, Listing>>)>,
    items: Memo<InboxItem>,
    details: Memo<ItemDetails>,
    threads: Memo<InboxThread>,
    diffs: Memo<InboxDiff>,
    notifications: HashMap<ForgeId, (Option<HashMap<String, Thread>>, i64)>,
}

#[derive(Debug, Clone)]
struct Thread {
    id: String,
    updated_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy)]
struct Held {
    read_at: Option<i64>,
    updated_ms: Option<i64>,
}

fn items(cache: &mut Cache) -> &mut Memo<InboxItem> {
    &mut cache.items
}

fn details(cache: &mut Cache) -> &mut Memo<ItemDetails> {
    &mut cache.details
}

fn threads(cache: &mut Cache) -> &mut Memo<InboxThread> {
    &mut cache.threads
}

fn diffs(cache: &mut Cache) -> &mut Memo<InboxDiff> {
    &mut cache.diffs
}

#[derive(Default)]
struct Collected {
    items: Vec<InboxItem>,
    error: Option<String>,
    capped: Option<String>,
    next: Option<String>,
    outcome: Option<Outcome>,
    complete: bool,
}

impl Collected {
    fn failed(error: ForgeError) -> Collected {
        Collected {
            error: Some(error.into_error().message),
            ..Collected::default()
        }
    }
}

struct RunningReads<'a> {
    work_items: &'a WorkItems,
    provider: ForgeId,
    ids: &'a [String],
    settled: bool,
}

impl Drop for RunningReads<'_> {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        if let Some(held) = self.work_items.reads().get_mut(&self.provider) {
            held.retain(|id, hold| hold.read_at.is_some() || !self.ids.contains(id));
        }
    }
}

#[derive(Clone)]
pub(crate) struct WorkItems {
    inner: Arc<Inner>,
}

struct Inner {
    forges: Forges,
    clock: Clock,
    paced: Paced,
    self_activity: SelfActivity,
    next_id: AtomicU64,
    cache: Mutex<Cache>,
    notifications: tokio::sync::Mutex<()>,
    reads: Mutex<HashMap<ForgeId, HashMap<String, Held>>>,
}

fn tracker_of<'a>(forge: &'a dyn Forge, operation: &str) -> ForgeResult<&'a dyn WorkItemSource> {
    forge
        .tracker()
        .ok_or_else(|| unsupported(forge.descriptor().label, operation))
}

impl WorkItems {
    pub(crate) fn new(forges: Forges, clock: Clock) -> WorkItems {
        WorkItems {
            inner: Arc::new(Inner {
                forges,
                paced: Paced::new(clock.clone()),
                self_activity: SelfActivity::new(clock.clone()),
                clock,
                next_id: AtomicU64::new(0),
                cache: Mutex::new(Cache::default()),
                notifications: tokio::sync::Mutex::new(()),
                reads: Mutex::new(HashMap::new()),
            }),
        }
    }

    fn cache(&self) -> MutexGuard<'_, Cache> {
        self.inner
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn reads(&self) -> MutexGuard<'_, HashMap<ForgeId, HashMap<String, Held>>> {
        self.inner
            .reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn forges(&self) -> &Forges {
        &self.inner.forges
    }

    pub(crate) fn paced(&self) -> &Paced {
        &self.inner.paced
    }

    pub(crate) fn self_activity(&self) -> &SelfActivity {
        &self.inner.self_activity
    }

    fn forge(
        &self,
        provider: ForgeId,
        operation: &str,
        offered: impl Fn(&ForgeCaps) -> bool,
    ) -> ForgeResult<(&dyn Forge, &dyn WorkItemSource)> {
        let forges = &self.inner.forges;
        let forge = forges
            .get(provider)
            .ok_or_else(|| unsupported(forges.label(provider), operation))?;
        if !offered(&forge.descriptor().caps) {
            return Err(unsupported(forge.descriptor().label, operation));
        }
        Ok((forge, tracker_of(forge, operation)?))
    }

    fn code_host(&self, operation: &str) -> ForgeResult<(&dyn Forge, &dyn CodeHost)> {
        self.inner
            .forges
            .code_host()
            .and_then(|forge| Some((forge, forge.code_host()?)))
            .ok_or_else(|| unsupported("This provider", operation))
    }

    pub(crate) fn polls_on_configure(&self, provider: ForgeId) -> bool {
        self.inner
            .forges
            .get(provider)
            .is_some_and(|forge| forge.descriptor().caps.poll_on_configure)
    }

    pub(crate) fn clear_cache(&self) {
        let mut cache = self.cache();
        cache.generation += 1;
        cache.list = None;
        cache.lists.clear();
        self.inner.paced.forget_repositories();
        cache.items.clear();
        cache.details.clear();
        cache.threads.clear();
        cache.diffs.clear();
        cache.notifications.clear();
    }

    pub(crate) fn notifies(&self, provider: ForgeId) -> bool {
        self.inner
            .forges
            .get(provider)
            .is_some_and(|forge| forge.descriptor().caps.notifications)
    }

    async fn memo<T: Clone + Send + Sync + 'static>(
        &self,
        pick: fn(&mut Cache) -> &mut Memo<T>,
        key: String,
        reuse: Reuse,
        fetch: BoxFuture<'static, ForgeResult<T>>,
    ) -> ForgeResult<T> {
        let now = self.inner.clock.now_ms();
        let running = {
            let mut cache = self.cache();
            let memo = pick(&mut cache);
            if let Reuse::Fresh = reuse {
                memo.values.remove(&key);
                memo.running.remove(&key);
            }
            let fresh = |at: i64| match reuse {
                Reuse::Any => true,
                Reuse::MaxAge(Some(max)) => {
                    now.saturating_sub(at) < i64::try_from(max).unwrap_or(i64::MAX)
                }
                Reuse::MaxAge(None) | Reuse::Fresh => false,
            };
            if let Some(value) = memo.get(&key, fresh) {
                return Ok(value);
            }
            match memo.running.get(&key) {
                Some(pending) => pending.future.clone(),
                None => {
                    let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
                    let this = self.clone();
                    let read_key = key.clone();
                    let future = async move {
                        let result = fetch.await;
                        let mut cache = this.cache();
                        let memo = pick(&mut cache);
                        if memo
                            .running
                            .get(&read_key)
                            .is_some_and(|pending| pending.id == id)
                        {
                            memo.running.remove(&read_key);
                            if let Ok(value) = &result {
                                let at = this.inner.clock.now_ms();
                                memo.insert(read_key, value.clone(), at);
                            }
                        }
                        result
                    }
                    .boxed()
                    .shared();
                    memo.running.insert(
                        key,
                        Pending {
                            id,
                            future: future.clone(),
                        },
                    );
                    future
                }
            }
        };
        running.await
    }

    fn read<T: Send + 'static>(
        &self,
        provider: ForgeId,
        item: &ItemRef,
        operation: &'static str,
        read: impl for<'a> FnOnce(&'a dyn WorkItemSource, &'a ItemRef) -> BoxFuture<'a, ForgeResult<T>>
        + Send
        + 'static,
    ) -> BoxFuture<'static, ForgeResult<T>> {
        let forge = self.inner.forges.shared(provider);
        let item = item.clone();
        async move {
            let Some(forge) = forge else {
                return Err(unsupported("This provider", operation));
            };
            read(tracker_of(forge.as_ref(), operation)?, &item).await
        }
        .boxed()
    }

    pub(crate) async fn status(&self, provider: ForgeId) -> ForgeResult<ProviderStatus> {
        let (_, source) = self.forge(provider, "status", |_| true)?;
        source.status().await
    }

    pub(crate) async fn configure(
        &self,
        config: &InboxConfigureParams,
    ) -> ForgeResult<ProviderStatus> {
        let (_, source) = self.forge(config.provider, "configure", |caps| caps.configure)?;
        let status = source.configure(config).await?;
        self.inner.paced.release(Some(config.provider));
        self.clear_cache();
        Ok(status)
    }

    pub(crate) async fn item(
        &self,
        provider: ForgeId,
        item: &ItemRef,
        force: bool,
    ) -> ForgeResult<InboxItem> {
        let (forge, source) = self.forge(provider, "item", |caps| caps.item)?;
        let label = forge.descriptor().label;
        let (cwd, repo, kind, number) = repo_item_ref(item, label)?;
        let mut found = if forge.descriptor().caps.cached_views {
            let fetch = self.read(provider, item, "item", |source, item| source.item(item));
            let reuse = if force {
                Reuse::MaxAge(None)
            } else {
                Reuse::Any
            };
            self.memo(items, item_key(provider, repo, kind, number), reuse, fetch)
                .await?
        } else {
            source.item(item).await?
        };
        found.project_path = normalize_project_path(cwd);
        Ok(found)
    }

    pub(crate) async fn details(
        &self,
        provider: ForgeId,
        item: &ItemRef,
        max_age_ms: Option<u64>,
    ) -> ForgeResult<ItemDetails> {
        let (forge, source) = self.forge(provider, "details", |_| true)?;
        if !forge.descriptor().caps.cached_views {
            return source.details(item).await;
        }
        let (_, repo, kind, number) = repo_item_ref(item, forge.descriptor().label)?;
        let fetch = self.read(provider, item, "details", |source, item| {
            source.details(item)
        });
        self.memo(
            details,
            item_key(provider, repo, kind, number),
            Reuse::MaxAge(max_age_ms),
            fetch,
        )
        .await
    }

    pub(crate) async fn thread(
        &self,
        provider: ForgeId,
        item: &ItemRef,
        force: bool,
        max_age_ms: Option<u64>,
    ) -> ForgeResult<InboxThread> {
        let (forge, source) = self.forge(provider, "thread", |_| true)?;
        if !forge.descriptor().caps.cached_views {
            return source.thread(item).await;
        }
        let (_, repo, kind, number) = repo_item_ref(item, forge.descriptor().label)?;
        let fetch = self.read(provider, item, "thread", |source, item| source.thread(item));
        let reuse = if force {
            Reuse::Fresh
        } else {
            Reuse::MaxAge(max_age_ms)
        };
        self.memo(
            threads,
            item_key(provider, repo, kind, number),
            reuse,
            fetch,
        )
        .await
    }

    pub(crate) async fn diff(
        &self,
        provider: ForgeId,
        item: &ItemRef,
        full_context: bool,
        max_age_ms: Option<u64>,
    ) -> ForgeResult<InboxDiff> {
        let (forge, source) = self.forge(provider, "diff", |caps| caps.diff)?;
        if !forge.descriptor().caps.cached_views {
            return source.diff(item, full_context).await;
        }
        let (_, repo, number) = repo_pr_ref(item, forge.descriptor().label)?;
        let fetch = self.read(provider, item, "diff", move |source, item| {
            source.diff(item, full_context)
        });
        let key = format!(
            "{}{}",
            item_key(provider, repo, WorkItemKind::Pr, number),
            if full_context { ":full" } else { "" }
        );
        self.memo(diffs, key, Reuse::MaxAge(max_age_ms), fetch)
            .await
    }

    pub(crate) fn check_comment(&self, params: &InboxCommentParams) -> ForgeResult<()> {
        let (_, source) = self.forge(params.provider, "comment", |_| true)?;
        source.check_comment(&params.item, &params.body, params.reply_to.as_deref())
    }

    pub(crate) async fn comment(
        &self,
        provider: ForgeId,
        item: &ItemRef,
        body: &str,
        reply_to: Option<&str>,
    ) -> ForgeResult<String> {
        let (forge, source) = self.forge(provider, "comment", |_| true)?;
        let url = source
            .comment(item, body.trim(), reply_to.map(str::trim))
            .await?;
        if forge.descriptor().caps.cached_views {
            if let (Some(repo), Some(kind), Some(number)) =
                (item.repo.as_deref(), item.kind, item.number)
            {
                let mut cache = self.cache();
                let key = item_key(provider, repo, kind, number);
                cache.threads.values.remove(&key);
                cache.threads.running.remove(&key);
            }
        } else {
            self.clear_cache();
        }
        self.inner.self_activity.record(SelfActivityTarget {
            provider,
            kind: item.kind.map(InboxKind::from),
            repo: item.repo.clone(),
            number: item.number,
            project_path: None,
        });
        Ok(url)
    }

    pub(crate) async fn pr_action(
        &self,
        cwd: &str,
        repo: &str,
        number: u64,
        action: PrAction,
    ) -> ForgeResult<InboxItem> {
        let (forge, host) = self.code_host("pull request actions")?;
        let provider = forge.descriptor().id;
        let item = host.pr_action(cwd, repo, number, action).await?;
        {
            let mut cache = self.cache();
            let now = self.inner.clock.now_ms();
            cache.items.insert(
                item_key(provider, repo, WorkItemKind::Pr, number),
                item.clone(),
                now,
            );
            if let Some(list) = &mut cache.list {
                let repo = repo.trim().to_lowercase();
                for cached in &mut list.list.list.items {
                    if cached.provider == provider
                        && cached.kind == InboxKind::Pr
                        && cached.repo.to_lowercase() == repo
                        && cached.number == number
                    {
                        *cached = InboxItem {
                            project_path: cached.project_path.clone(),
                            unread: cached.unread,
                            notification_id: cached.notification_id.clone(),
                            ..item.clone()
                        };
                    }
                }
            }
        }
        self.inner.self_activity.record(SelfActivityTarget {
            provider,
            kind: Some(InboxKind::Pr),
            repo: Some(repo.to_owned()),
            number: Some(number),
            project_path: None,
        });
        Ok(InboxItem {
            project_path: normalize_project_path(cwd),
            ..item
        })
    }

    pub(crate) async fn pr_checks(
        &self,
        cwd: &str,
        repo: &str,
        number: u64,
    ) -> ForgeResult<GithubChecks> {
        let (_, host) = self.code_host("pull request checks")?;
        host.checks(cwd, repo, number).await
    }

    pub(crate) async fn check_details(
        &self,
        cwd: &str,
        repo: &str,
        job_id: &str,
    ) -> ForgeResult<GithubCheckDetails> {
        let (_, host) = self.code_host("check details")?;
        host.check_details(cwd, repo, job_id).await
    }

    pub(crate) async fn list(
        &self,
        projects: &[String],
        query: &InboxQuery,
        force: bool,
    ) -> Listing {
        let unique = super::helpers::unique_project_paths(projects.iter().map(String::as_str));
        let key = list_key(&unique, query);
        let now = self.inner.clock.now_ms();
        let running = {
            let mut cache = self.cache();
            if !force
                && let Some(entry) = &cache.list
                && entry.key == key
                && now - entry.fetched_at < FRESH_MS
            {
                return entry.list.clone();
            }
            if let Some((_, running)) = cache.lists.get(&key) {
                running.clone()
            } else {
                let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
                let generation = cache.generation;
                let previous = cache
                    .list
                    .as_ref()
                    .filter(|entry| entry.key == key)
                    .map(|entry| entry.list.list.items.clone())
                    .unwrap_or_default();
                let this = self.clone();
                let query = query.clone();
                let read_key = key.clone();
                let running = async move {
                    let list = this.fetch(&unique, &query, previous, false).await;
                    let mut cache = this.cache();
                    if cache.generation == generation {
                        cache.list = Some(ListEntry {
                            key: read_key.clone(),
                            list: list.clone(),
                            fetched_at: this.inner.clock.now_ms(),
                        });
                    }
                    if cache
                        .lists
                        .get(&read_key)
                        .is_some_and(|(pending, _)| *pending == id)
                    {
                        cache.lists.remove(&read_key);
                    }
                    list
                }
                .boxed()
                .shared();
                cache.lists.insert(key, (id, running.clone()));
                running
            }
        };
        running.await
    }

    pub(crate) async fn list_uncached(&self, projects: &[String], query: &InboxQuery) -> Listing {
        let unique = super::helpers::unique_project_paths(projects.iter().map(String::as_str));
        self.fetch(&unique, query, Vec::new(), false).await
    }

    pub(crate) async fn list_all(&self, projects: &[String], query: &InboxQuery) -> Listing {
        let unique = super::helpers::unique_project_paths(projects.iter().map(String::as_str));
        let mut listing = self.fetch(&unique, query, Vec::new(), true).await;
        while !listing.list.next.is_empty() {
            let cursors = std::mem::take(&mut listing.list.next);
            let more = self.more(&unique, query, &cursors).await;
            listing.list.items.extend(more.items);
            listing
                .complete
                .retain(|forge| !more.errors.contains_key(forge.as_str()));
            listing.list.errors.extend(more.errors);
            listing.list.capped.extend(more.capped);
            listing.list.next = more.next;
        }
        listing.list.items = dedupe_inbox_items(std::mem::take(&mut listing.list.items), &unique);
        listing
    }

    async fn fetch(
        &self,
        unique: &[String],
        query: &InboxQuery,
        mut previous: Vec<InboxItem>,
        watch: bool,
    ) -> Listing {
        let mut errors = BTreeMap::new();
        let mut capped = BTreeMap::new();
        let mut next = BTreeMap::new();
        let mut gathered = Vec::new();
        let mut complete = Vec::new();
        for forge in self.inner.forges.iter() {
            let descriptor = forge.descriptor();
            let Some(source) = forge.tracker() else {
                continue;
            };
            let found = if descriptor.caps.search_lists {
                self.fetch_searched(forge, source, unique, query, None)
                    .await
            } else {
                self.fetch_repositories(forge, source, unique, query, watch)
                    .await
            };
            let kept = if found.items.is_empty() && found.error.is_some() {
                previous
                    .extract_if(.., |item| item.provider == descriptor.id)
                    .collect()
            } else {
                found.items
            };
            if let Some(error) = found.error {
                errors.insert(descriptor.id.as_str().to_owned(), error);
            }
            if let Some(cap) = found.capped {
                capped.insert(descriptor.id.as_str().to_owned(), cap);
            }
            if let Some(cursor) = found.next {
                next.insert(descriptor.id.as_str().to_owned(), cursor);
            }
            if found.complete {
                complete.push(descriptor.id);
            }
            gathered.extend(kept);
        }
        Listing {
            list: InboxList {
                items: dedupe_inbox_items(gathered, unique),
                errors,
                capped,
                next,
            },
            complete,
        }
    }

    pub(crate) async fn more(
        &self,
        projects: &[String],
        query: &InboxQuery,
        cursors: &BTreeMap<String, String>,
    ) -> InboxList {
        let unique = super::helpers::unique_project_paths(projects.iter().map(String::as_str));
        let mut list = InboxList::default();
        let mut gathered = Vec::new();
        for forge in self.inner.forges.iter() {
            let descriptor = forge.descriptor();
            let (Some(source), Some(cursor)) =
                (forge.tracker(), cursors.get(descriptor.id.as_str()))
            else {
                continue;
            };
            if !descriptor.caps.search_lists {
                continue;
            }
            let found = self
                .fetch_searched(forge, source, &unique, query, Some(cursor))
                .await;
            let name = descriptor.id.as_str().to_owned();
            if let Some(error) = found.error {
                list.errors.insert(name.clone(), error);
            }
            if let Some(cap) = found.capped {
                list.capped.insert(name.clone(), cap);
            }
            if let Some(cursor) = found.next {
                list.next.insert(name, cursor);
            }
            gathered.extend(found.items);
        }
        list.items = dedupe_inbox_items(gathered, &unique);
        list
    }
}

fn collect(results: Vec<ForgeResult<Vec<InboxItem>>>, preferred: &[String]) -> Collected {
    let mut batches = Vec::new();
    let mut errors = Vec::new();
    for result in results {
        match result {
            Ok(batch) => batches.push(batch),
            Err(error) => errors.push(error),
        }
    }
    let complete = errors.is_empty();
    let limited = errors.iter().find_map(|error| {
        error
            .limited()
            .map(|limited| Outcome::Limited(limited, error.error().clone()))
    });
    if batches.is_empty()
        && let Some(first) = errors.first()
    {
        return Collected {
            items: Vec::new(),
            outcome: Some(limited.unwrap_or_else(|| Outcome::of_error(first))),
            error: Some(first.error().message.clone()),
            capped: None,
            next: None,
            complete,
        };
    }
    Collected {
        items: dedupe_inbox_items(batches.into_iter().flatten().collect(), preferred),
        error: limited
            .as_ref()
            .and_then(|_| errors.first())
            .map(|error| error.error().message.clone()),
        capped: None,
        next: None,
        outcome: Some(limited.unwrap_or(Outcome::Ok)),
        complete,
    }
}

fn item_key(forge: ForgeId, repo: &str, kind: WorkItemKind, number: u64) -> String {
    format!("{forge}:{}", lookup_key(repo, kind.as_str(), number))
}

fn lookup_key(repo: &str, kind: &str, number: u64) -> String {
    format!("{}:{kind}:{number}", repo.trim().to_lowercase())
}

pub(crate) fn list_cache_key(projects: &[String], query: &InboxQuery) -> String {
    let unique = super::helpers::unique_project_paths(projects.iter().map(String::as_str));
    list_key(&unique, query)
}

fn list_key(unique: &[String], query: &InboxQuery) -> String {
    let mut paths = unique.to_vec();
    paths.sort();
    serde_json::to_string(&(
        query.assigned_to_me,
        query.state,
        query.search.trim(),
        query.review_requested,
        paths,
    ))
    .unwrap_or_default()
}

pub(crate) fn check_state(state: StateFilter) -> Result<(), BackendError> {
    if state == StateFilter::Unknown {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "unknown item state",
        ));
    }
    Ok(())
}

mod reads;

mod fetch;

#[cfg(test)]
mod tests;

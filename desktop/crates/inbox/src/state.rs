use std::collections::HashSet;
use std::time::{Duration, Instant};

use gpui::{Context, EventEmitter, Subscription, Task};
use minicode_app_client::rules::inbox::{SeenEntry, mark_error, mark_plan};
use minicode_app_client::rules::linked_activity::{
    SELF_ACTIVITY_MS, SelfActivity, consume_self_activity,
};
use minicode_app_client::rules::workspace_tabs::same_project_path;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::ForgeId;
use minicode_connection::minicode_protocol::inbox::{
    InboxDiff, InboxItem, InboxList, InboxMarkRead, InboxMarkReadParams, InboxSeenEntry,
    InboxSeenMark, InboxSeenMarkParams, InboxSnapshot, InboxThread, InboxTopic, InboxTopicParams,
    ItemDetails,
};

use crate::media::MediaCache;
use crate::read_cache::ReadCache;
use minicode_app_core::machine::Machine;

pub const LIST_FRESH: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InboxStateEvent {
    Polled,
    ThreadsRead(Vec<String>),
}

struct CachedList {
    key: String,
    list: InboxList,
    fetched: Instant,
}

pub struct InboxState {
    machine: Machine,
    snapshot: InboxSnapshot,
    problem: Option<String>,
    marking: HashSet<String>,
    cached: Option<CachedList>,
    pub(super) details: ReadCache<ItemDetails>,
    pub(super) threads: ReadCache<InboxThread>,
    pub(super) diffs: ReadCache<InboxDiff>,
    media: MediaCache,
    self_activity: Vec<SelfActivity>,
    _release: Subscription,
    _topic: Task<()>,
}

impl EventEmitter<InboxStateEvent> for InboxState {}

impl InboxState {
    pub fn new(machine: Machine, cx: &mut Context<Self>) -> Self {
        let topic = Self::follow(&machine, cx);
        let release = cx.on_release(|state: &mut InboxState, cx| {
            let drained = state.media.drain_all();
            crate::media::release_media_loads(drained, cx);
        });
        Self {
            machine,
            snapshot: InboxSnapshot::default(),
            problem: None,
            marking: HashSet::new(),
            cached: None,
            details: ReadCache::default(),
            threads: ReadCache::default(),
            diffs: ReadCache::default(),
            media: MediaCache::default(),
            self_activity: Vec::new(),
            _release: release,
            _topic: topic,
        }
    }

    fn follow(machine: &Machine, cx: &mut Context<Self>) -> Task<()> {
        let subscribed = machine.subscribe::<InboxTopic>(InboxTopicParams {}, cx);
        cx.spawn(async move |state, cx| {
            let mut subscription = match subscribed {
                Ok(subscription) => subscription,
                Err(error) => {
                    let _ = state.update(cx, |state, cx| {
                        state.problem = Some(error.to_string());
                        cx.notify();
                    });
                    return;
                }
            };
            while let Some(step) = subscription.next().await {
                let kept = state.update(cx, |state, cx| match step {
                    Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                        state.snapshot = data;
                        state.problem = None;
                        cx.emit(InboxStateEvent::Polled);
                        cx.notify();
                        true
                    }
                    Ok(_) => true,
                    Err(error) => {
                        state.problem = Some(error.to_string());
                        cx.notify();
                        false
                    }
                });
                if !matches!(kept, Ok(true)) {
                    return;
                }
            }
        })
    }

    pub fn media_cache(&self) -> &MediaCache {
        &self.media
    }

    pub fn media_cache_mut(&mut self) -> &mut MediaCache {
        &mut self.media
    }

    pub fn record_self_activity(&mut self, item: &InboxItem, now_ms: i64) {
        self.record(SelfActivity::of(item, now_ms));
    }

    pub fn record(&mut self, activity: SelfActivity) {
        let now_ms = activity.recorded_at;
        self.self_activity
            .retain(|activity| activity.recorded_at >= now_ms - SELF_ACTIVITY_MS);
        self.self_activity.push(activity);
    }

    pub fn consume_self_activity(&mut self, now_ms: i64) -> Vec<InboxItem> {
        if self.self_activity.is_empty() {
            return Vec::new();
        }
        let pending = &mut self.self_activity;
        self.snapshot
            .items
            .iter()
            .map(|entry| &entry.item)
            .chain(self.snapshot.linked_items.iter())
            .filter(|item| consume_self_activity(pending, item, now_ms))
            .cloned()
            .collect()
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    pub fn snapshot(&self) -> &InboxSnapshot {
        &self.snapshot
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    pub fn marking(&self) -> &HashSet<String> {
        &self.marking
    }

    pub fn cached(&self, key: &str) -> Option<&InboxList> {
        self.cached
            .as_ref()
            .filter(|cached| cached.key == key)
            .map(|cached| &cached.list)
    }

    pub fn fresh(&self, key: &str) -> bool {
        self.cached
            .as_ref()
            .is_some_and(|cached| cached.key == key && cached.fetched.elapsed() < LIST_FRESH)
    }

    pub fn remember(&mut self, key: String, list: InboxList) {
        self.cached = Some(CachedList {
            key,
            list,
            fetched: Instant::now(),
        });
    }

    pub fn update_cached(&mut self, read: impl Fn(&mut InboxList)) {
        if let Some(cached) = &mut self.cached {
            read(&mut cached.list);
        }
    }

    pub fn unseen(&self, projects: &[String]) -> Vec<SeenEntry> {
        self.snapshot()
            .items
            .iter()
            .filter(|entry| entry.unseen)
            .filter(|entry| {
                entry.item.project_path.is_empty()
                    || projects
                        .iter()
                        .any(|path| same_project_path(path, &entry.item.project_path))
            })
            .map(|entry| SeenEntry::of(&entry.item))
            .collect()
    }

    pub fn mark_read(
        &mut self,
        entries: Vec<SeenEntry>,
        cx: &mut Context<Self>,
    ) -> Task<(Vec<String>, Option<String>)> {
        let plan = mark_plan(&entries, &self.marking);
        let asked = plan.threads.iter().flatten().cloned().collect::<Vec<_>>();
        self.marking.extend(asked.iter().cloned());
        if !asked.is_empty() {
            cx.notify();
        }
        let seen = (!plan.seen.is_empty()).then(|| {
            self.machine.request::<InboxSeenMark>(
                InboxSeenMarkParams {
                    entries: plan
                        .seen
                        .iter()
                        .map(|(key, updated_at)| InboxSeenEntry {
                            key: key.clone(),
                            updated_at: updated_at.clone(),
                        })
                        .collect(),
                },
                cx,
            )
        });
        let batches = plan
            .threads
            .iter()
            .map(|batch| {
                (
                    batch.clone(),
                    self.machine.request::<InboxMarkRead>(
                        InboxMarkReadParams {
                            provider: ForgeId::new("github"),
                            notification_ids: batch.clone(),
                        },
                        cx,
                    ),
                )
            })
            .collect::<Vec<_>>();
        cx.spawn(async move |state, cx| {
            let seen_error = match seen {
                Some(request) => request.await.err().map(|error| error.to_string()),
                None => None,
            };
            let mut failed = HashSet::new();
            let mut reason = None::<String>;
            for (batch, request) in batches {
                match request.await {
                    Ok(answer) => {
                        for failure in answer.failed {
                            reason.get_or_insert_with(|| failure.error.message.clone());
                            failed.insert(failure.notification_id);
                        }
                    }
                    Err(error) => {
                        reason.get_or_insert_with(|| error.to_string());
                        failed.extend(batch);
                    }
                }
            }
            let marked = asked
                .iter()
                .filter(|id| !failed.contains(*id))
                .cloned()
                .collect::<Vec<_>>();
            let error = mark_error(
                asked.len(),
                marked.len(),
                failed.len(),
                reason.as_deref(),
                seen_error.as_deref(),
            );
            let _ = state.update(cx, |state, cx| {
                for id in &asked {
                    state.marking.remove(id);
                }
                if !marked.is_empty() {
                    state.read_threads(&marked);
                    cx.emit(InboxStateEvent::ThreadsRead(marked.clone()));
                }
                cx.notify();
            });
            (marked, error)
        })
    }

    fn read_threads(&mut self, ids: &[String]) {
        let read = |item: &mut minicode_connection::minicode_protocol::inbox::InboxItem| {
            if item
                .notification_id
                .as_ref()
                .is_some_and(|id| ids.contains(id))
            {
                item.unread = Some(false);
                item.notification_id = None;
            }
        };
        for entry in &mut self.snapshot.items {
            if entry
                .item
                .notification_id
                .as_ref()
                .is_some_and(|id| ids.contains(id))
            {
                entry.unseen = false;
            }
            read(&mut entry.item);
        }
        self.update_cached(|list| list.items.iter_mut().for_each(read));
    }
}

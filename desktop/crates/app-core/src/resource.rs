use std::any::TypeId;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gpui::{
    AnyWeakEntity, AnyWindowHandle, App, AppContext, Context, Entity, EntityId, EventEmitter,
    Global, Subscription, Task,
};
use minicode_app_client::rules::cwd_resource::ReadState;
use minicode_app_client::rules::paths::path_key;
use minicode_connection::minicode_protocol::Method;
use minicode_connection::minicode_protocol::git::{
    GitCwdParams, GitDiffIndex, GitDiffIndexMethod, GitDiffIndexParams, GitDiffStats,
    GitDiffStatsMethod, GitPrStatusMethod,
};

use crate::machine::Machine;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key(EntityId, String, String, &'static str);

#[derive(Clone)]
pub struct Snapshot<T> {
    pub data: Option<T>,
    pub error: Option<String>,
    pub settled: bool,
}

type Reader<T> = Rc<dyn Fn(&mut App) -> Task<Result<T, String>>>;
type Changed<T> = Rc<dyn Fn(&T, Option<&T>, &mut App)>;

#[derive(Clone, Copy)]
struct Policy {
    git: bool,
    ttl: Duration,
}

const GIT: Policy = Policy {
    git: true,
    ttl: Duration::ZERO,
};

pub const INDEX_POLL: Duration = Duration::from_secs(2);

pub struct Resource<T: 'static> {
    pub snapshot: Snapshot<T>,
    state: ReadState,
    loaded_at: Option<Instant>,
    reader: Reader<T>,
    policy: Policy,
    changed: Option<Changed<T>>,
    holders: Vec<(Weak<()>, AnyWeakEntity)>,
    reading: Option<Task<()>>,
    polling: Weak<Task<()>>,
    pollers: Vec<(Weak<()>, AnyWeakEntity, AnyWindowHandle)>,
}

struct Pool<T: 'static>(HashMap<Key, Entity<Resource<T>>>);

impl<T: 'static> Default for Pool<T> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<T: 'static> Global for Pool<T> {}

type Refresh = Rc<dyn Fn(bool, &mut App)>;

#[derive(Default)]
struct Held(HashMap<Key, Refresh>);
impl Global for Held {}

pub struct RefreshSignal;
impl EventEmitter<RefreshEvent> for RefreshSignal {}

pub struct RefreshEvent(Option<(EntityId, String, String)>);

impl RefreshEvent {
    pub fn includes(&self, machine: &Machine, cwd: &str) -> bool {
        self.0.as_ref().is_none_or(|(machines, id, path)| {
            *machines == machine.machines.entity_id()
                && *id == machine.id.0
                && path == path_key(cwd)
        })
    }
}

struct Signals(Entity<RefreshSignal>);
impl Global for Signals {}

type InvalidateFileWatches = Rc<dyn Fn(&Machine, Option<&[String]>, &mut App)>;
struct FileWatchInvalidator(InvalidateFileWatches);
impl Global for FileWatchInvalidator {}

pub fn install_file_watch_invalidator(
    hook: impl Fn(&Machine, Option<&[String]>, &mut App) + 'static,
    cx: &mut App,
) {
    cx.set_global(FileWatchInvalidator(Rc::new(hook)));
}

pub fn has_file_watch_invalidator(cx: &App) -> bool {
    cx.has_global::<FileWatchInvalidator>()
}

fn invalidate_file_watches(machine: &Machine, paths: Option<&[String]>, cx: &mut App) {
    let Some(hook) = cx
        .try_global::<FileWatchInvalidator>()
        .map(|global| global.0.clone())
    else {
        tracing::error!(
            event = "resource.missing_file_watch_invalidator",
            "file watch invalidator hook was not registered"
        );
        debug_assert!(false, "file watch invalidator hook was not registered");
        return;
    };
    hook(machine, paths, cx);
}

pub fn refresh_signal(cx: &mut App) -> Entity<RefreshSignal> {
    if let Some(signal) = cx.try_global::<Signals>() {
        return signal.0.clone();
    }
    let signal = cx.new(|_| RefreshSignal);
    cx.set_global(Signals(signal.clone()));
    signal
}

pub struct Binding<T: 'static> {
    pub source: Entity<Resource<T>>,
    _observer: Subscription,
    _hold: Rc<()>,
    _poll: Option<Rc<Task<()>>>,
}

pub fn method<M: Method>(
    machine: &Machine,
    cwd: &str,
    params: M::Params,
    cx: &mut App,
) -> Entity<Resource<M::Result>>
where
    M::Params: Clone,
    M::Result: Clone + PartialEq,
{
    let request_machine = machine.clone();
    let source = get(
        machine,
        cwd,
        std::any::type_name::<M>(),
        move |cx| {
            let read = request_machine.request::<M>(params.clone(), cx);
            cx.background_spawn(async move { read.await.map_err(crate::problem::problem) })
        },
        cx,
    );
    source.update(cx, |source, _| {
        source.policy = Policy {
            git: TypeId::of::<M>() != TypeId::of::<GitPrStatusMethod>(),
            ttl: if TypeId::of::<M>() == TypeId::of::<GitDiffStatsMethod>() {
                Duration::from_secs(30)
            } else {
                Duration::ZERO
            },
        };
    });
    source
}

pub fn index(machine: &Machine, cwd: &str, cx: &mut App) -> Entity<Resource<GitDiffIndex>> {
    let source = method::<GitDiffIndexMethod>(
        machine,
        cwd,
        GitDiffIndexParams {
            cwd: cwd.to_owned(),
            sync: None,
        },
        cx,
    );
    let (machine, cwd) = (machine.clone(), cwd.to_owned());
    source.update(cx, |source, _| {
        source.changed = Some(Rc::new(move |index, previous, cx| {
            if !index.truncated {
                let stats = method::<GitDiffStatsMethod>(
                    &machine,
                    &cwd,
                    GitCwdParams { cwd: cwd.clone() },
                    cx,
                );
                stats.update(cx, |stats, cx| {
                    stats.seed(
                        GitDiffStats {
                            files: index.total,
                            additions: index.additions,
                            deletions: index.deletions,
                        },
                        cx,
                    )
                });
            }
            if let Some(previous) = previous {
                let paths = crate::index_changes::changed_file_paths(previous, index);
                invalidate_file_watches(&machine, Some(&paths), cx);
                index_changed(&machine, &cwd, cx);
            }
        }));
    });
    source
}

pub fn get<T: Clone + PartialEq + 'static>(
    machine: &Machine,
    cwd: &str,
    kind: &'static str,
    reader: impl Fn(&mut App) -> Task<Result<T, String>> + 'static,
    cx: &mut App,
) -> Entity<Resource<T>> {
    let key = Key(
        machine.machines.entity_id(),
        machine.id.0.clone(),
        path_key(cwd).to_owned(),
        kind,
    );
    if let Some(source) = cx.default_global::<Pool<T>>().0.get(&key) {
        return source.clone();
    }
    let source = cx.new(|_| Resource {
        snapshot: Snapshot {
            data: None,
            error: None,
            settled: false,
        },
        state: ReadState::default(),
        loaded_at: None,
        reader: Rc::new(reader),
        policy: GIT,
        changed: None,
        holders: Vec::new(),
        reading: None,
        polling: Weak::new(),
        pollers: Vec::new(),
    });
    let weak = source.downgrade();
    cx.default_global::<Held>().0.insert(
        key.clone(),
        Rc::new(move |focus, cx| {
            let _ = weak.update(cx, |source, cx| {
                if !source.held() {
                    return;
                }
                if focus {
                    source.resume(cx);
                } else if source.policy.git {
                    source.read(true, cx);
                }
            });
        }),
    );
    cx.default_global::<Pool<T>>().0.insert(key, source.clone());
    source
}

pub fn follow<T: Clone + PartialEq + 'static, V: 'static>(
    binding: &mut Option<Binding<T>>,
    source: Entity<Resource<T>>,
    apply: impl Fn(&mut V, &Snapshot<T>, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) {
    if binding
        .as_ref()
        .is_some_and(|binding| binding.source == source)
    {
        source.update(cx, |source, cx| source.resume(cx));
        return;
    }
    let hold = Rc::new(());
    let owner = cx.entity().downgrade().into();
    let was_held = source.update(cx, |resource, _| {
        let held = resource.held();
        resource.holders.push((Rc::downgrade(&hold), owner));
        held
    });
    let observer = cx.observe(&source, move |view, source, cx| {
        let snapshot = source.read(cx).snapshot.clone();
        apply(view, &snapshot, cx);
    });
    *binding = Some(Binding {
        source: source.clone(),
        _observer: observer,
        _hold: hold,
        _poll: None,
    });
    if !was_held {
        source.update(cx, |source, cx| source.resume(cx));
    }
}

pub fn poll_index<V: 'static>(
    binding: &mut Binding<GitDiffIndex>,
    window: AnyWindowHandle,
    cx: &mut Context<V>,
) {
    if binding._poll.is_some() {
        return;
    }
    let owner = cx.entity().downgrade().into();
    let hold = Rc::downgrade(&binding._hold);
    binding._poll = Some(binding.source.update(cx, |resource, cx| {
        resource.pollers.push((hold, owner, window));
        if let Some(task) = resource.polling.upgrade() {
            return task;
        }
        let task = Rc::new(cx.spawn(async move |source, cx| {
            loop {
                cx.background_executor().timer(INDEX_POLL).await;
                let polled = source.update(cx, |resource, cx| {
                    resource.pollers.retain(|(hold, owner, _)| {
                        hold.strong_count() > 0 && owner.is_upgradable()
                    });
                    if resource.pollers.is_empty() {
                        resource.polling = Weak::new();
                        return false;
                    }
                    let visible = resource.pollers.iter().any(|(_, _, window)| {
                        cx.update_window(*window, |_, window, _| window.is_visible())
                            .unwrap_or(false)
                    });
                    if visible {
                        resource.read(false, cx);
                    }
                    true
                });
                if !matches!(polled, Ok(true)) {
                    return;
                }
            }
        }));
        resource.polling = Rc::downgrade(&task);
        task
    }));
}

pub fn refresh(machine: &Machine, cwd: &str, focus: bool, cx: &mut App) {
    refresh_matching(machine, cwd, focus, false, cx);
}

pub fn index_changed(machine: &Machine, cwd: &str, cx: &mut App) {
    refresh_matching(machine, cwd, false, true, cx);
}

pub fn resume_all(cx: &mut App) {
    refresh_signal(cx).update(cx, |_, cx| cx.emit(RefreshEvent(None)));
    let callbacks = cx
        .default_global::<Held>()
        .0
        .values()
        .cloned()
        .collect::<Vec<_>>();
    for refresh in callbacks {
        refresh(true, cx);
    }
}

fn refresh_matching(machine: &Machine, cwd: &str, focus: bool, skip_index: bool, cx: &mut App) {
    let path = path_key(cwd);
    refresh_signal(cx).update(cx, |_, cx| {
        cx.emit(RefreshEvent(Some((
            machine.machines.entity_id(),
            machine.id.0.clone(),
            path.to_owned(),
        ))))
    });
    let callbacks = cx
        .default_global::<Held>()
        .0
        .iter()
        .filter(|(key, _)| {
            key.0 == machine.machines.entity_id() && key.1 == machine.id.0 && key.2 == path
        })
        .filter(|(key, _)| !skip_index || key.3 != std::any::type_name::<GitDiffIndexMethod>())
        .map(|(_, refresh)| refresh.clone())
        .collect::<Vec<_>>();
    for refresh in callbacks {
        refresh(focus, cx);
    }
}

impl<T: Clone + PartialEq + 'static> Resource<T> {
    fn held(&mut self) -> bool {
        self.holders
            .retain(|(holder, owner)| holder.strong_count() > 0 && owner.is_upgradable());
        !self.holders.is_empty()
    }

    pub fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    pub fn resume(&mut self, cx: &mut Context<Self>) {
        if self
            .loaded_at
            .is_none_or(|at| at.elapsed() >= self.policy.ttl)
        {
            self.read(false, cx);
        }
    }

    pub fn seed(&mut self, data: T, cx: &mut Context<Self>) {
        self.state.seed();
        self.loaded_at = Some(Instant::now());
        self.publish(Ok(data), cx);
    }

    fn publish(&mut self, result: Result<T, String>, cx: &mut Context<Self>) {
        let previous = self
            .changed
            .as_ref()
            .and_then(|_| self.snapshot.data.clone());
        let success = result.is_ok();
        let changed = match result {
            Ok(data) => {
                let changed = self.snapshot.data.as_ref() != Some(&data)
                    || self.snapshot.error.is_some()
                    || !self.snapshot.settled;
                self.snapshot.data = Some(data);
                self.snapshot.error = None;
                changed
            }
            Err(error) => {
                self.snapshot.error = Some(error);
                true
            }
        };
        self.snapshot.settled = true;
        if changed {
            cx.notify();
            if success && let Some(on_change) = &self.changed {
                on_change(
                    self.snapshot.data.as_ref().expect("successful read"),
                    previous.as_ref(),
                    cx,
                );
            }
        }
    }

    pub fn read(&mut self, invalidated: bool, cx: &mut Context<Self>) {
        let Some(epoch) = self.state.begin(invalidated) else {
            return;
        };
        let task = (self.reader)(cx);
        self.reading = Some(cx.spawn(async move |source, cx| {
            let result = task.await;
            let _ = source.update(cx, |source, cx| {
                let (accept, pending) = source.state.complete(epoch);
                if accept {
                    source.loaded_at = Some(Instant::now());
                    source.publish(result, cx);
                }
                if pending {
                    source.read(false, cx);
                } else {
                    source.reading = None;
                }
            });
        }));
    }
}

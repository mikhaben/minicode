use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gpui::{
    AnyWeakEntity, AnyWindowHandle, App, AppContext, Context, Entity, EntityId, Global,
    Subscription, Task, Window,
};
use minicode_app_client::rules::paths::path_key;
use minicode_connection::minicode_protocol::workspace::{FilesStat, StatParams};

use minicode_app_core::machine::Machine;
use minicode_app_core::resource::install_file_watch_invalidator;

const MAX_PATHS: usize = 64;

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;

type Key = (EntityId, String);
type Callback = Rc<dyn Fn(&mut App)>;
type Hold = (Weak<()>, AnyWeakEntity);

struct Listener {
    hold: Hold,
    changed: Callback,
}

struct Entry {
    path: String,
    mtime: Option<Option<u64>>,
    unobserved: bool,
    listeners: Vec<Listener>,
}

struct WatchedWindow {
    handle: AnyWindowHandle,
    visible: bool,
    holds: Vec<Hold>,
    _activation: Subscription,
    _visibility: Subscription,
}

enum Request {
    All,
    Paths(Vec<String>),
}

struct Watch {
    machine: Machine,
    files: Vec<Entry>,
    reading: Option<Task<()>>,
    queued: Option<Request>,
    windows: Vec<WatchedWindow>,
    polling: Weak<Task<()>>,
}

#[derive(Default)]
struct Pool(HashMap<Key, Entity<Watch>>);

impl Global for Pool {}

pub struct Binding {
    source: Entity<Watch>,
    hold: Rc<()>,
    owner: AnyWeakEntity,
    _poll: Option<Rc<Task<()>>>,
}

fn key(machine: &Machine) -> Key {
    (machine.machines.entity_id(), machine.id.0.clone())
}

fn source(machine: &Machine, cx: &mut App) -> Entity<Watch> {
    let key = key(machine);
    if let Some(source) = cx.default_global::<Pool>().0.get(&key) {
        return source.clone();
    }
    let source = cx.new(|_| Watch {
        machine: machine.clone(),
        files: Vec::new(),
        reading: None,
        queued: None,
        windows: Vec::new(),
        polling: Weak::new(),
    });
    cx.default_global::<Pool>().0.insert(key, source.clone());
    source
}

fn live((hold, owner): &Hold) -> bool {
    hold.strong_count() > 0 && owner.is_upgradable()
}

pub fn follow<V: 'static>(
    machine: &Machine,
    path: &str,
    cx: &mut Context<V>,
    changed: fn(&mut V, &mut Context<V>),
) -> Binding {
    let source = source(machine, cx);
    let hold = Rc::new(());
    let view = cx.entity().downgrade();
    let owner: AnyWeakEntity = view.clone().into();
    let changed = Rc::new(move |cx: &mut App| {
        let _ = view.update(cx, changed);
    });
    source.update(cx, |source, cx| {
        source.prune();
        let index = source.files.iter().position(|file| file.path == path);
        let index = index.unwrap_or_else(|| {
            source.files.push(Entry {
                path: path.into(),
                mtime: None,
                unobserved: true,
                listeners: Vec::new(),
            });
            source.files.len() - 1
        });
        source.files[index].listeners.push(Listener {
            hold: (Rc::downgrade(&hold), owner.clone()),
            changed,
        });
        if source.visible() {
            source.read(Request::Paths(vec![path.into()]), cx);
        }
    });
    Binding {
        source,
        hold,
        owner,
        _poll: None,
    }
}

pub fn in_window<V: 'static>(binding: &mut Binding, window: &mut Window, cx: &mut Context<V>) {
    if binding._poll.is_some() {
        return;
    }
    let hold = (Rc::downgrade(&binding.hold), binding.owner.clone());
    binding._poll = Some(binding.source.update(cx, |source, cx| {
        source.prune();
        let handle = window.window_handle();
        if let Some(watched) = source
            .windows
            .iter_mut()
            .find(|watched| watched.handle == handle)
        {
            watched.visible = window.is_visible();
            watched.holds.push(hold);
        } else {
            source.windows.push(WatchedWindow {
                handle,
                visible: window.is_visible(),
                holds: vec![hold],
                _activation: cx.observe_window_activation(window, |source, window, cx| {
                    if window.is_window_active() {
                        if let Some(watched) = source
                            .windows
                            .iter_mut()
                            .find(|watched| watched.handle == window.window_handle())
                        {
                            watched.visible = window.is_visible();
                        }
                        source.prune();
                        source.read(Request::All, cx);
                    }
                }),
                _visibility: cx.observe_window_visibility(window, |source, _, window, cx| {
                    if let Some(watched) = source
                        .windows
                        .iter_mut()
                        .find(|watched| watched.handle == window.window_handle())
                    {
                        watched.visible = window.is_visible();
                    }
                    source.prune();
                    if window.is_visible() {
                        source.read(Request::All, cx);
                    }
                }),
            });
        }
        if let Some(task) = source.polling.upgrade() {
            return task;
        }
        let task = Rc::new(cx.spawn(async move |source, cx| {
            loop {
                cx.background_executor().timer(super::POLL_INTERVAL).await;
                let running = source.update(cx, |source, cx| {
                    source.prune();
                    if source.windows.is_empty() {
                        source.polling = Weak::new();
                        return false;
                    }
                    if source.visible() {
                        source.read(Request::All, cx);
                    }
                    true
                });
                if !matches!(running, Ok(true)) {
                    return;
                }
            }
        }));
        source.polling = Rc::downgrade(&task);
        task
    }));
}

pub fn nudge(machine: &Machine, paths: Option<&[String]>, cx: &mut App) {
    let source = cx.default_global::<Pool>().0.get(&key(machine)).cloned();
    if let Some(source) = source {
        source.update(cx, |source, cx| {
            source.prune();
            if source.visible() {
                let request = source.request(paths);
                source.read(request, cx);
            }
        });
    }
}

pub fn install(cx: &mut App) {
    install_file_watch_invalidator(invalidate, cx);
}

pub fn invalidate(machine: &Machine, paths: Option<&[String]>, cx: &mut App) {
    let source = cx.default_global::<Pool>().0.get(&key(machine)).cloned();
    if let Some(source) = source {
        source.update(cx, |source, cx| {
            source.prune();
            let request = source.request(paths);
            let selected = source.paths(&request);
            for file in &mut source.files {
                if selected.contains(&file.path) {
                    file.mtime = None;
                    file.unobserved = false;
                    notify(file, cx);
                }
            }
            if source.visible() {
                source.read(request, cx);
            }
        });
    }
}

pub fn invalidate_everywhere(paths: Option<&[String]>, cx: &mut App) {
    let sources = cx
        .default_global::<Pool>()
        .0
        .values()
        .cloned()
        .collect::<Vec<_>>();
    for source in sources {
        let machine = source.read(cx).machine.clone();
        let local = machine.id == minicode_connection::machines::MachineId::local();
        let paths = paths.map(|paths| {
            paths
                .iter()
                .filter_map(|path| {
                    let (env, path) = minicode_app_core::scope::host_path(path);
                    let matches = match env {
                        None => local,
                        Some(env) => !local && env == machine.id.0,
                    };
                    matches.then_some(path)
                })
                .collect::<Vec<_>>()
        });
        invalidate(&machine, paths.as_deref(), cx);
    }
}

pub fn sync<V: 'static>(binding: &Binding, path: &str, cx: &mut Context<V>) {
    let path = path.to_owned();
    binding.source.update(cx, |source, cx| {
        let read = source.machine.request::<FilesStat>(
            StatParams {
                paths: vec![path.clone()],
            },
            cx,
        );
        cx.spawn(async move |source, cx| {
            if let Ok(times) = read.await {
                let _ = source.update(cx, |source, _| {
                    source.prune();
                    for time in times.files {
                        if let Some(file) =
                            source.files.iter_mut().find(|file| file.path == time.path)
                        {
                            file.mtime = Some(time.mtime_ms);
                            file.unobserved = false;
                        }
                    }
                });
            }
        })
        .detach();
    });
}

fn notify(file: &Entry, cx: &mut App) {
    for listener in &file.listeners {
        let (hold, owner) = listener.hold.clone();
        let callback = listener.changed.clone();
        cx.defer(move |cx| {
            if live(&(hold, owner)) {
                callback(cx);
            }
        });
    }
}

impl Watch {
    fn prune(&mut self) {
        self.files.retain_mut(|file| {
            file.listeners.retain(|listener| live(&listener.hold));
            !file.listeners.is_empty()
        });
        self.windows.retain_mut(|window| {
            window.holds.retain(live);
            !window.holds.is_empty()
        });
    }

    fn visible(&self) -> bool {
        self.windows.is_empty() || self.windows.iter().any(|window| window.visible)
    }

    fn request(&self, paths: Option<&[String]>) -> Request {
        match paths {
            None => Request::All,
            Some(paths) => {
                let mut watched = Vec::new();
                for path in paths {
                    for file in &self.files {
                        if path_key(path) == path_key(&file.path) && !watched.contains(&file.path) {
                            watched.push(file.path.clone());
                        }
                    }
                }
                Request::Paths(watched)
            }
        }
    }

    fn paths(&self, request: &Request) -> Vec<String> {
        match request {
            Request::All => self.files.iter().map(|file| file.path.clone()).collect(),
            Request::Paths(paths) => paths
                .iter()
                .filter(|path| self.files.iter().any(|file| &file.path == *path))
                .cloned()
                .collect(),
        }
    }

    fn read(&mut self, request: Request, cx: &mut Context<Self>) {
        if self.reading.is_some() {
            self.queued = Some(match (self.queued.take(), request) {
                (Some(Request::All), _) | (_, Request::All) => Request::All,
                (previous, Request::Paths(paths)) => {
                    let mut joined = match previous {
                        Some(Request::Paths(paths)) => paths,
                        _ => Vec::new(),
                    };
                    for path in paths {
                        if !joined.contains(&path) {
                            joined.push(path);
                        }
                    }
                    Request::Paths(joined)
                }
            });
            return;
        }
        let paths = self.paths(&request);
        if paths.is_empty() {
            return;
        }
        let machine = self.machine.clone();
        self.reading = Some(cx.spawn(async move |source, cx| {
            let paths = source
                .update(
                    cx,
                    |source, _| {
                        if source.visible() { paths } else { Vec::new() }
                    },
                )
                .unwrap_or_default();
            for paths in paths.chunks(MAX_PATHS) {
                let task = cx.update(|cx| {
                    machine.request::<FilesStat>(
                        StatParams {
                            paths: paths.to_vec(),
                        },
                        cx,
                    )
                });
                let Ok(times) = task.await else {
                    break;
                };
                if source
                    .update(cx, |source, cx| {
                        source.prune();
                        for time in times.files {
                            if let Some(file) =
                                source.files.iter_mut().find(|file| file.path == time.path)
                            {
                                let previous = file.mtime.replace(time.mtime_ms);
                                let first = std::mem::take(&mut file.unobserved);
                                if first
                                    || previous.is_some_and(|previous| previous != time.mtime_ms)
                                {
                                    notify(file, cx);
                                }
                            }
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = source.update(cx, |source, cx| {
                source.reading = None;
                if let Some(next) = source.queued.take() {
                    source.read(next, cx);
                }
            });
        }));
    }
}

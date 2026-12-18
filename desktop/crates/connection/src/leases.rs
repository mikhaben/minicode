use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{App, AppContext, Context, Entity, Global, Subscription, Task};
use minicode_client::Step;
use minicode_protocol::{EndReason, Topic};

use crate::machines::{MachineId, Machines};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadState<T> {
    Loading,
    Live(T),
    Stale(T),
    Error(String),
}

impl<T> ReadState<T> {
    pub fn value(&self) -> Option<&T> {
        match self {
            ReadState::Live(value) | ReadState::Stale(value) => Some(value),
            ReadState::Loading | ReadState::Error(_) => None,
        }
    }
}

type Key = (MachineId, String);

struct Entry<V> {
    state: ReadState<V>,
    holders: usize,
    generation: u64,
    offline: bool,
    _follow: Option<Task<()>>,
}

enum Next<V> {
    Value(V),
    Offline,
    Failed(String),
}

pub struct Leases<T: Topic> {
    entries: Rc<RefCell<HashMap<Key, Entry<T::Snapshot>>>>,
    removals: Option<Subscription>,
    generations: u64,
}

pub struct Lease {
    _release: Subscription,
}

struct Shared<T: Topic>(Entity<Leases<T>>);

impl<T: Topic> Global for Shared<T> {}

impl<T> Leases<T>
where
    T: Topic<Event = <T as Topic>::Snapshot>,
    T::Snapshot: Clone + PartialEq + 'static,
{
    pub fn shared(cx: &mut App) -> Entity<Leases<T>> {
        if let Some(shared) = cx.try_global::<Shared<T>>() {
            return shared.0.clone();
        }
        let leases = cx.new(|_| Leases {
            entries: Rc::default(),
            removals: None,
            generations: 0,
        });
        cx.set_global(Shared(leases.clone()));
        leases
    }

    pub fn state(&self, machine: &MachineId, key: &str) -> ReadState<T::Snapshot> {
        self.entries
            .borrow()
            .get(&(machine.clone(), key.to_owned()))
            .map_or(ReadState::Loading, |entry| entry.state.clone())
    }

    pub fn acquire(
        &mut self,
        machines: &Entity<Machines>,
        machine: &MachineId,
        key: String,
        params: T::Params,
        cx: &mut Context<Self>,
    ) -> Lease {
        if self.removals.is_none() {
            self.removals = Some(cx.observe(machines, |leases, machines, cx| {
                let removed: std::collections::HashSet<MachineId> = {
                    let machines = machines.read(cx);
                    leases
                        .entries
                        .borrow()
                        .keys()
                        .filter(|(machine, _)| !machines.knows(machine))
                        .map(|(machine, _)| machine.clone())
                        .collect()
                };
                for machine in removed {
                    leases.forget_machine(&machine, cx);
                }
            }));
        }
        let slot = (machine.clone(), key);
        let opened = self.entries.borrow().get(&slot).map(|entry| entry.offline);
        match opened {
            None => {
                let (state, follow) = match self.follow(machines, slot.clone(), params, cx) {
                    Ok(follow) => (ReadState::Loading, Some(follow)),
                    Err(message) => (ReadState::Error(message), None),
                };
                self.generations += 1;
                self.entries.borrow_mut().insert(
                    slot.clone(),
                    Entry {
                        state,
                        holders: 0,
                        generation: self.generations,
                        offline: false,
                        _follow: follow,
                    },
                );
            }
            Some(true) => {
                if let Ok(follow) = self.follow(machines, slot.clone(), params, cx)
                    && let Some(entry) = self.entries.borrow_mut().get_mut(&slot)
                {
                    entry.offline = false;
                    entry._follow = Some(follow);
                }
            }
            Some(false) => {}
        }
        let generation = self.entries.borrow_mut().get_mut(&slot).map(|entry| {
            entry.holders += 1;
            entry.generation
        });
        let entries = Rc::downgrade(&self.entries);
        Lease {
            _release: Subscription::new(move || {
                let Some(entries) = entries.upgrade() else {
                    return;
                };
                let closed = {
                    let mut entries = entries.borrow_mut();
                    let last = entries
                        .get_mut(&slot)
                        .filter(|entry| Some(entry.generation) == generation)
                        .is_some_and(|entry| {
                            entry.holders -= 1;
                            entry.holders == 0
                        });
                    last.then(|| entries.remove(&slot)).flatten()
                };
                drop(closed);
            }),
        }
    }

    pub fn forget_machine(&mut self, machine: &MachineId, cx: &mut Context<Self>) {
        let closed: Vec<Entry<T::Snapshot>> = {
            let mut entries = self.entries.borrow_mut();
            let keys: Vec<Key> = entries
                .keys()
                .filter(|key| key.0 == *machine)
                .cloned()
                .collect();
            keys.iter().filter_map(|key| entries.remove(key)).collect()
        };
        drop(closed);
        cx.notify();
    }

    fn follow(
        &self,
        machines: &Entity<Machines>,
        slot: Key,
        params: T::Params,
        cx: &mut Context<Self>,
    ) -> Result<Task<()>, String> {
        let mut subscription = machines
            .read(cx)
            .subscribe::<T>(&slot.0, params)
            .map_err(|error| error.to_string())?;
        Ok(cx.spawn(async move |leases, cx| {
            while let Some(step) = subscription.next().await {
                let next = match step {
                    Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => Next::Value(data),
                    Ok(Step::End {
                        reason: EndReason::EnvironmentOffline,
                        ..
                    }) => Next::Offline,
                    Ok(Step::End { reason, .. }) => {
                        Next::Failed(format!("{} ended: {reason:?}", T::NAME))
                    }
                    Ok(_) => continue,
                    Err(error) => Next::Failed(error.to_string()),
                };
                let ended = !matches!(next, Next::Value(_));
                if leases
                    .update(cx, |leases, cx| leases.publish(&slot, next, cx))
                    .is_err()
                    || ended
                {
                    return;
                }
            }
        }))
    }

    fn publish(&mut self, slot: &Key, next: Next<T::Snapshot>, cx: &mut Context<Self>) {
        let mut entries = self.entries.borrow_mut();
        let Some(entry) = entries.get_mut(slot) else {
            return;
        };
        let state = match next {
            Next::Value(value) => ReadState::Live(value),
            Next::Offline => {
                entry.offline = true;
                match entry.state.value() {
                    Some(previous) => ReadState::Stale(previous.clone()),
                    None => ReadState::Error(format!(
                        "{} ended: {:?}",
                        T::NAME,
                        EndReason::EnvironmentOffline
                    )),
                }
            }
            Next::Failed(message) => match entry.state.value() {
                Some(previous) => ReadState::Stale(previous.clone()),
                None => ReadState::Error(message),
            },
        };
        if entry.state == state {
            return;
        }
        entry.state = state;
        drop(entries);
        cx.notify();
    }
}

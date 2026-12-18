use std::collections::HashMap;
use std::time::Duration;

use futures::channel::mpsc::{UnboundedSender, unbounded};
use futures::stream::FuturesUnordered;
use futures::{FutureExt, StreamExt, select_biased};
use gpui::{App, AppContext, Entity, EntityId, Global, Subscription, Task, WeakEntity, Window};
use minicode_protocol::backend::NoParams;
use minicode_protocol::remote::MachinesRetry;

use crate::machines::{MachineId, Machines};

#[cfg(target_os = "macos")]
#[allow(
    unsafe_code,
    reason = "Network.framework exposes its path monitor through a C and block ABI"
)]
mod macos;

#[derive(Clone, Copy, Debug)]
pub enum Signal {
    Network(bool),
    Focus,
    Visibility(bool),
    SystemWake,
    SleepTick,
}

pub trait SignalSource {
    fn subscribe(
        &self,
        sender: UnboundedSender<Signal>,
        cx: &mut App,
    ) -> Result<Subscription, String>;
}

pub struct SystemSignals;

impl SignalSource for SystemSignals {
    fn subscribe(
        &self,
        sender: UnboundedSender<Signal>,
        _cx: &mut App,
    ) -> Result<Subscription, String> {
        #[cfg(target_os = "macos")]
        {
            macos::subscribe(sender)
        }
        #[cfg(not(target_os = "macos"))]
        {
            drop(sender);
            Ok(Subscription::new(|| {}))
        }
    }
}

#[derive(Default)]
struct Network {
    online: Option<bool>,
}

impl Network {
    fn retries(&mut self, signal: Signal) -> bool {
        match signal {
            Signal::Network(online) => self.online.replace(online) == Some(false) && online,
            Signal::Focus | Signal::Visibility(true) => true,
            Signal::Visibility(false) | Signal::SystemWake | Signal::SleepTick => false,
        }
    }
}

struct Connectivity {
    sender: UnboundedSender<Signal>,
    _pump: Task<()>,
    _source: Subscription,
    _wake: Subscription,
    _ticker: Task<()>,
}

impl Connectivity {
    fn new(
        machines: &Entity<Machines>,
        source: &dyn SignalSource,
        cx: &mut App,
    ) -> Result<Self, String> {
        let (sender, mut signals) = unbounded();
        let source = source.subscribe(sender.clone(), cx)?;
        let wake_sender = sender.clone();
        let wake = cx.on_system_wake(move |_| {
            let _ = wake_sender.unbounded_send(Signal::SystemWake);
        });
        let tick_sender = sender.clone();
        let clock = cx.background_executor().clone();
        let now = machines.read(cx).recovery_clock.clone();
        let mut last_tick = now();
        let ticker = cx.spawn(async move |_| {
            loop {
                clock.timer(Duration::from_secs(5)).await;
                if tick_sender.unbounded_send(Signal::SleepTick).is_err() {
                    return;
                }
            }
        });
        let machines = machines.downgrade();
        let pump = cx.spawn(async move |cx| {
            let mut network = Network::default();
            let mut requests = FuturesUnordered::new();
            loop {
                let signal = select_biased! {
                    signal = signals.next().fuse() => signal,
                    _ = requests.select_next_some() => continue,
                };
                let Some(signal) = signal else {
                    return;
                };
                let retry = network.retries(signal);
                let short = match signal {
                    Signal::Network(_) => retry,
                    Signal::SystemWake => true,
                    Signal::SleepTick => {
                        let current = now();
                        let gap =
                            current.saturating_duration_since(last_tick) > Duration::from_secs(15);
                        last_tick = current;
                        gap
                    }
                    _ => false,
                };
                if let Signal::Network(online) = signal {
                    let _ = machines.update(cx, |machines, _| machines.set_online(online));
                }
                if retry || short {
                    let _ = machines.read_with(cx, |machines, _| machines.wake_peers(short));
                }
                if !retry {
                    continue;
                }
                let request = machines.read_with(cx, |machines, cx| {
                    machines.wake(&MachineId::local());
                    machines.request::<MachinesRetry>(&MachineId::local(), NoParams {}, cx)
                });
                let Ok(request) = request else {
                    return;
                };
                requests.push(request);
            }
        });
        Ok(Self {
            sender,
            _pump: pump,
            _source: source,
            _wake: wake,
            _ticker: ticker,
        })
    }

    fn bind(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Binding {
        let (activation, visibility) = this.update(cx, |state, cx| {
            let activation = cx.observe_window_activation(window, |state, window, _| {
                if window.is_window_active() {
                    let _ = state.sender.unbounded_send(Signal::Focus);
                }
            });
            let sender = state.sender.clone();
            let visibility = window.observe_window_visibility(move |visibility, _, _| {
                let _ = sender.unbounded_send(Signal::Visibility(visibility.is_visible()));
            });
            (activation, visibility)
        });
        Binding {
            _state: this.clone(),
            _activation: activation,
            _visibility: visibility,
        }
    }
}

pub struct Binding {
    _state: Entity<Connectivity>,
    _activation: Subscription,
    _visibility: Subscription,
}

#[derive(Default)]
struct Installed(HashMap<EntityId, WeakEntity<Connectivity>>);

impl Global for Installed {}

pub fn install(
    machines: &Entity<Machines>,
    window: &mut Window,
    cx: &mut App,
) -> Result<Binding, String> {
    install_with_source(machines, &SystemSignals, window, cx)
}

pub fn install_with_source(
    machines: &Entity<Machines>,
    source: &dyn SignalSource,
    window: &mut Window,
    cx: &mut App,
) -> Result<Binding, String> {
    let existing = cx
        .try_global::<Installed>()
        .and_then(|installed| installed.0.get(&machines.entity_id()))
        .and_then(WeakEntity::upgrade);
    let state = match existing {
        Some(state) => state,
        None => {
            let state = Connectivity::new(machines, source, cx)?;
            let state = cx.new(|_| state);
            if !cx.has_global::<Installed>() {
                cx.set_global(Installed::default());
            }
            let installed = cx.global_mut::<Installed>();
            installed.0.retain(|_, state| state.upgrade().is_some());
            installed.0.insert(machines.entity_id(), state.downgrade());
            state
        }
    };
    Ok(Connectivity::bind(&state, window, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_offline_to_online_edge_retries_without_an_initial_hint() {
        let mut network = Network::default();
        assert!(!network.retries(Signal::Network(true)));
        assert!(!network.retries(Signal::Network(true)));
        assert!(!network.retries(Signal::Network(false)));
        assert!(network.retries(Signal::Network(true)));
        assert!(!network.retries(Signal::Network(true)));
    }

    #[test]
    fn focus_and_visible_each_retry_without_a_throttle_or_a_hidden_hint() {
        let mut network = Network::default();
        assert!(!network.retries(Signal::Visibility(false)));
        assert!(network.retries(Signal::Visibility(true)));
        assert!(network.retries(Signal::Focus));
        assert!(network.retries(Signal::Focus));
        assert!(network.retries(Signal::Visibility(true)));
    }
}

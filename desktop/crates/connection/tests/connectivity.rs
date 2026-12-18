mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::channel::mpsc::UnboundedSender;
use gpui::{
    App, AppContext, Context, Render, Subscription, TestAppContext, Window, WindowVisibility,
};
use minicode_connection::connectivity::{Binding, Signal, SignalSource, install_with_source};
use minicode_connection::link::{
    ConnectInfo, ConnectInfoSource, HeldRetries, InfoError, InfoFuture, MachineStatus,
};
use minicode_connection::machines::{Bridge, MachineId, Machines};
use minicode_connection::minicode_client::Observed;
use minicode_connection::minicode_protocol::AppId;
use minicode_connection::minicode_protocol::minibot::MINIBOT_APP;
use serde_json::{Value, json};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

#[derive(Clone, Default)]
struct Signals {
    sender: Rc<RefCell<Option<UnboundedSender<Signal>>>>,
    starts: Rc<Cell<usize>>,
    stops: Rc<Cell<usize>>,
}

impl Signals {
    fn send(&self, signal: Signal) {
        self.sender
            .borrow()
            .as_ref()
            .expect("subscribed")
            .unbounded_send(signal)
            .expect("listening");
    }
}

impl SignalSource for Signals {
    fn subscribe(
        &self,
        sender: UnboundedSender<Signal>,
        _: &mut App,
    ) -> Result<Subscription, String> {
        self.starts.set(self.starts.get() + 1);
        *self.sender.borrow_mut() = Some(sender);
        let stops = self.stops.clone();
        Ok(Subscription::new(move || stops.set(stops.get() + 1)))
    }
}

struct Root(Option<Binding>);

const REACT_LIVENESS: &str = "packages/host/src/connector/connector.ts:100-101,283-316,550-561";

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        gpui::div()
    }
}

struct RetryInfo {
    first: AtomicBool,
    info: ConnectInfo,
}

impl ConnectInfoSource for RetryInfo {
    fn connect_info(&self) -> InfoFuture {
        if self.first.swap(false, Ordering::SeqCst) {
            Box::pin(async { Err(InfoError::Unavailable("synthetic first attempt".into())) })
        } else {
            self.info.connect_info()
        }
    }
}

async fn frame(runtime: &Runtime, frames: &mut UnboundedReceiver<(bool, Value)>) -> (bool, Value) {
    let timeout = {
        let _runtime = runtime.enter();
        tokio::time::timeout(Duration::from_secs(15), frames.recv())
    };
    timeout
        .await
        .expect("a wire frame within the support flow deadline")
        .expect("the observer lives")
}

async fn hint(runtime: &Runtime, frames: &mut UnboundedReceiver<(bool, Value)>, succeeds: bool) {
    let request = loop {
        let (sent, frame) = frame(runtime, frames).await;
        if sent && frame["method"] == "machines.retry" {
            break frame;
        }
    };
    assert_eq!(request["params"], json!({}));
    assert!(
        request.get("env").is_none(),
        "only the local primary gets the hint: {request}"
    );
    loop {
        let (sent, frame) = frame(runtime, frames).await;
        if !sent && frame["id"] == request["id"] {
            assert_eq!(frame.get("err").is_none(), succeeds, "{frame}");
            return;
        }
    }
}

fn bind(
    cx: &mut TestAppContext,
    machines: &gpui::Entity<Machines>,
    signals: &Signals,
) -> gpui::WindowHandle<Root> {
    let window = cx.add_window(|_, _| Root(None));
    window
        .update(cx, |root, window, cx| {
            root.0 = Some(
                install_with_source(machines, signals, window, cx).expect("synthetic connectivity"),
            );
        })
        .expect("window");
    window
}

async fn ping(runtime: &Runtime, frames: &mut UnboundedReceiver<(bool, Value)>) {
    loop {
        let (sent, frame) = frame(runtime, frames).await;
        if sent && frame["method"] == "backend.ping" {
            return;
        }
    }
}

fn pause_executor(cx: &mut TestAppContext, elapsed: Duration) {
    cx.executor()
        .dispatcher()
        .as_test()
        .expect("test dispatcher")
        .scheduler()
        .clock()
        .advance(elapsed);
    cx.run_until_parked();
}

struct Opened {
    runtime: Runtime,
    _server: support::MockServer,
    machines: gpui::Entity<Machines>,
    frames: UnboundedReceiver<(bool, Value)>,
    pings: Arc<std::sync::atomic::AtomicUsize>,
    id: MachineId,
}

impl Opened {
    async fn new(cx: &mut TestAppContext, id: MachineId) -> Self {
        cx.executor().allow_parking();
        cx.disable_accessibility();
        cx.skip_drawing();
        let runtime = minicode_connection::runtime().expect("runtime");
        let server = support::serve_manual("demo");
        let fault = support::mock_fault::FaultControl::open(runtime.handle(), &server);
        fault.send(json!({"action":"hold", "method":"backend.ping"}));
        let (sender, frames) = unbounded_channel();
        let pings = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = pings.clone();
        let mut options = support::options();
        options.observer = Some(Arc::new(move |observed| {
            let (sent, text) = match observed {
                Observed::Sent(text) => (true, text),
                Observed::Received(text) => (false, text),
                _ => return,
            };
            let frame: Value = serde_json::from_str(text).expect("JSON frame");
            if sent && frame["method"] == "backend.ping" {
                counted.fetch_add(1, Ordering::SeqCst);
            }
            let _ = sender.send((sent, frame));
        }));
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
        machines.update(cx, |machines, cx| {
            machines.time_recovery(cx.background_executor().clone());
            machines.time_retries(Arc::new(HeldRetries::default()));
            machines.connect_url(id.clone(), server.url.clone(), server.ticket.clone(), cx);
        });
        cx.condition(&machines, |machines, _| {
            matches!(machines.status(&id), Some(MachineStatus::Open { .. }))
        })
        .await;
        cx.run_until_parked();
        Self {
            runtime,
            _server: server,
            machines,
            frames,
            pings,
            id,
        }
    }

    fn open(&self, cx: &TestAppContext) -> bool {
        self.machines.read_with(cx, |machines, _| {
            matches!(machines.status(&self.id), Some(MachineStatus::Open { .. }))
        })
    }

    fn stop(&self, cx: &mut TestAppContext) {
        self.machines
            .update(cx, |machines, cx| machines.disconnect(&self.id, cx));
    }

    fn checking(&self, cx: &TestAppContext) -> bool {
        self.machines
            .read_with(cx, |machines, _| machines.checking(&self.id))
    }
}

#[gpui::test]
async fn network_return_coalesces_the_peer_probe_and_expires_at_six_seconds(
    cx: &mut TestAppContext,
) {
    let mut fixture = Opened::new(cx, MachineId("paired".into())).await;
    let signals = Signals::default();
    let window = bind(cx, &fixture.machines, &signals);
    signals.send(Signal::Focus);
    cx.run_until_parked();
    assert_eq!(
        fixture.pings.load(Ordering::SeqCst),
        0,
        "{REACT_LIVENESS}: a fresh peer is not probed on plain focus"
    );
    signals.send(Signal::Network(false));
    signals.send(Signal::Network(true));
    signals.send(Signal::Network(true));
    ping(&fixture.runtime, &mut fixture.frames).await;
    cx.run_until_parked();
    assert_eq!(
        fixture.pings.load(Ordering::SeqCst),
        1,
        "{REACT_LIVENESS}: an in-flight probe is not duplicated or extended"
    );
    assert!(
        fixture.checking(cx),
        "an open socket under a probe reads as checking"
    );
    cx.executor().advance_clock(Duration::from_millis(5999));
    cx.run_until_parked();
    assert!(fixture.open(cx), "six full seconds are allowed");
    assert!(
        fixture.checking(cx),
        "a slow answer keeps the socket and the check past two seconds"
    );
    cx.executor().advance_clock(Duration::from_millis(1));
    cx.condition(&fixture.machines, |machines, _| matches!(machines.status(&fixture.id), Some(MachineStatus::Reconnecting { reason, .. }) if reason == "unresponsive")).await;
    assert!(
        !fixture.checking(cx),
        "a dropped socket is reconnecting, not checking"
    );
    window
        .update(cx, |root, _, _| root.0 = None)
        .expect("release binding");
    fixture.stop(cx);
}

#[gpui::test]
async fn the_source_probes_after_ten_seconds_and_any_inbound_frame_answers_it(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{ProjectsList, ProjectsListParams};
    let mut fixture = Opened::new(cx, MachineId::local()).await;
    cx.executor().advance_clock(Duration::from_millis(9999));
    cx.run_until_parked();
    assert_eq!(
        fixture.pings.load(Ordering::SeqCst),
        0,
        "{REACT_LIVENESS}: no idle probe early"
    );
    cx.executor().advance_clock(Duration::from_millis(1));
    ping(&fixture.runtime, &mut fixture.frames).await;
    cx.run_until_parked();
    assert!(fixture.checking(cx), "an idle probe reads as checking");
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    let request = fixture.machines.read_with(cx, |machines, cx| {
        machines.request::<ProjectsList>(&fixture.id, ProjectsListParams::default(), cx)
    });
    assert!(!request.await.expect("unrelated inbound answer").is_empty());
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(6));
    cx.run_until_parked();
    assert!(
        fixture.open(cx),
        "{REACT_LIVENESS}: a non-pong inbound answer clears the probe"
    );
    assert!(!fixture.checking(cx), "any inbound answer ends the check");
    assert_eq!(fixture.pings.load(Ordering::SeqCst), 1);
    cx.executor().advance_clock(Duration::from_secs(4));
    ping(&fixture.runtime, &mut fixture.frames).await;
    cx.executor().advance_clock(Duration::from_secs(6));
    cx.condition(&fixture.machines, |machines, _| matches!(machines.status(&fixture.id), Some(MachineStatus::Reconnecting { reason, .. }) if reason == "unresponsive")).await;
    fixture.stop(cx);
}

struct PendingSource {
    name: &'static str,
    events: tokio::sync::mpsc::UnboundedSender<(bool, Value)>,
    calls: Arc<std::sync::atomic::AtomicUsize>,
}

struct Cancelled {
    name: &'static str,
    events: tokio::sync::mpsc::UnboundedSender<(bool, Value)>,
}

impl Drop for Cancelled {
    fn drop(&mut self) {
        let _ = self
            .events
            .send((true, json!({"source":self.name,"event":"cancelled"})));
    }
}

impl ConnectInfoSource for PendingSource {
    fn connect_info(&self) -> InfoFuture {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let _ = self
            .events
            .send((true, json!({"source":self.name,"event":"started"})));
        let cancelled = Cancelled {
            name: self.name,
            events: self.events.clone(),
        };
        Box::pin(async move {
            let _cancelled = cancelled;
            std::future::pending().await
        })
    }
}

struct PendingLinks {
    runtime: Runtime,
    machines: gpui::Entity<Machines>,
    frames: UnboundedReceiver<(bool, Value)>,
    local_calls: Arc<std::sync::atomic::AtomicUsize>,
    peer_calls: Arc<std::sync::atomic::AtomicUsize>,
}

impl PendingLinks {
    async fn new(cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        cx.disable_accessibility();
        cx.skip_drawing();
        let runtime = minicode_connection::runtime().expect("runtime");
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), support::options()));
        machines.update(cx, |machines, cx| {
            machines.time_recovery(cx.background_executor().clone())
        });
        let (sender, frames) = unbounded_channel();
        let local_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let peer_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for (id, name, calls) in [
            (MachineId::local(), "local", local_calls.clone()),
            (MachineId("paired".into()), "peer", peer_calls.clone()),
        ] {
            machines.update(cx, |machines, cx| {
                machines.connect(
                    id,
                    Arc::new(PendingSource {
                        name,
                        events: sender.clone(),
                        calls,
                    }),
                    cx,
                )
            });
        }
        let mut fixture = Self {
            runtime,
            machines,
            frames,
            local_calls,
            peer_calls,
        };
        let (_, first) = frame(&fixture.runtime, &mut fixture.frames).await;
        let (_, second) = frame(&fixture.runtime, &mut fixture.frames).await;
        assert_eq!(first["event"], "started");
        assert_eq!(second["event"], "started");
        assert_ne!(first["source"], second["source"]);
        cx.run_until_parked();
        fixture
    }

    async fn event(&mut self, expected: &str) {
        let (_, event) = frame(&self.runtime, &mut self.frames).await;
        assert_eq!(event["source"], "peer");
        assert_eq!(event["event"], expected);
    }

    fn stop(&self, cx: &mut TestAppContext) {
        self.machines.update(cx, |machines, cx| {
            machines.disconnect(&MachineId::local(), cx);
            machines.disconnect(&MachineId("paired".into()), cx);
        });
    }
}

#[gpui::test]
async fn offline_parks_only_peers_and_network_return_resumes_them_immediately(
    cx: &mut TestAppContext,
) {
    let mut fixture = PendingLinks::new(cx).await;
    let signals = Signals::default();
    let window = bind(cx, &fixture.machines, &signals);
    signals.send(Signal::Network(false));
    fixture.event("cancelled").await;
    cx.run_until_parked();
    fixture.machines.read_with(cx, |machines, _| {
        assert!(
            machines.retry_at(&MachineId("paired".into())).is_none(),
            "{REACT_LIVENESS}: offline has no scheduled retry"
        )
    });
    pause_executor(cx, Duration::from_secs(20));
    cx.run_until_parked();
    assert_eq!(
        fixture.peer_calls.load(Ordering::SeqCst),
        1,
        "{REACT_LIVENESS}: an offline peer stays parked even after a wake gap"
    );
    assert_eq!(
        fixture.local_calls.load(Ordering::SeqCst),
        1,
        "offline does not cancel loopback"
    );
    signals.send(Signal::Network(true));
    fixture.event("started").await;
    assert_eq!(
        fixture.peer_calls.load(Ordering::SeqCst),
        2,
        "return cuts short the wait"
    );
    assert_eq!(fixture.local_calls.load(Ordering::SeqCst), 1);
    window
        .update(cx, |root, _, _| root.0 = None)
        .expect("release");
    fixture.stop(cx);
}

#[gpui::test]
async fn the_five_second_ticker_requires_a_gap_over_three_periods_and_stops_with_its_owner(
    cx: &mut TestAppContext,
) {
    let mut fixture = PendingLinks::new(cx).await;
    let signals = Signals::default();
    let window = bind(cx, &fixture.machines, &signals);
    cx.run_until_parked();
    pause_executor(cx, Duration::from_secs(15));
    cx.run_until_parked();
    assert_eq!(
        fixture.peer_calls.load(Ordering::SeqCst),
        1,
        "exactly three periods is not a sleep gap"
    );
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    assert_eq!(
        fixture.peer_calls.load(Ordering::SeqCst),
        1,
        "ordinary five-second ticks do not wake peers"
    );
    pause_executor(cx, Duration::from_secs(16));
    cx.run_until_parked();
    fixture.event("cancelled").await;
    fixture.event("started").await;
    assert_eq!(
        fixture.peer_calls.load(Ordering::SeqCst),
        2,
        "the first late tick restarts a stale peer dial"
    );
    signals.send(Signal::SystemWake);
    cx.run_until_parked();
    assert_eq!(
        fixture.peer_calls.load(Ordering::SeqCst),
        2,
        "{REACT_LIVENESS}: a younger-than-two-second dial keeps its hedge"
    );
    cx.executor().advance_clock(Duration::from_secs(2));
    signals.send(Signal::SystemWake);
    fixture.event("cancelled").await;
    fixture.event("started").await;
    assert_eq!(
        fixture.peer_calls.load(Ordering::SeqCst),
        3,
        "{REACT_LIVENESS}: a two-second-old dial is stale on a short wake"
    );
    assert_eq!(
        fixture.local_calls.load(Ordering::SeqCst),
        1,
        "sleep wakes only peers"
    );
    window
        .update(cx, |root, _, _| root.0 = None)
        .expect("release");
    cx.run_until_parked();
    assert_eq!(signals.stops.get(), 1);
    cx.executor().advance_clock(Duration::from_secs(20));
    cx.run_until_parked();
    assert_eq!(
        fixture.peer_calls.load(Ordering::SeqCst),
        3,
        "the ticker was cancelled with the last binding"
    );
    assert!(
        signals
            .sender
            .borrow()
            .as_ref()
            .expect("subscribed")
            .is_closed()
    );
    fixture.stop(cx);
}

#[gpui::test]
async fn a_probe_deadline_running_over_three_periods_late_rearms_without_a_second_ping(
    cx: &mut TestAppContext,
) {
    let mut fixture = Opened::new(cx, MachineId("paired".into())).await;
    let signals = Signals::default();
    let window = bind(cx, &fixture.machines, &signals);
    signals.send(Signal::SystemWake);
    ping(&fixture.runtime, &mut fixture.frames).await;
    pause_executor(cx, Duration::from_secs(19));
    cx.run_until_parked();
    assert!(
        fixture.open(cx),
        "{REACT_LIVENESS}: a scheduling pause does not condemn a healthy path"
    );
    assert_eq!(fixture.pings.load(Ordering::SeqCst), 1);
    cx.executor().advance_clock(Duration::from_millis(5999));
    cx.run_until_parked();
    assert!(
        fixture.open(cx),
        "{REACT_LIVENESS}: queued frames get another full deadline"
    );
    cx.executor().advance_clock(Duration::from_millis(1));
    cx.condition(&fixture.machines, |machines, _| matches!(machines.status(&fixture.id), Some(MachineStatus::Reconnecting { reason, .. }) if reason == "unresponsive")).await;
    window
        .update(cx, |root, _, _| root.0 = None)
        .expect("release");
    fixture.stop(cx);
}

#[gpui::test]
async fn both_apps_retry_the_primary_on_network_focus_and_visibility_and_release_the_last_binding(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    cx.disable_accessibility();
    cx.skip_drawing();
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve("demo");
    let fault = support::mock_fault::FaultControl::open(runtime.handle(), &server);
    for app in [AppId::MINICODE, MINIBOT_APP] {
        let signals = Signals::default();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let (sender, mut frames) = unbounded_channel();
        let mut options = support::options();
        options.app = Some(app);
        options.observer = Some(Arc::new(move |observed| {
            let (sent, text) = match observed {
                Observed::Sent(text) => (true, text),
                Observed::Received(text) => (false, text),
                _ => return,
            };
            let frame: Value = serde_json::from_str(text).expect("a JSON frame");
            if sent && frame["method"] == "machines.retry" {
                captured.lock().expect("requests").push(frame.clone());
            }
            let _ = sender.send((sent, frame));
        }));
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
        machines.update(cx, |machines, cx| {
            machines.time_retries(Arc::new(HeldRetries::default()));
            machines.connect(
                MachineId::local(),
                Arc::new(RetryInfo {
                    first: AtomicBool::new(true),
                    info: ConnectInfo {
                        url: server.url.clone(),
                        ticket: server.ticket.clone(),
                    },
                }),
                cx,
            );
            machines
                .bridge(
                    MachineId("ssh".into()),
                    Bridge {
                        via: MachineId::local(),
                        env: "ssh".into(),
                    },
                    cx,
                )
                .expect("an SSH machine");
        });
        cx.condition(&machines, |machines, _| {
            matches!(
                machines.status(&MachineId::local()),
                Some(MachineStatus::Reconnecting { .. })
            )
        })
        .await;
        let first = cx.add_window(|_, _| Root(None));
        let second = cx.add_window(|_, _| Root(None));
        for window in [first, second] {
            window
                .update(cx, |root, window, cx| {
                    root.0 = Some(
                        install_with_source(&machines, &signals, window, cx)
                            .expect("a synthetic source"),
                    );
                })
                .expect("a window");
        }
        assert_eq!(
            signals.starts.get(),
            1,
            "one OS source per shared connection, not per window"
        );
        signals.send(Signal::Network(true));
        signals.send(Signal::Network(true));
        signals.send(Signal::Network(false));
        signals.send(Signal::Network(false));
        signals.send(Signal::Network(true));
        signals.send(Signal::Network(true));
        hint(&runtime, &mut frames, true).await;
        assert_eq!(requests.lock().expect("requests").len(), 1);

        first
            .update(cx, |_, window, _| window.activate_window())
            .expect("activate");
        hint(&runtime, &mut frames, true).await;
        cx.simulate_window_visibility_change(first.into(), WindowVisibility::Hidden);
        cx.simulate_window_visibility_change(first.into(), WindowVisibility::Visible);
        hint(&runtime, &mut frames, true).await;
        cx.simulate_window_visibility_change(first.into(), WindowVisibility::Visible);

        fault.send(
            json!({ "action": "fail", "method": "machines.retry", "times": 1,
            "error": support::mock_fault::wire_error("unavailable", "synthetic refusal") }),
        );
        signals.send(Signal::Network(false));
        signals.send(Signal::Focus);
        hint(&runtime, &mut frames, false).await;
        signals.send(Signal::Focus);
        hint(&runtime, &mut frames, true).await;
        assert_eq!(
            requests.lock().expect("requests").len(),
            5,
            "no throttle across focus and visibility events"
        );

        first
            .update(cx, |root, _, _| root.0 = None)
            .expect("release first");
        cx.run_until_parked();
        assert_eq!(
            signals.stops.get(),
            0,
            "the second window still owns connectivity"
        );
        signals.send(Signal::Focus);
        hint(&runtime, &mut frames, true).await;
        second
            .update(cx, |root, _, _| root.0 = None)
            .expect("release last");
        cx.run_until_parked();
        assert_eq!(signals.stops.get(), 1);
        assert!(
            signals
                .sender
                .borrow()
                .as_ref()
                .expect("subscribed")
                .is_closed()
        );
        cx.simulate_window_visibility_change(first.into(), WindowVisibility::Hidden);
        cx.simulate_window_visibility_change(first.into(), WindowVisibility::Visible);
        second
            .update(cx, |_, window, _| window.activate_window())
            .expect("activate after teardown");
        cx.run_until_parked();
        assert_eq!(
            requests.lock().expect("requests").len(),
            6,
            "no hint after teardown"
        );
        machines.update(cx, |machines, cx| {
            machines.disconnect(&MachineId::local(), cx)
        });
    }
}

type Seen = std::rc::Rc<std::cell::RefCell<Vec<(bool, bool)>>>;

fn record_published(fixture: &Opened, cx: &mut TestAppContext) -> (Seen, gpui::Subscription) {
    let seen: Seen = Default::default();
    let heard = seen.clone();
    let id = fixture.id.clone();
    let subscription = cx.update(|cx| {
        cx.observe(&fixture.machines, move |machines, cx| {
            let machines = machines.read(cx);
            heard.borrow_mut().push((
                matches!(machines.status(&id), Some(MachineStatus::Open { .. })),
                machines.checking(&id),
            ));
        })
    });
    (seen, subscription)
}

fn released_while_open(seen: &Seen) -> Option<usize> {
    let seen = seen.borrow();
    let checked = seen
        .iter()
        .position(|(open, checking)| *open && *checking)?;
    seen[checked..]
        .iter()
        .position(|(open, checking)| !*checking || !*open)
        .map(|index| checked + index)
        .filter(|index| seen[*index].0)
}

#[gpui::test]
async fn an_expired_probe_never_publishes_an_open_machine_that_is_no_longer_checking(
    cx: &mut TestAppContext,
) {
    let mut fixture = Opened::new(cx, MachineId::local()).await;
    let (seen, _subscription) = record_published(&fixture, cx);
    cx.executor().advance_clock(Duration::from_secs(10));
    ping(&fixture.runtime, &mut fixture.frames).await;
    cx.run_until_parked();
    assert!(fixture.checking(cx));
    cx.executor().advance_clock(Duration::from_secs(6));
    cx.condition(&fixture.machines, |machines, _| {
        matches!(
            machines.status(&fixture.id),
            Some(MachineStatus::Reconnecting { .. })
        )
    })
    .await;
    assert_eq!(
        released_while_open(&seen),
        None,
        "a failed probe read as answered before the drop: {:?}",
        seen.borrow()
    );
    fixture.stop(cx);
}

#[gpui::test]
async fn a_goodbye_during_a_probe_is_not_an_answer(cx: &mut TestAppContext) {
    let mut fixture = Opened::new(cx, MachineId::local()).await;
    let (seen, _subscription) = record_published(&fixture, cx);
    cx.executor().advance_clock(Duration::from_secs(10));
    ping(&fixture.runtime, &mut fixture.frames).await;
    cx.run_until_parked();
    assert!(fixture.checking(cx));
    let group = fixture._server.process_group();
    std::process::Command::new("kill")
        .args(["-TERM", &format!("-{group}")])
        .status()
        .expect("signal the synthetic mock server");
    loop {
        let (sent, frame) = frame(&fixture.runtime, &mut fixture.frames).await;
        if !sent && frame["t"] == "bye" {
            break;
        }
    }
    cx.condition(&fixture.machines, |machines, _| {
        !matches!(
            machines.status(&fixture.id),
            Some(MachineStatus::Open { .. })
        )
    })
    .await;
    assert_eq!(
        released_while_open(&seen),
        None,
        "a goodbye read as an answer: {:?}",
        seen.borrow()
    );
    fixture.stop(cx);
}

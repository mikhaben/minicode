#[path = "support/local.rs"]
mod controller_support;
mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use controller_support::{Hold, Tools};
use gpui::{AppContext, Entity, TestAppContext};
use minicode_connection::fake_service::{Build, FakeService, NEWER, OLDER, Service, app_bundle};
use minicode_connection::link::MachineStatus;
use minicode_connection::local::{
    LocalAction, LocalBusy, LocalController, LocalHost, LocalPolicy, LocalPorts, SHARED_PROBE,
};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::payload::Env;
use tempfile::TempDir;

struct Machine {
    root: TempDir,
    tools: FakeService,
    runtime: tokio::runtime::Runtime,
}

impl Machine {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().expect("a temp root"),
            tools: FakeService::default(),
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .expect("a runtime"),
        }
    }
}

#[track_caller]
fn settle(cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the local service state did not settle"
        );
        std::thread::yield_now();
    }
}

fn controller(
    cx: &mut TestAppContext,
    machine: &Machine,
    tools: &Arc<Tools>,
    service: Service,
    policy: LocalPolicy,
) -> (Entity<LocalController>, Entity<Machines>) {
    controller_over(cx, machine, tools, service, OLDER, policy)
}

fn controller_over(
    cx: &mut TestAppContext,
    machine: &Machine,
    tools: &Arc<Tools>,
    service: Service,
    installed: Build,
    policy: LocalPolicy,
) -> (Entity<LocalController>, Entity<Machines>) {
    let root = machine.root.path();
    let paths = tools.fake.shared(root, service, installed);
    let exe = app_bundle(root, "Minicode", "minicode", NEWER);
    let source = tools.clone();
    let ports = LocalPorts::bundled(
        paths,
        &exe,
        "Minicode",
        &Env {
            host_bin: None,
            appdir: None,
            root: root.to_owned(),
        },
        Arc::new(move || source.clone()),
    );
    let host = LocalHost::new(ports, policy, machine.runtime.handle().clone());
    let machines = cx.new(|_| Machines::new(machine.runtime.handle().clone(), support::options()));
    let local = cx.new(|cx| LocalController::new(host, machines.clone(), MachineId::local(), cx));
    (local, machines)
}

fn state(local: &Entity<LocalController>, cx: &mut TestAppContext) -> Option<(String, String)> {
    local.read_with(cx, |local, _| {
        local.info.as_ref().map(|info| {
            (
                info.state.as_str().to_owned(),
                info.order().map_or("", |order| order.as_str()).to_owned(),
            )
        })
    })
}

#[gpui::test]
fn local_state_refreshes_on_open_and_each_open_transition(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let server = support::serve("demo");
    let machine = Machine::new();
    let tools = Tools::new(
        machine.tools.clone(),
        server.url.clone(),
        server.ticket.clone(),
    );
    let (hold, release) = Hold::new();
    *tools.action.lock().expect("action hold") = Some(hold);
    let (local, machines) = controller(
        cx,
        &machine,
        &tools,
        Service::Stopped,
        LocalPolicy::InstallOnConnect,
    );
    settle(cx, |cx| {
        state(&local, cx) == Some(("stopped".into(), "newer".into()))
    });
    release
        .send(())
        .expect("allow connect to install and start");
    settle(cx, |cx| {
        matches!(
            machines.read_with(cx, |machines, _| machines
                .status(&MachineId::local())
                .cloned()),
            Some(MachineStatus::Open { .. })
        )
    });
    settle(cx, |cx| {
        state(&local, cx) == Some(("running".into(), "same".into()))
    });
    let reads = tools.reads.load(Ordering::SeqCst);
    for _ in 0..5 {
        machines.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
    }
    cx.executor().advance_clock(SHARED_PROBE * 3);
    cx.run_until_parked();
    assert_eq!(
        tools.reads.load(Ordering::SeqCst),
        reads,
        "a settled running service does not poll"
    );
    tools.fault.store(true, Ordering::SeqCst);
    machines.update(cx, |machines, cx| {
        machines.disconnect(&MachineId::local(), cx)
    });
    settle(cx, |cx| {
        state(&local, cx).is_some_and(|(state, _)| state == "failed")
    });
    assert_eq!(
        tools.reads.load(Ordering::SeqCst),
        reads + 1,
        "one read on leaving open"
    );
    tools.fault.store(false, Ordering::SeqCst);
    machines.update(cx, |machines, cx| {
        machines.connect_url(MachineId::local(), &server.url, &server.ticket, cx)
    });
    settle(cx, |cx| {
        state(&local, cx).is_some_and(|(state, _)| state == "running")
    });
    assert_eq!(
        tools.reads.load(Ordering::SeqCst),
        reads + 2,
        "one read on returning open"
    );
    assert_eq!(
        tools.identities.load(Ordering::SeqCst),
        0,
        "status reads never compare signing identities"
    );
}

#[gpui::test]
fn connect_reads_the_service_once_and_asks_for_its_ticket_while_that_read_runs(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let server = support::serve("demo");
    let machine = Machine::new();
    let tools = Tools::new(
        machine.tools.clone(),
        server.url.clone(),
        server.ticket.clone(),
    );
    let (hold, release) = Hold::new();
    *tools.status.lock().expect("status hold") = Some(hold);
    let (local, machines) = controller_over(
        cx,
        &machine,
        &tools,
        Service::Running,
        NEWER,
        LocalPolicy::InstallOnConnect,
    );
    settle(cx, |_| {
        tools.held.load(Ordering::SeqCst)
            && tools
                .fake
                .calls()
                .iter()
                .any(|call| call == "api call auth.ticket")
    });
    release.send(()).expect("release the status read");
    settle(cx, |cx| {
        matches!(
            machines.read_with(cx, |machines, _| machines
                .status(&MachineId::local())
                .cloned()),
            Some(MachineStatus::Open { .. })
        ) && state(&local, cx) == Some(("running".into(), "same".into()))
    });
    cx.run_until_parked();
    assert_eq!(
        tools.reads.load(Ordering::SeqCst),
        1,
        "the controller shares the connect's status read and adopts it on open"
    );
    assert!(
        tools.fake.mutations().is_empty(),
        "{:?}",
        tools.fake.calls()
    );
}

#[gpui::test]
fn a_starting_service_is_reread_until_it_resolves_without_an_open_link(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let machine = Machine::new();
    let tools = Tools::new(machine.tools.clone(), String::new(), String::new());
    let (local, machines) = controller(
        cx,
        &machine,
        &tools,
        Service::Starting,
        LocalPolicy::AttachOnly,
    );
    machines.update(cx, |machines, cx| {
        machines.disconnect(&MachineId::local(), cx)
    });
    settle(cx, |cx| {
        state(&local, cx).is_some_and(|(state, _)| state == "starting")
    });
    tools.fault.store(true, Ordering::SeqCst);
    cx.executor().advance_clock(SHARED_PROBE);
    settle(cx, |cx| {
        state(&local, cx).is_some_and(|(state, _)| state == "failed")
    });
    assert!(
        tools.fake.mutations().is_empty(),
        "re-reads never start the service: {:?}",
        tools.fake.calls()
    );
    assert_eq!(
        state(&local, cx).map(|(_, order)| order).as_deref(),
        Some("newer"),
        "a re-read without the candidate keeps the last candidate"
    );
    assert_eq!(tools.identities.load(Ordering::SeqCst), 0);
}

#[gpui::test]
fn a_read_that_succeeds_clears_the_error_of_an_earlier_one(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let machine = Machine::new();
    let tools = Tools::new(machine.tools.clone(), String::new(), String::new());
    let (local, _) = controller(
        cx,
        &machine,
        &tools,
        Service::Stopped,
        LocalPolicy::AttachOnly,
    );
    settle(cx, |cx| state(&local, cx).is_some());
    local.update(cx, |local, cx| {
        local.error = Some("service status timed out".into());
        local.inspect(cx);
    });
    settle(cx, |cx| {
        local.read_with(cx, |local, _| local.error.is_none())
    });
}

#[gpui::test]
fn local_late_read_cannot_replace_newer_info(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let machine = Machine::new();
    let tools = Tools::new(machine.tools.clone(), String::new(), String::new());
    let (local, _) = controller(
        cx,
        &machine,
        &tools,
        Service::Starting,
        LocalPolicy::AttachOnly,
    );
    settle(cx, |cx| {
        state(&local, cx).is_some_and(|(state, _)| state == "starting")
    });
    let (hold, release) = Hold::new();
    *tools.status.lock().expect("status hold") = Some(hold);
    local.update(cx, |local, cx| local.inspect(cx));
    settle(cx, |_| tools.held.load(Ordering::SeqCst));
    tools.fault.store(true, Ordering::SeqCst);
    local.update(cx, |local, cx| local.inspect(cx));
    settle(cx, |cx| {
        state(&local, cx).is_some_and(|(state, _)| state == "failed")
    });
    release.send(()).expect("release the stale read");
    let Machine { runtime, root, .. } = machine;
    drop(runtime);
    cx.run_until_parked();
    assert_eq!(state(&local, cx).expect("info").0, "failed");
    drop(root);
}

#[gpui::test]
fn local_inspect_keeps_busy_until_the_action_finishes(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let machine = Machine::new();
    let tools = Tools::new(machine.tools.clone(), String::new(), String::new());
    let (local, _) = controller(
        cx,
        &machine,
        &tools,
        Service::Stopped,
        LocalPolicy::AttachOnly,
    );
    settle(cx, |cx| state(&local, cx).is_some());
    tools.fault.store(true, Ordering::SeqCst);
    let (hold, release) = Hold::new();
    *tools.action.lock().expect("action hold") = Some(hold);
    tools.held.store(false, Ordering::SeqCst);
    local.update(cx, |local, cx| local.act(LocalAction::Start, cx));
    settle(cx, |_| tools.held.load(Ordering::SeqCst));
    local.update(cx, |local, cx| {
        local.info = None;
        local.inspect(cx);
    });
    settle(cx, |cx| {
        state(&local, cx).is_some_and(|(state, _)| state == "failed")
    });
    assert_eq!(
        local.read_with(cx, |local, _| local.busy),
        Some(LocalBusy::Starting)
    );
    release.send(()).expect("finish Start");
    settle(cx, |cx| {
        local.read_with(cx, |local, _| local.busy.is_none())
    });
    assert_eq!(
        tools.fake.mutations(),
        ["service start --clear-stop"],
        "Start is one call that clears the stop"
    );
}

#[gpui::test]
fn a_held_service_lock_is_retried_after_a_reread_not_shown_as_a_failure(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let machine = Machine::new();
    let tools = Tools::new(machine.tools.clone(), String::new(), String::new());
    let (local, _) = controller(
        cx,
        &machine,
        &tools,
        Service::Stopped,
        LocalPolicy::AttachOnly,
    );
    settle(cx, |cx| state(&local, cx).is_some());
    tools.fake.locked(true);
    local.update(cx, |local, cx| local.act(LocalAction::Start, cx));
    settle(cx, |cx| {
        local.read_with(cx, |local, _| local.busy.is_none())
    });
    assert_eq!(local.read_with(cx, |local, _| local.error.clone()), None);
    let reads = tools.reads.load(Ordering::SeqCst);
    tools.fake.locked(false);
    cx.executor().advance_clock(SHARED_PROBE);
    settle(cx, |_| tools.reads.load(Ordering::SeqCst) > reads);
}

#[gpui::test]
fn an_action_error_outlives_status_reads_until_the_state_moves_and_takes_its_retry_with_it(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let machine = Machine::new();
    let tools = Tools::new(machine.tools.clone(), String::new(), String::new());
    let (local, _) = controller(
        cx,
        &machine,
        &tools,
        Service::Running,
        LocalPolicy::AttachOnly,
    );
    settle(cx, |cx| state(&local, cx).is_some());
    let error = |cx: &mut TestAppContext| local.read_with(cx, |local, _| local.error.clone());
    let landed = |cx: &mut TestAppContext| {
        local.update(cx, |local, cx| {
            local.info = None;
            local.inspect(cx);
        });
        settle(cx, |cx| state(&local, cx).is_some());
    };
    tools.fake.stop_fails(true);
    local.update(cx, |local, cx| local.act(LocalAction::Stop, cx));
    settle(cx, |cx| {
        local.read_with(cx, |local, _| local.busy.is_none()) && error(cx).is_some()
    });
    let stop_failed = error(cx).expect("the stop's error");
    assert!(stop_failed.contains("didn't stop"), "{stop_failed}");
    for _ in 0..3 {
        landed(cx);
        assert_eq!(
            error(cx).as_deref(),
            Some(stop_failed.as_str()),
            "a status read that changes nothing keeps the action's error"
        );
    }
    tools.unreadable.store(true, Ordering::SeqCst);
    local.update(cx, |local, cx| local.inspect(cx));
    settle(cx, |cx| {
        error(cx).as_deref() == Some("service status timed out")
    });
    tools.unreadable.store(false, Ordering::SeqCst);
    local.update(cx, |local, cx| local.refresh(cx));
    settle(cx, |cx| {
        local.read_with(cx, |local, _| local.busy.is_none())
    });
    landed(cx);
    assert_eq!(error(cx), None);
    assert_eq!(
        tools.fake.mutations(),
        ["service stop"],
        "Retry after a read error never re-runs the earlier Stop"
    );
    local.update(cx, |local, cx| local.act(LocalAction::Stop, cx));
    settle(cx, |cx| {
        local.read_with(cx, |local, _| local.busy.is_none()) && error(cx).is_some()
    });
    landed(cx);
    assert!(error(cx).is_some());
    tools.fault.store(true, Ordering::SeqCst);
    landed(cx);
    assert_eq!(
        state(&local, cx).map(|(state, _)| state).as_deref(),
        Some("failed")
    );
    assert_eq!(
        error(cx),
        None,
        "a state change makes the action's error moot"
    );
}

#[gpui::test]
fn a_slow_status_read_lands_instead_of_being_replaced_by_the_next_probe(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let machine = Machine::new();
    let tools = Tools::new(machine.tools.clone(), String::new(), String::new());
    let (local, _) = controller(
        cx,
        &machine,
        &tools,
        Service::Stopped,
        LocalPolicy::AttachOnly,
    );
    settle(cx, |cx| {
        state(&local, cx).is_some_and(|(state, _)| state == "stopped")
    });
    let (hold, release) = Hold::new();
    *tools.status.lock().expect("status hold") = Some(hold);
    tools.held.store(false, Ordering::SeqCst);
    tools.fault.store(true, Ordering::SeqCst);
    cx.executor().advance_clock(SHARED_PROBE);
    settle(cx, |_| tools.held.load(Ordering::SeqCst));
    tools.fault.store(false, Ordering::SeqCst);
    let reads = tools.reads.load(Ordering::SeqCst);
    for _ in 0..3 {
        cx.executor().advance_clock(SHARED_PROBE);
        cx.run_until_parked();
    }
    assert_eq!(
        tools.reads.load(Ordering::SeqCst),
        reads,
        "no probe starts while a read is in flight"
    );
    release.send(()).expect("release the slow read");
    settle(cx, |cx| {
        state(&local, cx).is_some_and(|(state, _)| state == "failed")
    });
}

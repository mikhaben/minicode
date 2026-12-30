use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AnyWindowHandle, App, AppContext, TestAppContext};
use minicode_connection::link::{ConnectInfo, MachineStatus};
use minicode_connection::machines::{MachineId, Machines};

use crate::client_options::client_options;
use crate::machine::Machine;
use crate::shortcuts::{Shortcuts, default_bindings};

pub mod controls;
pub mod keyboard;
pub mod scrolling;
#[path = "../../../connection/tests/support/mod.rs"]
pub mod support;

use support::flow::{Sent, observed};
use support::{MockServer, serve};

pub fn init_theme(cx: &mut App) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.set_global(minicode_ui::FieldColors::minicode(&theme));
    cx.set_global(theme);
    let shortcuts = Shortcuts::from_defaults(default_bindings());
    shortcuts.install(&shortcuts, cx);
}

#[cfg(target_os = "macos")]
pub fn settle_capture(capture: &mut minicode_launch::headless::Capture, window: AnyWindowHandle) {
    let frame = Duration::from_nanos(16_666_667);
    for _ in 0..12 {
        capture
            .app()
            .update_window(window, |_, window, cx| {
                window.simulate_next_frame(cx);
            })
            .expect("headless window");
        capture.app().advance_clock(frame);
        capture.app().run_until_parked();
    }
}

pub struct OfflineFixture {
    pub machine: Machine,
    pub root: tempfile::TempDir,
    pub runtime: tokio::runtime::Runtime,
}

impl OfflineFixture {
    pub fn new(cx: &mut TestAppContext) -> Self {
        let runtime = minicode_connection::runtime().expect("synthetic client runtime");
        let root = tempfile::tempdir().expect("synthetic device settings");
        cx.update(init_theme);
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), client_options()));
        let machine = Machine {
            machines,
            id: MachineId::local(),
        };
        Self {
            machine,
            root,
            runtime,
        }
    }
}

pub struct MachineFixture {
    pub machine: Machine,
    pub sent: Arc<Sent>,
    pub root: tempfile::TempDir,
    pub server: MockServer,
    pub runtime: tokio::runtime::Runtime,
}

impl MachineFixture {
    pub fn new(cx: &mut TestAppContext) -> Self {
        Self::with_scenario(cx, "demo")
    }

    pub fn with_scenario(cx: &mut TestAppContext, scenario: &str) -> Self {
        Self::with_server(cx, serve(scenario))
    }

    pub fn with_server(cx: &mut TestAppContext, server: MockServer) -> Self {
        cx.executor().allow_parking();
        let runtime = minicode_connection::runtime().expect("mock client runtime");
        let source = Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        let root = tempfile::tempdir().expect("synthetic device settings");
        cx.update(init_theme);
        let (options, sent) = observed(client_options());
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
        machines.update(cx, |machines, cx| {
            machines.connect_local_fixture(source, cx)
        });
        let machine = Machine {
            machines,
            id: MachineId::local(),
        };
        until(cx, "mock connection opens", |cx| {
            matches!(machine.status(cx), Some(MachineStatus::Open { .. }))
        });
        Self {
            machine,
            sent,
            root,
            server,
            runtime,
        }
    }

    pub fn faults(&self) -> support::mock_fault::FaultControl {
        support::mock_fault::FaultControl::open(self.runtime.handle(), &self.server)
    }

    pub fn calls(&self, method: &str) -> Vec<serde_json::Value> {
        self.sent
            .frames
            .lock()
            .expect("outgoing mock frames")
            .iter()
            .map(|frame| serde_json::from_str::<serde_json::Value>(frame).expect("wire JSON"))
            .filter(|frame| frame["method"].as_str() == Some(method))
            .collect()
    }
}

pub fn until(cx: &mut TestAppContext, label: &str, mut ready: impl FnMut(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if cx.read(&mut ready) {
            return;
        }
        assert!(Instant::now() < deadline, "{label} within 20 seconds");
        std::thread::sleep(Duration::from_millis(10));
    }
}

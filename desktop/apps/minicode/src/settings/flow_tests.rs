use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Entity, TestAppContext};
use minicode_connection::link::{ConnectInfo, MachineStatus};
use minicode_connection::machines::Machines;

use crate::device::DeviceSettings;
use crate::machine::Machine;
use crate::support::flow::{Sent, observed};
use crate::support::{MockServer, serve};
use crate::workspace::Workspace;

pub(crate) struct Fixture {
    pub machine: Machine,
    pub sent: Arc<Sent>,
    _workspace: Entity<Workspace>,
    _root: tempfile::TempDir,
    _server: MockServer,
    _runtime: tokio::runtime::Runtime,
}

impl Fixture {
    pub(crate) fn faults(&self) -> crate::support::mock_fault::FaultControl {
        crate::support::mock_fault::FaultControl::open(self._runtime.handle(), &self._server)
    }

    pub(crate) fn workspace(&self) -> &Entity<Workspace> {
        &self._workspace
    }

    pub(crate) fn refused_pairing_link(&self) -> String {
        let base = self
            ._server
            .url
            .strip_prefix("ws://")
            .expect("loopback mock URL")
            .strip_suffix("/ws")
            .expect("mock socket path");
        format!("http://{base}/pair#code=Hk2")
    }

    pub fn new(cx: &mut TestAppContext) -> Self {
        Self::with_scenario(cx, "demo")
    }

    pub(crate) fn with_scenario(cx: &mut TestAppContext, scenario: &str) -> Self {
        Self::with_server(cx, serve(scenario))
    }

    pub(crate) fn with_server(cx: &mut TestAppContext, server: MockServer) -> Self {
        cx.executor().allow_parking();
        let runtime = minicode_connection::runtime().expect("mock client runtime");
        let source = Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        let root = tempfile::tempdir().expect("synthetic device settings");
        cx.update(|cx| {
            crate::app::install_app_hooks(cx);
            super::runtime::init(root.path(), cx);
        });
        let (options, sent) = observed(crate::app::client_options());
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
        machines.update(cx, |machines, cx| {
            machines.connect_local_fixture(source, cx)
        });
        let machine = Machine {
            machines,
            id: minicode_connection::machines::MachineId::local(),
        };
        let workspace = cx.new(|cx| {
            Workspace::new(
                Some(machine.clone()),
                DeviceSettings::load(root.path()),
                None,
                None,
                false,
                cx,
            )
        });
        until(cx, "mock connection opens", |cx| {
            matches!(machine.status(cx), Some(MachineStatus::Open { .. }))
        });
        Self {
            machine,
            sent,
            _workspace: workspace,
            _root: root,
            _server: server,
            _runtime: runtime,
        }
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

    pub(crate) fn services(
        &self,
        cx: &mut TestAppContext,
    ) -> (
        crate::machine_services::MachineServices,
        Arc<minicode_connection::minicode_peer_store::PeerStore>,
    ) {
        use minicode_connection::minicode_peer_store::{DeviceKey, MemorySecrets, PeerStore};
        use minicode_connection::peers::{PeerIdentity, PeerPorts};
        let store = PeerStore::new(
            self._root.path().join("peers.json"),
            Box::new(MemorySecrets::default()),
        );
        let ports = PeerPorts {
            store: store.clone(),
            key: DeviceKey::new(self._root.path().join("key")),
            app: "minicode",
        };
        let fake = minicode_connection::fake_service::FakeService::default();
        let local = minicode_connection::local::LocalHost::new(
            fake.ports(self._root.path(), true, false),
            minicode_connection::local::LocalPolicy::InstallOnConnect,
            self._runtime.handle().clone(),
        );
        cx.update(|cx| {
            crate::machine_services::start(
                &self.machine.machines,
                local,
                ports,
                PeerIdentity {
                    name: "Synthetic app".into(),
                    icon: None,
                    updated_at: 0,
                },
                self._runtime.handle().clone(),
                cx,
            )
        });
        let services = cx.read(|cx| {
            cx.global::<crate::machine_services::MachineServices>()
                .clone()
        });
        let loaded = std::rc::Rc::new(std::cell::Cell::new(false));
        let watched = loaded.clone();
        let _loaded = cx.update(|cx| cx.observe(&services.peers, move |_, _| watched.set(true)));
        until(cx, "synthetic peers initialized", |_| loaded.get());
        self.machine.machines.update(cx, |machines, cx| {
            machines.connect(
                self.machine.id.clone(),
                Arc::new(ConnectInfo {
                    url: self._server.url.clone(),
                    ticket: self._server.ticket.clone(),
                }),
                cx,
            );
        });
        until(
            cx,
            "mock source restored after synthetic service initialization",
            |cx| matches!(self.machine.status(cx), Some(MachineStatus::Open { .. })),
        );
        (services, store)
    }
}

pub(crate) fn until(cx: &mut TestAppContext, label: &str, mut ready: impl FnMut(&App) -> bool) {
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

#[gpui::test]
fn clicking_the_navigation_search_opens_the_palette(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (_, cx) = cx.add_window_view(|_, cx| {
        Workspace::new(
            Some(fixture.machine.clone()),
            DeviceSettings::load(fixture._root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);
    let bounds = cx.read(|cx| {
        minicode_ui::locator::find(
            minicode_ui::locator::located(cx),
            &minicode_ui::locator::Find::Id("rail-search".into()),
            None,
        )
        .expect("navigation Search")
        .bounds
    });
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("minicode-palette-search").is_some());
}

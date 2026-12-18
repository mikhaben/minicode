#![allow(dead_code, reason = "each test binary uses part of the support")]

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext, Context, Entity, TestAppContext, VisualTestContext};
use minibot_native::accounts::Accounts;
use minicode_app_client::accounts::AccountStore;
use minicode_connection::link::MachineStatus;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::ClientOptions;
use minicode_connection::minicode_protocol::ClientKind;
use minicode_theme::MiniMode;

#[path = "../../../../crates/connection/tests/support/mod.rs"]
mod support;

const WAIT: Duration = Duration::from_secs(15);

pub struct Machine {
    pub machines: Entity<Machines>,
    sent: Arc<support::flow::Sent>,
    _server: support::MockServer,
    _runtime: tokio::runtime::Runtime,
}

impl Machine {
    pub fn faults(&self) -> support::mock_fault::FaultControl {
        support::mock_fault::FaultControl::open(self._runtime.handle(), &self._server)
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

pub fn themed(cx: &mut TestAppContext) {
    let tokens = minicode_theme::minibot_tokens(MiniMode::Night);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors {
            placeholder: tokens.ink3,
            selection: tokens.accent,
            caret: tokens.ink,
        });
        cx.set_global(tokens);
    });
}

pub fn machine(cx: &mut TestAppContext) -> Machine {
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("mock client runtime");
    let server = support::serve("demo");
    let (options, sent) = support::flow::observed(ClientOptions {
        device: None,
        version: None,
        stamp: None,
        id: "minibot-accounts-test".into(),
        kind: ClientKind::Desktop,
        name: "Mini".into(),
        app: None,
        grant: None,
        features: Vec::new(),
        observer: None,
    });
    let (url, ticket) = (server.url.clone(), server.ticket.clone());
    let machines = cx.new(|cx| {
        let mut machines = Machines::new(runtime.handle().clone(), options);
        machines.connect_url(MachineId::local(), url, ticket, cx);
        machines
    });
    until(cx, "the mock machine opens", |cx| {
        matches!(
            machines.read(cx).status(&MachineId::local()),
            Some(MachineStatus::Open { .. })
        )
    });
    Machine {
        machines,
        sent,
        _server: server,
        _runtime: runtime,
    }
}

pub fn mount<'a>(
    cx: &'a mut TestAppContext,
    machine: &Machine,
    id: MachineId,
    setup: impl FnOnce(&mut Accounts, &mut Context<Accounts>) + 'static,
) -> (Entity<Accounts>, &'a mut VisualTestContext) {
    themed(cx);
    let machines = machine.machines.clone();
    let (accounts, cx) = cx.add_window_view(|_, cx| {
        let mut accounts = Accounts::new(machines, id, cx);
        setup(&mut accounts, cx);
        accounts
    });
    cx.run_until_parked();
    (accounts, cx)
}

pub fn seed(
    accounts: &mut Accounts,
    cx: &mut Context<Accounts>,
    edit: impl FnOnce(&mut AccountStore),
) {
    accounts.session.update(cx, |session, cx| {
        session.stop_following();
        let store = session.store_mut();
        *store = AccountStore {
            now: store.now,
            ..AccountStore::default()
        };
        edit(store);
        cx.notify();
    });
}

pub fn until(cx: &mut TestAppContext, what: &str, mut done: impl FnMut(&mut gpui::App) -> bool) {
    let started = Instant::now();
    while !cx.update(&mut done) {
        assert!(started.elapsed() < WAIT, "{what}");
        cx.run_until_parked();
        std::thread::yield_now();
    }
}

pub use minicode_ui::settled::click;

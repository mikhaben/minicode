use std::sync::OnceLock;

use super::*;
use minicode_app_client::accounts::AccountStore;
use minicode_connection::minicode_client::ClientOptions;
use minicode_connection::minicode_protocol::ClientKind;

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| minicode_connection::runtime().expect("synthetic connection runtime"))
}

pub(crate) fn idle(cx: &mut Context<Accounts>) -> Accounts {
    let options = ClientOptions {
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
    };
    let machines = cx.new(|_| Machines::new(runtime().handle().clone(), options));
    let mut accounts = Accounts::new(machines, MachineId::local(), cx);
    seed(&mut accounts, cx, |_| {});
    accounts
}

pub(crate) fn seed(
    accounts: &mut Accounts,
    cx: &mut Context<Accounts>,
    edit: impl FnOnce(&mut AccountStore),
) {
    accounts.session.update(cx, |session, cx| {
        session.stop_following();
        session.set_online(true);
        let store = session.store_mut();
        *store = AccountStore {
            now: store.now,
            ..AccountStore::default()
        };
        edit(store);
        cx.notify();
    });
    accounts.sync(cx);
}

pub(crate) fn show_secret(accounts: &mut Accounts) {
    accounts.shown = true;
}

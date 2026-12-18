use super::*;
use minicode_app_client::accounts::{AccountCall, AccountStore};

pub(super) fn edit_store(
    page: &mut AccountsPage,
    cx: &mut Context<AccountsPage>,
    edit: impl FnOnce(&mut AccountStore),
) {
    page.session.update(cx, |session, cx| {
        edit(session.store_mut());
        cx.notify();
    });
}

pub(super) fn edit_snapshot(
    page: &mut AccountsPage,
    cx: &mut Context<AccountsPage>,
    edit: impl FnOnce(&mut AccountsSnapshot),
) {
    let provider = page.provider;
    edit_store(page, cx, |store| {
        edit(
            store
                .snapshots
                .get_mut(&provider)
                .expect("the provider's accounts are loaded"),
        )
    });
}

pub(super) fn run(page: &mut AccountsPage, call: AccountCall, cx: &mut Context<AccountsPage>) {
    page.session.update(cx, |session, cx| {
        session.run(call, cx);
    });
}

pub(super) fn labels(page: &AccountsPage, cx: &App) -> std::collections::BTreeMap<String, String> {
    page.session.read(cx).store().labels.clone()
}

pub(super) fn usage(
    page: &AccountsPage,
    cx: &App,
) -> std::collections::HashMap<String, UsageReport> {
    page.session.read(cx).store().usage.clone()
}

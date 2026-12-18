use gpui::TestAppContext;
use minicode_connection::minicode_protocol::accounts::ManagerState;

use super::overview_tests::mount;
use super::test_support::edit_store;
use crate::settings::flow_tests::until;
use crate::settings::view::control_tests::click;

#[gpui::test]
fn the_single_manage_credentials_card_shows_and_flips_the_saved_setting(cx: &mut TestAppContext) {
    let (fixture, overview, cx) = mount(cx);
    overview.update(cx, |overview, cx| {
        for page in &overview.pages {
            page.update(cx, |page, cx| {
                edit_store(page, cx, |store| {
                    for snapshot in store.snapshots.values_mut() {
                        snapshot.manager.status = ManagerState::Unmanaged;
                    }
                    store.manage_credentials = true;
                })
            });
        }
    });
    click(cx, "Manage credentials");
    until(
        cx,
        "the card writes the opposite of the saved value",
        |_| !fixture.calls("settings.set").is_empty(),
    );
    let call = &fixture.calls("settings.set")[0];
    assert_eq!(call["params"]["key"], "accounts.manageCredentials");
    assert_eq!(call["params"]["value"], false);
}

use gpui::TestAppContext;
use minicode_connection::minicode_protocol::accounts::{
    AccountRotationState, AccountRotationView, ManagerState, RotationBlocker,
};

use super::AccountsOverview;
use super::test_support::edit_snapshot;
use crate::settings::flow_tests::{Fixture, until};

pub(super) fn mount(
    cx: &mut TestAppContext,
) -> (
    Fixture,
    gpui::Entity<AccountsOverview>,
    &mut gpui::VisualTestContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (overview, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AccountsOverview::new(fixture.machine.clone(), cx)
    });
    cx.simulate_a11y_activation();
    until(cx, "every provider snapshot arrives", |cx| {
        overview
            .read(cx)
            .pages
            .iter()
            .all(|page| page.read(cx).f.snapshot.is_some() && !page.read(cx).busy())
    });
    (fixture, overview, cx)
}

#[gpui::test]
fn a_rotation_error_shows_while_collapsed_and_details_name_the_target_and_blockers(
    cx: &mut TestAppContext,
) {
    let (_fixture, overview, cx) = mount(cx);
    let target = overview.update(cx, |overview, cx| {
        let page = overview.pages[0].clone();
        let target = page
            .read(cx)
            .view()
            .logins
            .first()
            .map(|login| login.id.clone());
        page.update(cx, |page, cx| {
            edit_snapshot(page, cx, |snapshot| {
                snapshot.manager.status = ManagerState::Managing;
                snapshot.rotation = Some(AccountRotationView {
                    enabled: false,
                    state: AccountRotationState::Waiting,
                    to_account_id: target.clone(),
                    error: Some("Synthetic rotation failure".into()),
                    blocked_sessions: vec![RotationBlocker {
                        session_id: "synthetic-session".into(),
                        reason: "busy".into(),
                    }],
                    ..Default::default()
                });
            })
        });
        overview.rotation_open.insert("claude".into(), false);
        cx.notify();
        target
    });
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("rotation-error-claude").is_some());
    assert!(cx.debug_bounds("rotation-blocked-claude").is_none());
    overview.update(cx, |overview, cx| {
        overview.rotation_open.insert("claude".into(), true);
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("rotation-error-claude").is_some());
    assert!(cx.debug_bounds("rotation-blocked-claude").is_some());
    assert_eq!(
        cx.debug_bounds("rotation-switching-claude").is_some(),
        target.is_some()
    );
}

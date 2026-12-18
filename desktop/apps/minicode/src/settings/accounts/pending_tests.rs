use super::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::view::control_tests::{click, press};
use gpui::{Focusable, TestAppContext, VisualTestContext};
use minicode_app_client::accounts::{Failure, PlaceDraft, ResetRequest, reset_intent};
use minicode_connection::accounts::AccountJobs;
use minicode_launch::testing::{locate, render_frame};
use minicode_ui::locator::{Find, Target};
use serde_json::json;

fn mount<'a>(
    cx: &'a mut TestAppContext,
    scenario: &str,
) -> (Fixture, Entity<AccountsPage>, &'a mut VisualTestContext) {
    let fixture = Fixture::with_scenario(cx, scenario);
    cx.update(minicode_ui::field::bind_keys);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AccountsPage::new(fixture.machine.clone(), AccountProvider::Claude, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(960.), gpui::px(900.)));
    cx.simulate_a11y_activation();
    until(cx, "accounts loaded", |cx| {
        page.read(cx).f.snapshot.is_some()
    });
    (fixture, page, cx)
}

fn overview(cx: &mut TestAppContext) -> (Fixture, Entity<AccountsPage>, &mut VisualTestContext) {
    let fixture = Fixture::with_scenario(cx, "demo");
    cx.update(minicode_ui::locator::start_locating);
    let (overview, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AccountsOverview::new(fixture.machine.clone(), cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(960.), gpui::px(900.)));
    cx.simulate_a11y_activation();
    let page = overview.read_with(cx, |overview, _| overview.pages[0].clone());
    until(cx, "accounts loaded", |cx| {
        page.read(cx).f.snapshot.is_some()
    });
    (fixture, page, cx)
}

fn pressable_count(cx: &mut VisualTestContext, id: &str) -> usize {
    minicode_launch::testing::with_frame(cx, |frame, _, _| {
        frame
            .iter()
            .filter(|item| item.target == Target::Press && item.id.as_deref() == Some(id))
            .count()
    })
}

fn names(cx: &mut VisualTestContext) -> Vec<String> {
    render_frame(cx);
    cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("accessibility reader")
            .controls()
            .into_iter()
            .map(|control| control.name)
            .collect()
    })
}

fn pressable(cx: &mut VisualTestContext, id: &str) -> bool {
    render_frame(cx);
    locate(cx, &Find::Id(id.into()), Some(Target::Press)).is_some()
}

fn failures(page: &AccountsPage) -> std::collections::HashMap<String, Failure> {
    page.f.jobs.failures(page.provider)
}

fn activate_parked(page: &mut AccountsPage, cx: &mut Context<AccountsPage>) {
    page.open_dialog(
        Dialog::Place(PlaceDraft {
            provider: AccountProvider::Claude,
            account: "parked".into(),
            action: minicode_app_client::rules::accounts::PlaceAction::Activate,
            from: String::new(),
            to: "@pi".into(),
            keep: false,
            force: false,
        }),
        cx,
    );
    page.confirm(cx);
    page.close_dialog(cx);
}

fn painted_under(cx: &mut VisualTestContext, selector: &'static str, fill: gpui::Hsla) -> bool {
    render_frame(cx);
    let badge = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.update(|window, _| {
        let scale = window.scale_factor();
        let center = gpui::point(
            gpui::ScaledPixels(f32::from(badge.center().x) * scale),
            gpui::ScaledPixels(f32::from(badge.center().y) * scale),
        );
        window.painted_quads().iter().any(|quad| {
            quad.background == gpui::solid_background(fill) && quad.bounds.contains(&center)
        })
    })
}

#[gpui::test]
fn closing_the_activation_dialog_mid_request_lets_it_finish_and_the_card_menu_shows_it_running(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = mount(cx, "demo");
    let faults = fixture.faults();
    faults.send(json!({"action": "hold", "method": "accounts.activate"}));
    press(cx, "account-actions-parked");
    click(cx, "Activate");
    press(cx, "account-destination-@pi");
    press(cx, "account-confirm");
    until(cx, "the activation reaches the machine", |_| {
        !fixture.calls("accounts.activate").is_empty()
    });
    render_frame(cx);
    assert!(
        locate(
            cx,
            &Find::Id("account-confirm".into()),
            Some(Target::Surface)
        )
        .is_some(),
        "the confirm button turns into its loading state"
    );
    press(cx, "account-cancel");
    assert!(
        page.read_with(cx, |page, _| page.dialog().is_none()),
        "Cancel hides the dialog while the activation runs"
    );
    render_frame(cx);
    assert!(
        cx.debug_bounds("account-actions-parked-loading").is_some(),
        "the card's actions button spins while its activation runs"
    );
    press(cx, "account-actions-parked");
    assert_eq!(
        page.read_with(cx, |page, _| page.menu.clone()),
        Some("parked".to_owned()),
        "the spinning actions button still opens its menu"
    );
    let shown = names(cx);
    assert!(
        shown.iter().any(|name| name == "Activating Pi"),
        "the menu names the running change: {shown:?}"
    );
    assert!(!shown.iter().any(|name| name == "Activate"));
    cx.simulate_keystrokes("escape");
    faults.send(json!({"action": "release", "method": "accounts.activate"}));
    until(cx, "the held activation lands in the cards", |cx| {
        let page = page.read(cx);
        page.place_change("parked").is_none()
            && page
                .view()
                .logins
                .iter()
                .any(|login| login.id == "parked" && login.place_ids.iter().any(|id| id == "@pi"))
    });
    render_frame(cx);
    assert!(cx.debug_bounds("account-actions-parked-loading").is_none());
    assert_eq!(fixture.calls("accounts.activate").len(), 1);
    page.read_with(cx, |page, _| {
        assert!(failures(page).is_empty(), "{:?}", failures(page));
        assert!(page.error().is_none(), "{:?}", page.error());
    });
}

#[gpui::test]
fn an_activation_refused_after_its_dialog_closed_marks_the_card_with_the_error_badge(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = mount(cx, "demo");
    fixture.faults().send(json!({
        "action": "fail",
        "method": "accounts.activate",
        "error": crate::support::mock_fault::wire_error("unavailable", "Synthetic activation refusal"),
    }));
    page.update(cx, |page, cx| {
        assert!(
            page.view().logins.iter().any(|login| login.id == "parked"),
            "parked fixture login"
        );
        activate_parked(page, cx);
    });
    until(cx, "the refusal reaches the card", |cx| {
        failures(page.read(cx)).contains_key("parked")
    });
    let failed = cx.update(|_, cx| minicode_ui::BadgeTone::Bad.fill(minicode_ui::theme(cx)));
    assert!(painted_under(cx, "account-failure-parked", failed));
    press(cx, "account-failure-parked");
    let shown = names(cx);
    assert!(
        shown
            .iter()
            .any(|name| name.starts_with("Activation failed")
                && name.contains("Synthetic activation refusal")),
        "the popup carries the whole refusal: {shown:?}"
    );
    click(cx, "Dismiss");
    page.read_with(cx, |page, _| {
        assert!(failures(page).is_empty());
        assert!(page.notice.is_none());
    });
}

#[gpui::test]
fn an_expired_login_shows_the_warning_badge_whose_popup_explains_and_signs_in_again(
    cx: &mut TestAppContext,
) {
    let (fixture, _page, cx) = mount(cx, "stress");
    let warn = cx.update(|_, cx| minicode_ui::BadgeTone::Warn.fill(minicode_ui::theme(cx)));
    assert!(painted_under(cx, "account-problem-expired", warn));
    press(cx, "account-problem-expired");
    let shown = names(cx);
    assert!(
        shown.iter().any(|name| {
            name.starts_with("Sign in again") && name.contains("stopped accepting this login")
        }),
        "the popup holds the full warning: {shown:?}"
    );
    click(cx, "Sign in again");
    until(cx, "sign-in again starts for that login", |_| {
        !fixture.calls("accounts.signin.start").is_empty()
    });
    assert_eq!(
        fixture.calls("accounts.signin.start")[0]["params"]["accountId"],
        "expired"
    );
}

#[gpui::test]
fn a_pending_rotation_switch_shows_its_new_state_and_leaves_the_page_usable(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = overview(cx);
    let faults = fixture.faults();
    faults.send(json!({"action": "hold", "method": "accounts.rotation.set"}));
    let saved = page.read_with(cx, |page, _| {
        page.f
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.rotation.as_ref())
            .expect("the demo machine rotates Claude")
            .enabled
    });
    let adds = pressable_count(cx, "signin");
    assert!(adds > 0, "each provider offers Add login");
    press(cx, "rotation-provider-claude");
    until(cx, "the rotation write reaches the machine", |_| {
        !fixture.calls("accounts.rotation.set").is_empty()
    });
    page.read_with(cx, |page, _| {
        assert!(page.running(&Op::Rotation));
        assert_eq!(page.shown_value(&Op::Rotation, saved), !saved);
    });
    assert_eq!(
        pressable_count(cx, "signin"),
        adds,
        "Add login stays usable"
    );
    faults.send(json!({"action": "release", "method": "accounts.rotation.set"}));
    until(cx, "the rotation write settles", |cx| {
        !page.read(cx).running(&Op::Rotation)
    });
}

#[gpui::test]
fn a_pending_manage_credentials_switch_leaves_the_page_usable(cx: &mut TestAppContext) {
    let (fixture, page, cx) = overview(cx);
    let faults = fixture.faults();
    faults.send(json!({
        "action": "hold",
        "method": "settings.set",
        "match": {"key": "accounts.manageCredentials"},
    }));
    page.update(cx, |page, cx| {
        super::test_support::edit_store(page, cx, |store| {
            for snapshot in store.snapshots.values_mut() {
                snapshot.manager.status = ManagerState::Unmanaged;
            }
            store.manage_credentials = false;
        })
    });
    let adds = pressable_count(cx, "signin");
    assert!(adds > 0, "each provider offers Add login");
    press(cx, "manage-credentials");
    until(cx, "the setting write reaches the machine", |_| {
        !fixture.calls("settings.set").is_empty()
    });
    page.read_with(cx, |page, _| {
        assert!(page.running(&Op::ManageCredentials));
        assert!(page.shown_value(&Op::ManageCredentials, false));
    });
    assert_eq!(
        pressable_count(cx, "signin"),
        adds,
        "Add login stays usable"
    );
    faults.send(json!({"action": "release", "method": "settings.set"}));
    until(cx, "the setting write settles", |cx| {
        !page.read(cx).running(&Op::ManageCredentials)
    });
}

#[gpui::test]
fn a_pending_rename_shows_the_new_name_and_leaves_the_page_usable(cx: &mut TestAppContext) {
    let (fixture, page, cx) = mount(cx, "demo");
    let faults = fixture.faults();
    faults.send(json!({
        "action": "hold",
        "method": "settings.set",
        "match": {"key": "accounts.labels"},
    }));
    press(cx, "account-actions-parked");
    click(cx, "Rename");
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("Renamed login");
    cx.update(|window, cx| window.focus(&page.read(cx).token_name.focus_handle(cx), cx));
    until(cx, "the label write reaches the machine", |_| {
        !fixture.calls("settings.set").is_empty()
    });
    page.read_with(cx, |page, _| {
        assert!(page.running(&Op::Label("parked".into())));
        assert!(
            page.view().logins.iter().any(
                |login| login.id == "parked" && login.display_name("claude") == "Renamed login"
            )
        );
    });
    assert!(pressable(cx, "signin"), "Add login stays usable");
    faults.send(json!({"action": "release", "method": "settings.set"}));
    until(cx, "the label write settles", |cx| {
        !page.read(cx).running(&Op::Label("parked".into()))
    });
}

#[gpui::test]
fn a_pending_forget_spins_its_card_and_leaves_the_page_usable(cx: &mut TestAppContext) {
    let (fixture, page, cx) = mount(cx, "demo");
    let faults = fixture.faults();
    faults.send(json!({"action": "hold", "method": "accounts.forget"}));
    press(cx, "account-actions-parked");
    click(cx, "Forget");
    until(cx, "the forget reaches the machine", |_| {
        !fixture.calls("accounts.forget").is_empty()
    });
    render_frame(cx);
    assert!(cx.debug_bounds("account-actions-parked-loading").is_some());
    assert!(pressable(cx, "signin"), "Add login stays usable");
    faults.send(json!({"action": "release", "method": "accounts.forget"}));
    until(cx, "the forgotten login leaves the cards", |cx| {
        !page
            .read(cx)
            .view()
            .logins
            .iter()
            .any(|login| login.id == "parked")
    });
}

#[gpui::test]
fn a_token_being_checked_can_be_closed_and_still_lands(cx: &mut TestAppContext) {
    let (fixture, page, cx) = mount(cx, "demo");
    let faults = fixture.faults();
    faults.send(json!({"action": "hold", "method": "accounts.addToken"}));
    page.update(cx, |page, cx| {
        page.open_dialog(
            Dialog::Secret {
                provider: AccountProvider::Claude,
                account: None,
            },
            cx,
        );
        page.secret.update(cx, |field, cx| {
            field.set_text(
                format!(
                    "{}-synthetic",
                    minicode_app_client::rules::accounts::CLAUDE_TOKEN_PREFIX
                ),
                cx,
            )
        });
    });
    press(cx, "account-confirm");
    until(cx, "the token reaches the machine", |_| {
        !fixture.calls("accounts.addToken").is_empty()
    });
    assert!(pressable(cx, "account-cancel"), "Cancel stays usable");
    press(cx, "account-cancel");
    assert!(page.read_with(cx, |page, _| page.dialog().is_none()));
    faults.send(json!({"action": "release", "method": "accounts.addToken"}));
    until(cx, "the checked token lands", |cx| {
        let page = page.read(cx);
        assert!(page.error().is_none(), "{:?}", page.error());
        page.f.flow.fresh_login.is_some() && !page.sign_in_pending()
    });
}

#[gpui::test]
fn a_pending_rotation_exclusion_leaves_the_auto_rotate_switch_usable(cx: &mut TestAppContext) {
    let (fixture, overview, cx) = super::overview_tests::mount(cx);
    let faults = fixture.faults();
    faults.send(json!({"action": "hold", "method": "accounts.rotation.set"}));
    press(cx, "rotation-expand-claude");
    press(cx, "rotation-login-parked");
    until(cx, "the exclusion reaches the machine", |_| {
        !fixture.calls("accounts.rotation.set").is_empty()
    });
    let page = overview.read_with(cx, |overview, _| overview.pages[0].clone());
    page.read_with(cx, |page, _| {
        assert!(page.running(&Op::RotationLogin("parked".into())));
        assert!(!page.shown_value(&Op::RotationLogin("parked".into()), true));
    });
    assert!(
        pressable(cx, "rotation-provider-claude"),
        "the auto-rotate switch stays usable"
    );
    faults.send(json!({"action": "release", "method": "accounts.rotation.set"}));
    until(cx, "the exclusion settles", |cx| {
        !page.read(cx).running(&Op::RotationLogin("parked".into()))
    });
}

struct Slot(Option<Entity<AccountsPage>>);

impl Render for Slot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::div().size_full().children(self.0.clone())
    }
}

fn host(cx: &mut TestAppContext) -> (Fixture, Entity<Slot>, &mut VisualTestContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    cx.update(minicode_ui::locator::start_locating);
    let (slot, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        Slot(None)
    });
    cx.simulate_resize(gpui::size(gpui::px(960.), gpui::px(900.)));
    cx.simulate_a11y_activation();
    (fixture, slot, cx)
}

fn enter(
    fixture: &Fixture,
    slot: &Entity<Slot>,
    provider: AccountProvider,
    cx: &mut VisualTestContext,
) -> Entity<AccountsPage> {
    let machine = fixture.machine.clone();
    let page = slot.update(cx, |slot, cx| {
        let page = cx.new(|cx| AccountsPage::new(machine, provider, cx));
        slot.0 = Some(page.clone());
        cx.notify();
        page
    });
    until(cx, "accounts loaded", |cx| {
        page.read(cx).f.snapshot.is_some()
    });
    page
}

fn leave(slot: &Entity<Slot>, page: Entity<AccountsPage>, cx: &mut VisualTestContext) {
    drop(page);
    slot.update(cx, |slot, cx| {
        slot.0 = None;
        cx.notify();
    });
    render_frame(cx);
}

fn shared_work(fixture: &Fixture, cx: &mut VisualTestContext) -> Entity<AccountJobs> {
    cx.update(|_, cx| AccountJobs::shared(&fixture.machine.machines, &fixture.machine.id, cx))
}

fn reset_offered(page: &Entity<AccountsPage>, cx: &mut VisualTestContext) {
    until(cx, "the Codex login's reset is offered", |cx| {
        page.read(cx)
            .view()
            .logins
            .iter()
            .any(|login| login.id == "codex-demo" && !login.resets.is_empty())
    });
}

#[gpui::test]
fn an_activation_keeps_spinning_after_leaving_accounts_and_lands_while_away(
    cx: &mut TestAppContext,
) {
    let (fixture, slot, cx) = host(cx);
    let faults = fixture.faults();
    faults.send(json!({"action": "hold", "method": "accounts.activate"}));
    let page = enter(&fixture, &slot, AccountProvider::Claude, cx);
    press(cx, "account-actions-parked");
    click(cx, "Activate");
    press(cx, "account-destination-@pi");
    press(cx, "account-confirm");
    until(cx, "the activation reaches the machine", |_| {
        !fixture.calls("accounts.activate").is_empty()
    });
    leave(&slot, page, cx);
    let page = enter(&fixture, &slot, AccountProvider::Claude, cx);
    render_frame(cx);
    assert!(
        cx.debug_bounds("account-actions-parked-loading").is_some(),
        "a reopened Accounts page still spins the login being switched"
    );
    assert_eq!(
        page.read_with(cx, |page, _| page
            .place_change("parked")
            .map(|change| change.progress.clone())),
        Some("Activating Pi".to_owned())
    );
    leave(&slot, page, cx);
    let work = shared_work(&fixture, cx);
    faults.send(json!({"action": "release", "method": "accounts.activate"}));
    until(cx, "the switch ends while Accounts is closed", |cx| {
        !work
            .read(cx)
            .book()
            .running(AccountProvider::Claude, &Op::Place("parked".into()))
    });
    let page = enter(&fixture, &slot, AccountProvider::Claude, cx);
    until(cx, "the reopened page shows the finished switch", |cx| {
        page.read(cx)
            .view()
            .logins
            .iter()
            .any(|login| login.id == "parked" && login.place_ids.iter().any(|id| id == "@pi"))
    });
    render_frame(cx);
    assert!(cx.debug_bounds("account-actions-parked-loading").is_none());
    page.read_with(cx, |page, _| {
        assert!(page.place_change("parked").is_none());
        assert!(failures(page).is_empty(), "{:?}", failures(page));
    });
    assert_eq!(fixture.calls("accounts.activate").len(), 1);
}

#[gpui::test]
fn an_activation_refused_while_accounts_is_closed_shows_the_error_badge_on_return(
    cx: &mut TestAppContext,
) {
    let (fixture, slot, cx) = host(cx);
    fixture.faults().send(json!({
        "action": "fail",
        "method": "accounts.activate",
        "error": crate::support::mock_fault::wire_error("unavailable", "Synthetic activation refusal"),
    }));
    let page = enter(&fixture, &slot, AccountProvider::Claude, cx);
    page.update(cx, |page, cx| {
        assert!(
            page.view().logins.iter().any(|login| login.id == "parked"),
            "parked fixture login"
        );
        activate_parked(page, cx);
    });
    leave(&slot, page, cx);
    let work = shared_work(&fixture, cx);
    until(cx, "the refusal is kept while Accounts is closed", |cx| {
        work.read(cx)
            .book()
            .failures(AccountProvider::Claude)
            .contains_key("parked")
    });
    let _page = enter(&fixture, &slot, AccountProvider::Claude, cx);
    let failed = cx.update(|_, cx| minicode_ui::BadgeTone::Bad.fill(minicode_ui::theme(cx)));
    assert!(painted_under(cx, "account-failure-parked", failed));
    press(cx, "account-failure-parked");
    let shown = names(cx);
    assert!(
        shown
            .iter()
            .any(|name| name.starts_with("Activation failed")
                && name.contains("Synthetic activation refusal")),
        "the popup carries the whole refusal: {shown:?}"
    );
}

#[gpui::test]
fn a_reset_can_be_closed_and_left_while_it_runs_and_its_success_needs_no_badge(
    cx: &mut TestAppContext,
) {
    let (fixture, slot, cx) = host(cx);
    let faults = fixture.faults();
    faults.send(json!({"action": "hold", "method": "usage.codex.consumeResetCredit"}));
    let page = enter(&fixture, &slot, AccountProvider::Codex, cx);
    reset_offered(&page, cx);
    press(cx, "account-actions-codex-demo");
    click(cx, "Use reset");
    press(cx, "account-confirm");
    until(cx, "the reset reaches the machine", |_| {
        !fixture.calls("usage.codex.consumeResetCredit").is_empty()
    });
    render_frame(cx);
    assert!(
        locate(
            cx,
            &Find::Id("account-confirm".into()),
            Some(Target::Surface)
        )
        .is_some(),
        "the confirm button turns into its loading state"
    );
    press(cx, "account-cancel");
    assert!(
        page.read_with(cx, |page, _| page.dialog().is_none()),
        "Cancel hides the dialog while the reset runs"
    );
    render_frame(cx);
    assert!(
        cx.debug_bounds("account-actions-codex-demo-loading")
            .is_some()
    );
    press(cx, "account-actions-codex-demo");
    let shown = names(cx);
    assert!(
        shown.iter().any(|name| name == "Using reset"),
        "the menu names the running reset: {shown:?}"
    );
    assert!(!shown.iter().any(|name| name == "Use reset"));
    cx.simulate_keystrokes("escape");
    leave(&slot, page, cx);
    let page = enter(&fixture, &slot, AccountProvider::Codex, cx);
    render_frame(cx);
    assert!(
        cx.debug_bounds("account-actions-codex-demo-loading")
            .is_some(),
        "a reopened Accounts page still spins the login whose reset runs"
    );
    faults.send(json!({"action": "release", "method": "usage.codex.consumeResetCredit"}));
    until(cx, "the reset ends", |cx| {
        !page.read(cx).running(&Op::Reset("codex-demo".into()))
    });
    render_frame(cx);
    assert!(
        cx.debug_bounds("account-actions-codex-demo-loading")
            .is_none()
    );
    assert!(
        cx.debug_bounds("account-failure-codex-demo").is_none(),
        "a spent reset needs no badge"
    );
    page.read_with(cx, |page, _| {
        assert!(failures(page).is_empty(), "{:?}", failures(page));
        assert!(page.error().is_none(), "{:?}", page.error());
    });
    assert_eq!(fixture.calls("usage.codex.consumeResetCredit").len(), 1);
}

#[gpui::test]
fn a_claude_folders_reset_is_used_like_a_codex_one_and_its_held_back_reset_says_why(
    cx: &mut TestAppContext,
) {
    let (fixture, slot, cx) = host(cx);
    let page = enter(&fixture, &slot, AccountProvider::Claude, cx);
    let resets = |page: &Entity<AccountsPage>, cx: &mut VisualTestContext| {
        page.read_with(cx, |page, _| {
            page.view()
                .logins
                .iter()
                .find(|login| login.id == "demo")
                .map(|login| login.resets.iter().map(|reset| reset.id.clone()).collect())
                .unwrap_or_else(Vec::<String>::new)
        })
    };
    until(cx, "the Claude login's resets are read", |cx| {
        page.read(cx)
            .view()
            .logins
            .iter()
            .any(|login| login.id == "demo" && login.resets.len() == 2)
    });
    render_frame(cx);
    assert!(
        cx.debug_bounds("login-reset-unavailable-claude-held")
            .is_some(),
        "a held-back reset says why"
    );
    assert!(
        cx.debug_bounds("login-reset-unavailable-claude-grant")
            .is_none()
    );
    press(cx, "account-actions-demo");
    click(cx, "Use reset");
    let shown = names(cx);
    assert!(
        shown
            .iter()
            .any(|name| name == "Use “New model launch: one Fable reset”?"),
        "{shown:?}"
    );
    press(cx, "account-confirm");
    until(cx, "the reset ends", |cx| {
        !page.read(cx).running(&Op::Reset("demo".into()))
    });
    let calls = fixture.calls("usage.codex.consumeResetCredit");
    assert_eq!(calls.len(), 1);
    let params = &calls[0]["params"];
    assert_eq!(params["provider"], "claude");
    assert_eq!(params["accountId"], "default");
    assert_eq!(params["creditId"], "claude-grant");
    assert_eq!(params["expectedIdentityKey"], "bob/work");
    until(cx, "the used reset leaves the list", |cx| {
        page.read(cx)
            .view()
            .logins
            .iter()
            .any(|login| login.id == "demo" && login.resets.len() == 1)
    });
    assert_eq!(resets(&page, cx), ["claude-held"]);
    page.read_with(cx, |page, _| {
        assert!(failures(page).is_empty(), "{:?}", failures(page));
        assert!(page.error().is_none(), "{:?}", page.error());
    });
    press(cx, "account-actions-demo");
    assert!(
        !names(cx).iter().any(|name| name == "Use reset"),
        "only a held-back reset is left, so no Use reset"
    );
}

#[gpui::test]
fn a_reset_without_credit_that_ends_after_closing_shows_the_warning_badge(cx: &mut TestAppContext) {
    let (fixture, slot, cx) = host(cx);
    let page = enter(&fixture, &slot, AccountProvider::Codex, cx);
    reset_offered(&page, cx);
    page.update(cx, |page, cx| {
        let login = page
            .view()
            .logins
            .into_iter()
            .find(|login| login.id == "codex-demo")
            .expect("Codex fixture login");
        let view = page.view();
        let slot = rules::usage_slot(&login.id, &login.place_ids, &view.places);
        let source = rules::login_usage_source(view.provider, &login.id, &slot);
        let identity = page
            .session
            .read(cx)
            .store()
            .usage
            .get(&rules::usage_source_key(&source))
            .and_then(|report| report.identity_key.clone());
        let rules::UsageSlot::Place { place_id } = slot else {
            panic!("the Codex fixture login is active in a folder");
        };
        let intent = reset_intent(ResetRequest {
            provider: AccountProvider::Codex,
            account: &login.id,
            place_id: Some(&place_id),
            credit: "spent-credit",
            identity: identity.as_deref(),
            key: uuid::Uuid::new_v4().to_string(),
        })
        .expect("the Codex fixture login has a usage identity");
        page.open_dialog(
            Dialog::Reset {
                intent,
                name: login.display_name("codex"),
                title: "Spent reset".into(),
                expires_at: None,
            },
            cx,
        );
        page.confirm(cx);
        page.close_dialog(cx);
    });
    until(cx, "the outcome reaches the card", |cx| {
        failures(page.read(cx)).contains_key("codex-demo")
    });
    let warn = cx.update(|_, cx| minicode_ui::BadgeTone::Warn.fill(minicode_ui::theme(cx)));
    assert!(painted_under(cx, "account-failure-codex-demo", warn));
    press(cx, "account-failure-codex-demo");
    let shown = names(cx);
    assert!(
        shown
            .iter()
            .any(|name| name == "No reset available. No banked resets are available."),
        "the popup carries the whole outcome: {shown:?}"
    );
    click(cx, "Dismiss");
    page.read_with(cx, |page, _| assert!(failures(page).is_empty()));
}

#[gpui::test]
fn a_rotation_refused_while_accounts_is_closed_is_shown_once_on_return(cx: &mut TestAppContext) {
    let (fixture, slot, cx) = host(cx);
    fixture.faults().send(json!({
        "action": "fail",
        "method": "accounts.rotation.set",
        "error": crate::support::mock_fault::wire_error("unavailable", "Synthetic rotation refusal"),
    }));
    let page = enter(&fixture, &slot, AccountProvider::Claude, cx);
    page.update(cx, |page, cx| page.rotate(true, cx));
    leave(&slot, page, cx);
    let work = shared_work(&fixture, cx);
    until(
        cx,
        "the rotation write ends while Accounts is closed",
        |cx| {
            !work
                .read(cx)
                .book()
                .running(AccountProvider::Claude, &Op::Rotation)
        },
    );
    let page = enter(&fixture, &slot, AccountProvider::Claude, cx);
    let shown = page.read_with(cx, |page, _| page.error());
    assert!(
        shown
            .as_deref()
            .is_some_and(|error| error.contains("Synthetic rotation refusal")),
        "the reopened page shows the refusal: {shown:?}"
    );
    leave(&slot, page, cx);
    let page = enter(&fixture, &slot, AccountProvider::Claude, cx);
    page.read_with(cx, |page, _| {
        assert!(page.error().is_none(), "shown once: {:?}", page.error())
    });
}

#[gpui::test]
fn a_named_token_added_after_leaving_accounts_still_gets_its_name(cx: &mut TestAppContext) {
    let (fixture, slot, cx) = host(cx);
    let faults = fixture.faults();
    faults.send(json!({"action": "hold", "method": "accounts.addToken"}));
    let page = enter(&fixture, &slot, AccountProvider::Claude, cx);
    page.update(cx, |page, cx| {
        page.open_dialog(
            Dialog::Secret {
                provider: AccountProvider::Claude,
                account: None,
            },
            cx,
        );
        page.secret.update(cx, |field, cx| {
            field.set_text(
                format!(
                    "{}-synthetic",
                    minicode_app_client::rules::accounts::CLAUDE_TOKEN_PREFIX
                ),
                cx,
            )
        });
        page.token_name
            .update(cx, |field, cx| field.set_text("Work token", cx));
    });
    press(cx, "account-confirm");
    until(cx, "the token reaches the machine", |_| {
        !fixture.calls("accounts.addToken").is_empty()
    });
    leave(&slot, page, cx);
    faults.send(json!({"action": "release", "method": "accounts.addToken"}));
    until(cx, "the name is saved with no Accounts page open", |_| {
        fixture.calls("settings.set").iter().any(|call| {
            call["params"]["key"] == "accounts.labels"
                && call["params"]["value"].to_string().contains("Work token")
        })
    });
    let page = enter(&fixture, &slot, AccountProvider::Claude, cx);
    until(cx, "the added login carries its name", |cx| {
        page.read(cx)
            .view()
            .logins
            .iter()
            .any(|login| login.display_name("claude") == "Work token")
    });
}

#[gpui::test]
fn reopening_add_token_mid_check_shows_the_running_check_not_an_empty_frozen_form(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = mount(cx, "demo");
    let faults = fixture.faults();
    faults.send(json!({"action": "hold", "method": "accounts.addToken"}));
    page.update(cx, |page, cx| {
        page.open_dialog(
            Dialog::Secret {
                provider: AccountProvider::Claude,
                account: None,
            },
            cx,
        );
        page.secret.update(cx, |field, cx| {
            field.set_text(
                format!(
                    "{}-synthetic",
                    minicode_app_client::rules::accounts::CLAUDE_TOKEN_PREFIX
                ),
                cx,
            )
        });
    });
    press(cx, "account-confirm");
    until(cx, "the token reaches the machine", |_| {
        !fixture.calls("accounts.addToken").is_empty()
    });
    press(cx, "account-cancel");
    press(cx, "signin");
    click(cx, "Setup token");
    render_frame(cx);
    assert!(
        cx.debug_bounds("account-secret").is_none(),
        "no empty, disabled token form while the first check runs"
    );
    assert!(
        locate(
            cx,
            &Find::Id("account-confirm".into()),
            Some(Target::Surface)
        )
        .is_some(),
        "the reopened dialog shows the running check"
    );
    assert!(
        pressable(cx, "account-cancel"),
        "the running check stays closable"
    );
    faults.send(json!({"action": "release", "method": "accounts.addToken"}));
    until(cx, "the check lands in the dialog showing it", |cx| {
        let page = page.read(cx);
        page.dialog().is_none() && page.f.flow.fresh_login.is_some()
    });
    press(cx, "signin");
    click(cx, "Setup token");
    render_frame(cx);
    assert!(
        cx.debug_bounds("account-secret").is_some(),
        "with no check running, Add token opens a fresh form"
    );
}

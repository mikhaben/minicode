use super::*;
use gpui::{AppContext, Modifiers, TestAppContext};
use minicode_connection::machines::{MachineId, Machines};
use serde_json::json;

impl gpui::Render for UsageFooter {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement, ParentElement, Styled};
        let usage = self.usage_entry(false, window, cx);
        let terminal = self.footer_terminal_entry(false, window, cx);
        gpui::div()
            .size_full()
            .flex()
            .items_end()
            .on_key_down(minicode_ui::focus::traverse)
            .children(usage)
            .child(terminal)
    }
}

fn edit_accounts(
    footer: &mut UsageFooter,
    cx: &mut Context<UsageFooter>,
    edit: impl FnOnce(&mut minicode_app_client::accounts::AccountStore),
) {
    let accounts = footer
        .accounts
        .clone()
        .expect("the footer follows its machine's accounts");
    accounts.update(cx, |accounts, cx| {
        accounts.stop_following();
        edit(accounts.store_mut());
        cx.notify();
    });
}

fn offline_footer(
    machines: &Entity<Machines>,
    id: &str,
    cx: &mut Context<UsageFooter>,
) -> UsageFooter {
    let mut footer = UsageFooter::new(Rc::new(|_, _, _| {}), cx);
    footer.set_target(
        Some(Machine {
            machines: machines.clone(),
            id: MachineId(id.into()),
        }),
        Some(UsageTarget::of(&session())),
        cx,
    );
    footer
}

fn read_usage(footer: &mut UsageFooter, cx: &mut Context<UsageFooter>) {
    let source = footer.source.clone().expect("a Codex folder source");
    edit_accounts(footer, cx, |store| {
        store.usage.insert(
            minicode_app_client::rules::accounts::usage_source_key(&source),
            report(),
        );
    });
}

fn reset_dialog(
    footer: &UsageFooter,
    cx: &App,
) -> Option<minicode_app_client::accounts::ResetIntent> {
    match &footer.accounts.as_ref()?.read(cx).flow().dialog {
        Some(minicode_app_client::accounts::Dialog::Reset { intent, .. }) => Some(intent.clone()),
        _ => None,
    }
}

pub(super) fn session() -> HostSessionSummary {
    serde_json::from_value(json!({
        "id":"one", "projectId":"project", "revision":1, "status":"idle", "createdAt":0, "updatedAt":0,
        "title":"Synthetic session", "harness":"codex", "cwd":"/synthetic", "model":"codex:model", "runtimeMode":"supervised"
    })).expect("synthetic session summary")
}

pub(crate) fn show_usage(footer: &mut UsageFooter, cx: &mut Context<UsageFooter>) {
    footer.session = Some(UsageTarget::of(&session()));
    footer.source = usage_source("codex", "codex:model");
    footer.report = Some(
        serde_json::from_value(json!({
            "windows": [
                {"kind":"session", "label":"5-hour", "usedPercent":25, "windowMinutes":300},
                {"kind":"weekly", "label":"Weekly", "usedPercent":92, "windowMinutes":10080}
            ], "resets":[], "identityKey":"synthetic-account"
        }))
        .expect("synthetic rate-limit windows"),
    );
    cx.notify();
}

pub(crate) fn show_google_usage(footer: &mut UsageFooter, cx: &mut Context<UsageFooter>) {
    let mut session = session();
    session.harness = HarnessId::new("antigravity");
    session.model = "antigravity:gemini-4-neon".into();
    footer.session = Some(UsageTarget::of(&session));
    footer.source = usage_source("antigravity", "antigravity:gemini-4-neon");
    footer.snapshot = Some(
        serde_json::from_value(json!({
            "manager": {"status": "managing"},
            "places": [{
                "id": "default",
                "provider": "antigravity",
                "path": "/synthetic/.gemini/antigravity-cli",
                "native": true,
                "liveSessions": 0,
                "harness": "antigravity",
                "label": "antigravity",
                "spawnable": true,
                "login": {"accountId": "google-demo", "kind": "oauth"}
            }],
            "accounts": [{
                "id": "google-demo",
                "provider": "antigravity",
                "kind": "oauth",
                "identityKey": "synthetic-google",
                "identity": {"name": "Google User", "email": "demo@example.com", "plan": "Pro"},
                "placeIds": ["default"],
                "pooled": false,
                "status": "ok",
                "createdAt": 0
            }]
        }))
        .expect("synthetic Google accounts snapshot"),
    );
    footer.report = Some(
        serde_json::from_value(json!({
            "windows": [
                {"kind":"session", "label":"5-hour", "usedPercent":29, "windowMinutes":300},
                {"kind":"weekly", "label":"Weekly", "usedPercent":16, "windowMinutes":10080}
            ], "resets":[], "identityKey":"synthetic-google"
        }))
        .expect("synthetic Google rate-limit windows"),
    );
    cx.notify();
}

pub(crate) fn wait_for_usage(footer: &mut UsageFooter, cx: &mut Context<UsageFooter>) {
    footer.session = Some(UsageTarget::of(&session()));
    footer.source = usage_source("codex", "codex:model");
    footer.report = None;
    cx.notify();
}

pub(crate) fn show_no_figures(footer: &mut UsageFooter, cx: &mut Context<UsageFooter>) {
    wait_for_usage(footer, cx);
    footer.report = Some(report());
}

pub(crate) fn ask_to_sign_in(footer: &mut UsageFooter, cx: &mut Context<UsageFooter>) {
    show_no_figures(footer, cx);
    footer.report.as_mut().expect("usage").failure = Some(UsageFailure {
        reason: UsageFailureReason::NotSignedIn,
        message: "Not signed in".into(),
    });
}

pub(crate) const PAUSED_MESSAGE: &str = "Subscription paused until its unpaid invoice is paid";

pub(crate) fn show_paused(footer: &mut UsageFooter, cx: &mut Context<UsageFooter>) {
    show_usage(footer, cx);
    let mut session = session();
    session.harness = HarnessId::new("claude");
    session.model = "claude:opus-5-5".into();
    footer.session = Some(UsageTarget::of(&session));
    footer.source = usage_source("claude", "claude:opus-5-5");
    footer.report.as_mut().expect("usage").failure = Some(UsageFailure {
        reason: UsageFailureReason::SubscriptionPaused,
        message: PAUSED_MESSAGE.into(),
    });
}

pub(crate) fn show_failed_read(
    footer: &mut UsageFooter,
    read_ago_ms: i64,
    cx: &mut Context<UsageFooter>,
) {
    show_usage(footer, cx);
    let report = footer.report.as_mut().expect("usage");
    report.failure = Some(UsageFailure {
        reason: UsageFailureReason::ReadFailed,
        message: "The provider couldn't be reached".into(),
    });
    report.fetched_at = Some(jiff::Timestamp::now().as_millisecond() - read_ago_ms);
}

pub(crate) const NO_PLAN_MESSAGE: &str =
    "Your ChatGPT plan doesn't include Codex. Upgrade to Plus to use it.";

pub(crate) fn show_codex_without_plan(footer: &mut UsageFooter, cx: &mut Context<UsageFooter>) {
    show_usage(footer, cx);
    footer.report.as_mut().expect("usage").failure = Some(UsageFailure {
        reason: UsageFailureReason::NoSubscription,
        message: NO_PLAN_MESSAGE.into(),
    });
}

#[gpui::test]
fn a_blocked_login_names_its_block_in_a_few_words(cx: &mut TestAppContext) {
    let footer = cx.new(|cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    footer.update(cx, |footer, cx| {
        show_codex_without_plan(footer, cx);
        assert_eq!(
            footer.block_label(UsageFailureReason::NoSubscription),
            "Codex not in plan"
        );
        assert_eq!(
            footer.block_label(UsageFailureReason::CreditsExhausted),
            "Out of credits"
        );
        assert_eq!(
            footer.block_label(UsageFailureReason::AccountRestricted),
            "Account restricted"
        );
        show_paused(footer, cx);
        assert_eq!(
            footer.block_label(UsageFailureReason::SubscriptionPaused),
            "Subscription paused"
        );
    });
}

fn report() -> UsageReport {
    serde_json::from_value(json!({"windows":[],"resets":[],"identityKey":"synthetic-account"}))
        .expect("synthetic usage")
}

#[gpui::test]
fn the_usage_chip_describes_each_rate_limit_window_to_assistive_technology(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (footer, cx) = cx.add_window_view(|_, cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    footer.update(cx, |footer, cx| {
        footer.session = Some(UsageTarget::of(&session()));
        footer.source = usage_source("codex", "codex:model");
        footer.report = Some(
            serde_json::from_value(json!({
                "windows": [
                    {"kind":"session", "label":"5-hour", "usedPercent":25, "windowMinutes":300},
                    {"kind":"weekly", "label":"Weekly", "usedPercent":80, "windowMinutes":10080}
                ], "resets":[], "identityKey":"synthetic-account"
            }))
            .expect("synthetic rate-limit windows"),
        );
        cx.notify();
    });
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, _| {
        let tree: serde_json::Value =
            serde_json::from_str(&window.debug_a11y_tree_json().expect("accessible footer"))
                .expect("tree JSON");
        let chip = tree["nodes"]
            .as_object()
            .expect("nodes")
            .values()
            .find(|node| node["aria"]["label"] == "Codex usage details")
            .expect("usage chip");
        assert_eq!(
            chip["aria"]["description"],
            "5-hour: 25% used · 5h window · Weekly: 80% used · wk window"
        );
    });
}

#[gpui::test]
fn a_daemon_auth_flag_opens_the_panel_and_switching_closes_it(cx: &mut TestAppContext) {
    let server = crate::support::serve_workspace("demo", "sign-in-refusal");
    let fixture = crate::settings::flow_tests::Fixture::with_server(cx, server);
    let create = |id: &str, cx: &mut TestAppContext| {
        let composer =
            cx.new(|cx| crate::composer::Composer::new(None, false, fixture.machine.clone(), cx));
        cx.new(|cx| {
            crate::session_view::SessionView::new(
                crate::drafts::DraftKey {
                    environment_id: "local".into(),
                    session_id: id.into(),
                },
                id.into(),
                composer,
                fixture.machine.clone(),
                Rc::new(crate::listing::Clock::system()),
                cx,
            )
        })
    };
    let flagged = create("session-sign-in-refusal", cx);
    let other = create("session-1", cx);
    crate::settings::flow_tests::until(cx, "both conversations arrive", |cx| {
        flagged.read(cx).live().value().is_some() && other.read(cx).live().value().is_some()
    });
    let footer = cx.new(|cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    footer.update(cx, |footer, cx| {
        footer.follow_session(Some(flagged.clone()), cx)
    });
    footer.read_with(cx, |footer, _| {
        assert!(
            footer.open && footer.auth_required,
            "the daemon's latest-turn sign-in flag opens the panel"
        )
    });
    footer.update(cx, |footer, cx| {
        footer.open = true;
        footer.follow_session(Some(flagged.clone()), cx);
        assert!(
            footer.open,
            "following the same view keeps a manually opened panel"
        );
        footer.follow_session(Some(other), cx);
        assert!(!footer.open, "another session must not inherit the panel");
        footer.follow_session(None, cx);
        assert!(!footer.open, "leaving the session surface closes its panel");
    });
}

#[gpui::test]
fn each_sign_in_request_opens_the_panel_once(cx: &mut TestAppContext) {
    let footer = cx.new(|cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    footer.update(cx, |footer, _| {
        footer.follow_sign_in(Some("session:turn-1".into()));
        assert!(footer.open && footer.auth_required, "a new request opens");
        footer.open = false;
        footer.follow_sign_in(Some("session:turn-1".into()));
        assert!(
            !footer.open && footer.auth_required,
            "the same request does not reopen a panel the user closed"
        );
        footer.follow_sign_in(Some("session:turn-2".into()));
        assert!(footer.open, "the next failed turn asks again");
        footer.follow_sign_in(None);
        assert!(!footer.auth_required);
    });
}

#[test]
fn pi_usage_names_only_the_configured_supported_subscription_provider() {
    assert_eq!(
        usage_source("pi", "pi:anthropic/claude/model"),
        Some(UsageSource::Pi {
            provider: PiUsageProvider::Anthropic
        })
    );
    assert_eq!(
        usage_source("pi", "pi:openai-codex/model"),
        Some(UsageSource::Pi {
            provider: PiUsageProvider::OpenaiCodex
        })
    );
    for unsupported in [
        "pi:default",
        "pi:anthropic/",
        "pi:openai/model",
        "anthropic/model",
    ] {
        assert_eq!(usage_source("pi", unsupported), None);
    }
    assert_eq!(
        usage_source("opencode", "anything"),
        Some(UsageSource::OpencodeGo)
    );
}

#[gpui::test]
fn a_usage_token_signin_opens_inline_and_replaces_the_selected_login(cx: &mut TestAppContext) {
    use crate::settings::flow_tests::{Fixture, until};
    use crate::settings::view::control_tests::{click, click_role};
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let dispatched = Rc::new(std::cell::Cell::new(false));
    let observed = dispatched.clone();
    let (footer, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut footer = UsageFooter::new(Rc::new(move |_, _, _| observed.set(true)), cx);
        let mut session = session();
        session.harness = HarnessId::new("claude");
        session.model = "claude:sonnet-5".into();
        footer.set_target(
            Some(fixture.machine.clone()),
            Some(UsageTarget::of(&session)),
            cx,
        );
        footer
    });
    until(cx, "accounts loaded", |cx| {
        footer.read(cx).snapshot.is_some()
    });
    footer.update(cx, |footer, cx| {
        edit_accounts(footer, cx, |store| {
            let snapshot = store
                .snapshots
                .get_mut(&AccountProvider::Claude)
                .expect("loaded accounts");
            let account = snapshot
                .accounts
                .iter_mut()
                .find(|account| account.id == "demo")
                .expect("active login");
            account.kind = AccountKind::Token;
            account.status = AccountStatus::Reconnect;
            for place in &mut snapshot.places {
                if let Some(login) = &mut place.login
                    && login.account_id == "demo"
                {
                    login.kind = AccountKind::Token;
                }
            }
            store.usage.clear();
        });
        footer.auth_required = true;
        footer.open = true;
        cx.notify();
    });
    cx.simulate_a11y_activation();
    click(cx, "Replace token");
    assert!(
        !dispatched.get(),
        "the usage panel must not navigate to Settings"
    );
    minicode_launch::testing::render_frame(cx);
    let field = cx
        .debug_bounds("account-secret")
        .expect("inline token field");
    cx.simulate_click(field.center(), Modifiers::none());
    cx.simulate_input(&format!(
        "{}synthetic",
        minicode_app_client::rules::accounts::CLAUDE_TOKEN_PREFIX
    ));
    click_role(cx, "Button", "Replace");
    until(cx, "replacement routed", |_| {
        !fixture.calls("accounts.replaceToken").is_empty()
    });
    assert_eq!(
        fixture.calls("accounts.replaceToken")[0]["params"]["accountId"],
        "demo"
    );
}

#[gpui::test]
fn a_remote_usage_signin_stays_inline_and_requests_the_machine_device_flow(
    cx: &mut TestAppContext,
) {
    use crate::settings::flow_tests::{Fixture, until};
    let fixture = Fixture::new(cx);
    let remote = cx.update(|cx| fixture.machine.bridged("mock-remote", cx));
    let remote = remote.expect("an SSH machine");
    let dispatched = Rc::new(std::cell::Cell::new(false));
    let observed = dispatched.clone();
    let (footer, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut footer = UsageFooter::new(Rc::new(move |_, _, _| observed.set(true)), cx);
        footer.set_target(Some(remote), Some(UsageTarget::of(&session())), cx);
        footer
    });
    until(cx, "remote accounts loaded", |cx| {
        footer.read(cx).snapshot.is_some()
    });
    footer.update(cx, |footer, cx| {
        edit_accounts(footer, cx, |store| store.usage.clear());
        footer.auth_required = true;
        footer.open = true;
        cx.notify();
    });
    cx.simulate_a11y_activation();
    crate::settings::view::control_tests::click(cx, "Sign in to Codex");
    until(cx, "remote inline sign-in routed", |_| {
        !fixture.calls("accounts.signin.start").is_empty()
    });
    assert!(!dispatched.get());
    assert!(footer.read_with(cx, |footer, _| footer.signin.is_some()));
    let calls = fixture.calls("accounts.signin.start");
    assert_eq!(calls[0]["env"], "mock-remote");
    assert_eq!(calls[0]["params"]["flow"], "device");
}

#[gpui::test]
fn selecting_another_machine_clears_usage_identity_and_pending_reset(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let footer = cx.new(|cx| offline_footer(&machines, "one", cx));
    let opened = footer.update(cx, |footer, cx| {
        read_usage(footer, cx);
        footer
            .accounts
            .as_ref()
            .map(|accounts| accounts.entity_id())
    });
    cx.run_until_parked();
    footer.update(cx, |footer, cx| {
        footer.confirm_reset("credit-one".into(), cx)
    });
    cx.run_until_parked();
    footer.update(cx, |footer, cx| {
        assert_eq!(footer.reset.as_deref(), Some("credit-one"));
        assert!(footer.report.is_some());
        footer
            .labels
            .insert("account:old".into(), "Private old name".into());
        footer.set_target(
            Some(Machine {
                machines,
                id: MachineId("two".into()),
            }),
            Some(UsageTarget::of(&session())),
            cx,
        );
        assert_ne!(
            footer
                .accounts
                .as_ref()
                .map(|accounts| accounts.entity_id()),
            opened
        );
        assert!(footer.report.is_none());
        assert!(footer.reset.is_none());
        assert!(footer.labels.is_empty());
        assert!(!footer.open);
    });
}

#[gpui::test]
fn replacing_the_client_for_the_same_machine_does_not_reuse_its_private_cache(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let one = cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let two = cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let footer = cx.new(|cx| offline_footer(&one, "local", cx));
    footer.update(cx, read_usage);
    cx.run_until_parked();
    footer.update(cx, |footer, cx| {
        assert!(footer.report.is_some());
        footer.set_target(
            Some(Machine {
                machines: two,
                id: MachineId::local(),
            }),
            Some(UsageTarget::of(&session())),
            cx,
        );
        assert!(footer.report.is_none());
    });
}

#[gpui::test]
fn a_reset_without_the_reported_identity_never_creates_an_operation(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let footer = cx.new(|cx| offline_footer(&machines, "one", cx));
    footer.update(cx, |footer, cx| {
        footer.confirm_reset("credit-one".into(), cx)
    });
    cx.run_until_parked();
    footer.update(cx, |footer, cx| {
        assert!(footer.reset.is_none());
        assert!(reset_dialog(footer, cx).is_none());
        assert!(!footer.refreshing, "no reset operation runs");
        assert!(
            footer
                .error
                .as_deref()
                .is_some_and(|error| error.contains("identity"))
        );
    });
}

#[gpui::test]
fn an_empty_usage_window_is_not_an_authentication_failure(cx: &mut TestAppContext) {
    let footer = cx.new(|cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    footer.update(cx, |footer, _| {
        footer.session = Some(UsageTarget::of(&session()));
        footer.source = usage_source("codex", "codex:model");
        footer.report = Some(report());
        assert!(!footer.needs_auth());
        footer.report.as_mut().expect("usage").failure = Some(UsageFailure {
            reason: UsageFailureReason::NotReported,
            message: "No active window".into(),
        });
        assert!(!footer.needs_auth());
        footer.report.as_mut().expect("usage").failure = Some(UsageFailure {
            reason: UsageFailureReason::NotSignedIn,
            message: "Not signed in".into(),
        });
        assert!(footer.needs_auth());
        footer.source = Some(UsageSource::OpencodeGo);
        assert!(!footer.needs_auth());
    });
}

#[gpui::test]
fn reset_confirmation_captures_the_identity_and_keeps_one_idempotency_key(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let footer = cx.new(|cx| offline_footer(&machines, "one", cx));
    footer.update(cx, read_usage);
    cx.run_until_parked();
    footer.update(cx, |footer, cx| {
        footer.confirm_reset("credit-one".into(), cx)
    });
    cx.run_until_parked();
    let pending = footer.update(cx, |footer, cx| {
        let pending = reset_dialog(footer, cx).expect("explicit confirmation");
        assert_eq!(pending.identity, "synthetic-account");
        assert_eq!(pending.credit, "credit-one");
        assert!(!pending.key.is_empty());
        footer.use_reset(cx);
        pending
    });
    cx.run_until_parked();
    footer.update(cx, |footer, cx| {
        assert_eq!(
            reset_dialog(footer, cx).expect("retained confirmation").key,
            pending.key
        );
    });
}

#[gpui::test]
fn the_terminal_control_creates_only_when_the_project_has_no_terminal(cx: &mut TestAppContext) {
    let captured = Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = captured.clone();
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (footer, cx) = cx.add_window_view(|_, cx| {
        let mut footer = UsageFooter::new(
            Rc::new(move |action, _, _| {
                output.borrow_mut().push(match action {
                    Action::NewTerminal => "new",
                    Action::ToggleTerminal(_) => "toggle",
                    Action::Accounts(_) => "accounts",
                })
            }),
            cx,
        );
        footer.set_terminals(Vec::new(), false, false, true, cx);
        footer
    });
    cx.run_until_parked();
    let control = cx
        .debug_bounds("footer-terminal-controls")
        .expect("visible terminal control");
    cx.simulate_click(control.center(), Modifiers::none());
    footer.update(cx, |footer, cx| {
        footer.set_terminals(Vec::new(), true, true, true, cx)
    });
    cx.run_until_parked();
    let control = cx
        .debug_bounds("footer-terminal-controls")
        .expect("existing dock control");
    cx.simulate_click(control.center(), Modifiers::none());
    assert_eq!(*captured.borrow(), vec!["new", "toggle"]);
}

#[gpui::test]
fn multiple_running_terminals_open_a_menu_instead_of_toggling_an_arbitrary_process(
    cx: &mut TestAppContext,
) {
    let captured = Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = captured.clone();
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        minicode_ui::menu::bind_keys(cx);
    });
    let terminals = vec![
        RunningTerminal {
            id: "one".into(),
            process: "build".into(),
            cwd: "/synthetic".into(),
            label: "first".into(),
        },
        RunningTerminal {
            id: "two".into(),
            process: "test".into(),
            cwd: "/synthetic".into(),
            label: "second".into(),
        },
    ];
    let rows = terminals.clone();
    let (footer, cx) = cx.add_window_view(|_, cx| {
        let mut footer = UsageFooter::new(
            Rc::new(move |action, _, _| {
                if let Action::ToggleTerminal(Some(id)) = action {
                    output.borrow_mut().push(id);
                }
            }),
            cx,
        );
        footer.set_terminals(rows, false, true, true, cx);
        footer
    });
    cx.run_until_parked();
    let controls = cx
        .debug_bounds("footer-terminal-controls")
        .expect("one running-terminal chip");
    cx.simulate_click(controls.center(), Modifiers::none());
    footer.read_with(cx, |footer, _| assert!(footer.terminal_menu));
    assert!(captured.borrow().is_empty());
    footer.update(cx, |footer, cx| {
        footer.set_terminals(terminals, true, true, true, cx)
    });
    cx.run_until_parked();
    let controls = cx
        .debug_bounds("footer-terminal-controls")
        .expect("open dock chip");
    cx.simulate_click(controls.center(), Modifiers::none());
    assert_eq!(*captured.borrow(), vec!["one"]);
}

#[gpui::test]
fn the_footer_names_pi_refresh_the_banked_resets_and_a_reset_being_applied(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (footer, cx) = cx.add_window_view(|_, cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    cx.simulate_a11y_activation();
    let controls = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            window.refresh();
            window.simulate_next_frame(cx);
        });
        cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("the footer has an accessible tree")
                .controls()
                .into_iter()
                .map(|control| (control.role, control.name))
                .collect::<Vec<_>>()
        })
    };
    let has = |controls: &[(String, String)], role: &str, name: &str| {
        controls
            .iter()
            .any(|(found_role, found)| found_role == role && found == name)
    };
    footer.update(cx, |footer, cx| {
        footer.session = Some(UsageTarget {
            session_id: "pi-session".into(),
            harness: HarnessId::new("pi"),
            model: "pi:anthropic/claude".into(),
        });
        footer.source = Some(UsageSource::Pi {
            provider: PiUsageProvider::Anthropic,
        });
        footer.open = true;
        cx.notify();
    });
    let shown = controls(cx);
    assert!(has(&shown, "Button", "Refresh Pi usage"), "{shown:?}");
    footer.update(cx, |footer, cx| {
        footer.source = usage_source("codex", "codex:model");
        footer.report = Some(
            serde_json::from_value(json!({
                "windows": [],
                "resets": [{ "id": "credit-one", "title": "Banked reset" }],
                "identityKey": "synthetic-account"
            }))
            .expect("synthetic usage with a reset"),
        );
        footer.open = true;
        footer.reset = Some("credit-one".into());
        footer.refreshing = true;
        cx.notify();
    });
    let shown = controls(cx);
    assert!(has(&shown, "Button", "Refresh usage"), "{shown:?}");
    assert!(has(&shown, "Group", "Available banked resets"), "{shown:?}");
    assert!(
        !has(&shown, "Button", "Confirm"),
        "a reset being applied offers no second confirmation: {shown:?}"
    );
    assert!(has(&shown, "Status", "Applying…"), "{shown:?}");
}

#[gpui::test]
fn a_banked_reset_keeps_its_use_button_beside_the_title_and_expiry(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (footer, cx) = cx.add_window_view(|_, cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    footer.update(cx, |footer, cx| {
        footer.session = Some(UsageTarget::of(&session()));
        footer.source = usage_source("codex", "codex:model");
        footer.report = Some(
            serde_json::from_value(json!({
                "windows": [],
                "resets": [
                    { "id": "credit-one", "title": "Full reset (Monthly)", "expiresAt": 4_102_444_800_000_i64 },
                    { "id": "credit-two", "title": "Full reset (Weekly)", "expiresAt": 4_102_444_800_000_i64 }
                ],
                "identityKey": "synthetic-account"
            }))
            .expect("synthetic usage with a reset"),
        );
        footer.open = true;
        cx.notify();
    });
    cx.run_until_parked();
    for id in ["credit-one", "credit-two"] {
        let row = cx
            .debug_bounds(Box::leak(
                format!("footer-banked-reset-{id}").into_boxed_str(),
            ))
            .expect("a banked reset row");
        let button = cx
            .debug_bounds(Box::leak(format!("footer-use-reset-{id}").into_boxed_str()))
            .expect("its Use reset button");
        assert!(
            button.top() >= row.top() && button.bottom() <= row.bottom(),
            "the button sits inside the row: row {row:?}, button {button:?}"
        );
        assert!(
            row.size.height <= gpui::px(50.),
            "two 16 pt text lines, 8 pt padding and a 1 pt border each side: {row:?}"
        );
    }
}

#[gpui::test]
fn a_claude_reset_offers_use_reset_like_codex_and_a_held_back_one_says_why_instead(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (footer, cx) = cx.add_window_view(|_, cx| UsageFooter::new(Rc::new(|_, _, _| {}), cx));
    footer.update(cx, |footer, cx| {
        footer.session = Some(UsageTarget::of(&session()));
        footer.source = usage_source("claude", "claude:model");
        footer.report = Some(
            serde_json::from_value(json!({
                "windows": [],
                "resets": [
                    { "id": "grant-a", "title": "New model launch: one Fable reset", "expiresAt": 4_102_444_800_000_i64 },
                    { "id": "grant-b", "title": "Fable reset", "expiresAt": 4_102_444_800_000_i64,
                      "unavailable": "Usable once you reach a limit it refills" }
                ],
                "identityKey": "synthetic-account"
            }))
            .expect("synthetic Claude usage with resets"),
        );
        footer.open = true;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("footer-use-reset-grant-a").is_some());
    assert!(
        cx.debug_bounds("footer-reset-unavailable-grant-a")
            .is_none()
    );
    assert!(cx.debug_bounds("footer-use-reset-grant-b").is_none());
    let row = cx
        .debug_bounds("footer-banked-reset-grant-b")
        .expect("the held-back reset is listed");
    let why = cx
        .debug_bounds("footer-reset-unavailable-grant-b")
        .expect("its reason");
    assert!(why.top() >= row.top() && why.bottom() <= row.bottom());
}

fn keyboard_footer(
    terminals: Vec<RunningTerminal>,
    active: bool,
    cx: &mut TestAppContext,
) -> (
    Entity<UsageFooter>,
    Rc<std::cell::RefCell<Vec<String>>>,
    &mut gpui::VisualTestContext,
) {
    let captured = Rc::new(std::cell::RefCell::new(Vec::new()));
    let output = captured.clone();
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        minicode_ui::menu::bind_keys(cx);
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        let footer = cx.new(|cx| {
            let mut footer = UsageFooter::new(
                Rc::new(move |action, _, _| {
                    output.borrow_mut().push(match action {
                        Action::NewTerminal => "new".to_owned(),
                        Action::ToggleTerminal(None) => "toggle".to_owned(),
                        Action::ToggleTerminal(Some(id)) => format!("toggle {id}"),
                        Action::Accounts(_) => "accounts".to_owned(),
                    })
                }),
                cx,
            );
            footer.set_terminals(terminals, false, active, true, cx);
            footer
        });
        KeyboardHost {
            start: minicode_ui::focus::ButtonFocus::new(cx),
            footer,
        }
    });
    cx.update(|window, _| window.activate_window());
    host.update_in(cx, |host, window, cx| host.start.focus(window, cx));
    cx.run_until_parked();
    let footer = host.read_with(cx, |host, _| host.footer.clone());
    (footer, captured, cx)
}

struct KeyboardHost {
    start: minicode_ui::focus::ButtonFocus,
    footer: Entity<UsageFooter>,
}

impl gpui::Render for KeyboardHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement, ParentElement, Styled};
        use minicode_ui::a11y::Named;
        use minicode_ui::focus::TracksButton;
        gpui::div()
            .size_full()
            .flex()
            .items_end()
            .on_key_down(minicode_ui::focus::traverse)
            .child(
                gpui::div()
                    .id("keyboard-start")
                    .size(gpui::px(10.))
                    .track_button(&self.start)
                    .named(gpui::Role::Button, "Start"),
            )
            .child(self.footer.clone())
    }
}

#[gpui::test]
fn tab_reaches_the_footer_terminal_and_space_toggles_the_dock(cx: &mut TestAppContext) {
    use crate::composer::test_keys::{activate, tab_to};
    let (_footer, captured, cx) = keyboard_footer(Vec::new(), true, cx);
    tab_to(super::entries::TERMINAL, cx);
    activate("space", cx);
    assert_eq!(
        *captured.borrow(),
        ["toggle"],
        "a keyboard user must reach Terminal and toggle the dock"
    );
}

#[gpui::test]
fn enter_on_running_terminals_opens_the_menu_and_escape_returns_focus_to_it(
    cx: &mut TestAppContext,
) {
    use crate::composer::test_keys::{activate, tab_to};
    let terminal = |id: &str, process: &str| RunningTerminal {
        id: id.into(),
        process: process.into(),
        cwd: "/synthetic".into(),
        label: id.into(),
    };
    let (footer, captured, cx) = keyboard_footer(
        vec![terminal("one", "build"), terminal("two", "test")],
        true,
        cx,
    );
    tab_to("Running terminals", cx);
    activate("enter", cx);
    footer.read_with(cx, |footer, _| {
        assert!(
            footer.terminal_menu,
            "Enter opens the running-terminals menu"
        )
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    footer.read_with(cx, |footer, _| assert!(!footer.terminal_menu));
    assert!(
        cx.update(|window, cx| footer.read(cx).terminal_button.is_focused(window)),
        "Escape must return focus to the Terminal button, not drop it"
    );
    assert!(captured.borrow().is_empty());
}

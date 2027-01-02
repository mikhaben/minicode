use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, WeakEntity};
use minibot_native::routines::Routines;
use minibot_native::settings::Page;
use minibot_native::settings::engine::EngineEvent;
use minicode_app_client::accounts::Dialog;
use minicode_connection::minicode_protocol::sessions::HostModelCatalog;
use minicode_theme::MiniMode;

use super::{SettingsHost, displayed_model};
use crate::live::tests::mock_flow::{connect, serve};

pub(super) const WAIT: Duration = Duration::from_secs(20);

#[gpui::test]
fn a_rejected_secret_stays_in_its_form_and_can_be_submitted_without_retyping(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::accounts::AccountProvider;
    let (host, cx, held) = settings_on(cx, Page::Accounts);
    let accounts = host.read_with(cx, |host, cx| {
        host.screen
            .as_ref()
            .expect("screen")
            .read(cx)
            .accounts
            .clone()
    });
    accounts.update(cx, |accounts, cx| {
        accounts.open_add(AccountProvider::Opencode, None, cx);
        accounts.session.update(cx, |session, cx| {
            session.open(
                Dialog::Secret {
                    provider: AccountProvider::Opencode,
                    account: None,
                },
                cx,
            )
        });
    });
    until_drawn(cx, "account-secret");
    let bounds = cx.debug_bounds("account-secret").expect("secret");
    cx.simulate_click(
        bounds.center() - gpui::point(gpui::px(40.), gpui::px(0.)),
        Modifiers::none(),
    );
    cx.simulate_input("synthetic-api-key");
    let control =
        crate::support::mock_fault::FaultControl::open(held._runtime.handle(), &held._server);
    control.send(serde_json::json!({"action":"fail","method":"accounts.addToken","times":1,"error":crate::support::mock_fault::wire_error("bad_request", "Synthetic token refused")}));
    click(cx, "submit-account-secret");
    let started = Instant::now();
    while accounts.read_with(cx, |accounts, _| accounts.busy()) {
        assert!(started.elapsed() < WAIT);
        cx.run_until_parked();
        std::thread::yield_now();
    }
    accounts.read_with(cx, |accounts, _| {
        assert!(matches!(accounts.dialog(), Some(Dialog::Secret { .. })));
        assert!(
            accounts
                .error()
                .is_some_and(|error| error.contains("Synthetic token refused"))
        );
    });
    click(cx, "submit-account-secret");
    let started = Instant::now();
    while accounts.read_with(cx, |accounts, _| accounts.dialog().is_some()) {
        assert!(started.elapsed() < WAIT, "the preserved value is accepted");
        cx.run_until_parked();
        std::thread::yield_now();
    }
}

#[gpui::test]
fn archives_follow_a_project_added_while_the_page_is_open(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::sessions::{
        ProjectsAdd, SessionsCreate, SessionsUpdate,
    };
    let (host, cx, _held) = settings_on(cx, Page::Chats);
    let archives = host.read_with(cx, |host, cx| {
        host.screen
            .as_ref()
            .expect("screen")
            .read(cx)
            .archives
            .clone()
    });
    let started = Instant::now();
    while !archives.read_with(cx, |archives, _| {
        archives.groups.iter().all(|group| group.loaded)
    }) {
        assert!(started.elapsed() < WAIT);
        cx.run_until_parked();
        std::thread::yield_now();
    }
    let project = wire_call::<ProjectsAdd>(
        &host,
        cx,
        serde_json::from_value(serde_json::json!({"cwd":"/synthetic/new-archive-project"}))
            .expect("project params"),
    );
    let (harness, model) = host.read_with(cx, |host, cx| {
        let home = host.live.read(cx).home.as_ref().expect("home");
        (home.session.harness, home.session.model.clone())
    });
    let session = wire_call::<SessionsCreate>(&host, cx, serde_json::from_value(serde_json::json!({"projectId":project.id,"harness":harness,"model":model,"runtimeMode":"supervised"})).expect("session params"));
    wire_call::<SessionsUpdate>(&host, cx, serde_json::from_value(serde_json::json!({"projectId":project.id,"sessionId":session.session_id,"archived":true})).expect("archive params"));
    let started = Instant::now();
    while !archives.read_with(cx, |archives, _| {
        archives
            .chats
            .iter()
            .any(|chat| chat.session_id == session.session_id)
    }) {
        assert!(
            started.elapsed() < WAIT,
            "the new project's archive arrives without Refresh"
        );
        cx.run_until_parked();
        std::thread::yield_now();
    }
}

#[gpui::test]
fn reopening_an_expired_sign_in_opens_the_replacement_page(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::accounts::{AccountProvider, SignInProgress};
    let (host, cx, _held) = settings_on(cx, Page::Accounts);
    let screen = host.read_with(cx, |host, _| host.screen.clone().expect("screen"));
    let accounts = screen.read_with(cx, |screen, _| screen.accounts.clone());
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = opened.clone();
    cx.update(|_, cx| {
        cx.subscribe(
            &screen,
            move |_, event: &minibot_native::settings::session::SessionEvent, _| {
                if let minibot_native::settings::session::SessionEvent::OpenUrl(url) = event {
                    seen.borrow_mut().push(url.clone());
                }
            },
        )
        .detach()
    });
    accounts.update(cx, |accounts, cx| {
        let progress: SignInProgress = serde_json::from_value(serde_json::json!({
            "signinId":"expired", "provider":"claude", "flow":"code", "state":"expired", "url":"https://example.invalid/old"
        })).expect("expired sign-in");
        accounts.open_add(AccountProvider::Claude, None, cx);
        accounts
            .session
            .update(cx, |session, cx| session.open(Dialog::SignIn(progress), cx));
    });
    click(cx, "open-signin-page");
    let started = Instant::now();
    while opened.borrow().is_empty() {
        assert!(
            started.elapsed() < WAIT,
            "Open page opens the replacement URL without another click"
        );
        cx.run_until_parked();
        std::thread::yield_now();
    }
    assert_ne!(opened.borrow()[0], "https://example.invalid/old");
}

#[gpui::test]
fn an_engine_save_holds_the_controls_and_retries_an_uncertain_command(cx: &mut TestAppContext) {
    let (host, cx, held) = settings_on(cx, Page::Engine);
    let control =
        crate::support::mock_fault::FaultControl::open(held._runtime.handle(), &held._server);
    control.send(serde_json::json!({"action":"hold", "method":"sessions.configure"}));
    host.update(cx, |host, cx| {
        host.use_last_used(false, cx);
        host.model_settings(
            false,
            [("thinking".to_owned(), "high".to_owned())].into(),
            cx,
        )
    });
    let engine = host.read_with(cx, |host, cx| {
        host.screen
            .as_ref()
            .expect("screen")
            .read(cx)
            .engine
            .clone()
    });
    assert!(
        engine.read_with(cx, |engine, _| engine.busy),
        "a pending configure locks Engine immediately"
    );
    cx.run_until_parked();
    control.drop_link();
    let started = Instant::now();
    while !host.read_with(cx, |host, cx| host.agent.read(cx).uncertain.is_some()) {
        assert!(
            started.elapsed() < WAIT,
            "the lost configure answer becomes uncertain"
        );
        cx.run_until_parked();
        std::thread::yield_now();
    }
    control.send(serde_json::json!({"action":"release", "method":"sessions.configure"}));
    control.release_link();
    until_drawn(cx, "retry-engine-model");
    click(cx, "retry-engine-model");
    let started = Instant::now();
    while engine.read_with(cx, |engine, _| engine.busy) {
        assert!(
            started.elapsed() < WAIT,
            "the original configure is confirmed"
        );
        cx.run_until_parked();
        std::thread::yield_now();
    }
    engine.read_with(cx, |engine, _| {
        assert!(engine.error.is_none(), "{:?}", engine.error)
    });
}

pub(super) fn drawn(cx: &mut VisualTestContext, selector: &str) -> bool {
    let selector: &'static str = selector.to_owned().leak();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector).is_some()
}

pub(super) fn until_drawn(cx: &mut VisualTestContext, selector: &str) {
    let started = Instant::now();
    while !drawn(cx, selector) {
        assert!(
            started.elapsed() < WAIT,
            "{selector} is not drawn within {WAIT:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn click(cx: &mut VisualTestContext, selector: &str) {
    until_drawn(cx, selector);
    let bounds = cx
        .debug_bounds(selector.to_owned().leak())
        .expect("drawn bounds");
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

pub(super) fn escape(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
}

fn shown(cx: &mut VisualTestContext, layers: &[&str]) -> Vec<String> {
    layers
        .iter()
        .filter(|layer| drawn(cx, layer))
        .map(|layer| (*layer).to_owned())
        .collect()
}

fn show_page(host: &Entity<SettingsHost>, page: Page, cx: &mut VisualTestContext) {
    host.update(cx, |host, cx| {
        let screen = host.screen.clone().expect("Settings on a machine");
        screen.read(cx).settings.clone().update(cx, |settings, cx| {
            settings.page = page;
            cx.notify();
        });
    });
    cx.run_until_parked();
}

pub(super) struct Held {
    _server: crate::support::MockServer,
    _runtime: tokio::runtime::Runtime,
    _root: tempfile::TempDir,
}

pub(super) fn settings_on(
    cx: &mut TestAppContext,
    page: Page,
) -> (Entity<SettingsHost>, &mut VisualTestContext, Held) {
    settings_in_world(cx, page, false)
}

fn settings_in_world(
    cx: &mut TestAppContext,
    page: Page,
    paired: bool,
) -> (Entity<SettingsHost>, &mut VisualTestContext, Held) {
    let (server, endpoint) = serve("home");
    let (live, runtime) = if paired {
        cx.executor().allow_parking();
        let runtime = minicode_connection::runtime().expect("fixture runtime");
        let live = cx.new(|cx| crate::app::capture_home::connect(&endpoint, runtime.handle(), cx));
        live.update(cx, |live, cx| {
            crate::app::capture_home::connect_this_mac(live, &endpoint, cx);
        });
        (live, runtime)
    } else {
        connect(cx, endpoint)
    };
    let root = tempfile::tempdir().expect("a data root");
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        crate::app::apply_theme(MiniMode::Night, cx);
    });
    let data = root.path().to_path_buf();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        SettingsHost::new(
            live,
            data,
            WeakEntity::new_invalid(),
            window.appearance(),
            window.window_handle(),
            cx,
        )
    });
    cx.simulate_resize(gpui::size(gpui::px(1920.), gpui::px(1600.)));
    host.update(cx, |host, cx| host.open_at(page, "Atlas".into(), cx));
    until_drawn(cx, "settings-close");
    let held = Held {
        _server: server,
        _runtime: runtime,
        _root: root,
    };
    (host, cx, held)
}

#[gpui::test]
fn settings_capture_uses_the_browser_peer_identity_and_address(cx: &mut TestAppContext) {
    let (host, cx, _held) = settings_in_world(cx, Page::Machines, true);
    cx.update(|_, cx| cx.set_global(crate::app::capture_home::FixtureMachineNames));
    host.update(cx, |host, cx| host.capture_preview(cx));
    host.read_with(cx, |host, cx| {
        let screen = host.screen.as_ref().expect("Settings session").read(cx);
        let page = screen.settings.read(cx).pages[&Page::Machines]
            .clone()
            .downcast::<minibot_native::machines::MachinesPage>()
            .expect("Machines page");
        let page = page.read(cx);
        let atlas = page
            .tiles
            .iter()
            .find(|tile| tile.id.0 == "atlas")
            .expect("the test connection");
        assert_eq!(atlas.address, "atlas.test");
        assert_eq!(atlas.name, "Atlas");
        assert_eq!(atlas.own.as_deref(), Some("synthetic-atlas"));
    });
    until_drawn(cx, "local-connections");
    click(cx, "machine-row-atlas");
    assert!(!drawn(cx, "local-connections"));
    click(cx, "machine-row-local");
    until_drawn(cx, "local-connections");
}

#[gpui::test]
fn returning_to_the_window_reads_permissions_again(cx: &mut TestAppContext) {
    let (host, cx, _held) = settings_on(cx, Page::Permissions);
    cx.update(|window, _| window.activate_window());
    let permissions = host.read_with(cx, |host, cx| {
        host.screen
            .as_ref()
            .expect("Settings session")
            .read(cx)
            .permissions
            .clone()
    });
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if permissions.read_with(cx, |permissions, _| permissions.report.is_some()) {
            break;
        }
        assert!(started.elapsed() < WAIT, "initial permission report");
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.deactivate_window();
    permissions.update(cx, |permissions, cx| {
        permissions.error = Some("Synthetic stale permission read".into());
        cx.notify();
    });
    cx.update(|window, _| window.activate_window());
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if permissions.read_with(cx, |permissions, _| permissions.error.is_none()) {
            break;
        }
        assert!(
            started.elapsed() < WAIT,
            "window return must re-read permissions and clear a stale read error"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wire_call<M: minicode_connection::minicode_protocol::Method>(
    host: &Entity<SettingsHost>,
    cx: &mut VisualTestContext,
    params: M::Params,
) -> M::Result {
    let (machines, machine) = host.read_with(cx, |host, cx| {
        host.live
            .read(cx)
            .settings_connection()
            .expect("Settings connection")
    });
    let request = machines.read_with(cx, |machines, cx| {
        machines.request::<M>(&machine, params, cx)
    });
    cx.foreground_executor()
        .block_test(request)
        .expect("synthetic request")
}

#[gpui::test]
fn backup_models_show_pending_choices_block_duplicates_and_roll_back_a_refused_save(
    cx: &mut TestAppContext,
) {
    let (host, cx, _held) = settings_on(cx, Page::Engine);
    let engine = host.read_with(cx, |host, cx| {
        host.screen
            .as_ref()
            .expect("Settings session")
            .read(cx)
            .engine
            .clone()
    });
    let started = Instant::now();
    while !engine.read_with(cx, |engine, _| engine.settings_loaded) {
        cx.run_until_parked();
        assert!(started.elapsed() < WAIT);
        std::thread::sleep(Duration::from_millis(10));
    }
    let next = vec![
        serde_json::from_value(
            serde_json::json!({"harness":"claude","model":"claude:sonnet","modelSettings":{}}),
        )
        .expect("synthetic backup"),
    ];
    wire_call::<crate::support::mock_fault::MockFault>(
        &host,
        cx,
        serde_json::json!({"action":"hold","method":"settings.set","match":{"key":"models.fallbacks"}}),
    );
    engine.update(cx, |_, cx| cx.emit(EngineEvent::Backups(next.clone())));
    cx.run_until_parked();
    engine.read_with(cx, |engine, _| {
        assert_eq!(
            engine.backups, next,
            "pending backups must be visible before the machine answers"
        )
    });
    click(cx, "add-backup");
    assert!(
        !drawn(cx, "add-backup-model-browser"),
        "pending fallback saves disable Add"
    );
    wire_call::<crate::support::mock_fault::MockFault>(
        &host,
        cx,
        serde_json::json!({"action":"release","method":"settings.set"}),
    );
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if engine.read_with(cx, |engine, _| !engine.backups_saving) {
            break;
        }
        assert!(started.elapsed() < WAIT);
        std::thread::sleep(Duration::from_millis(10));
    }
    wire_call::<crate::support::mock_fault::MockFault>(
        &host,
        cx,
        serde_json::json!({"action":"fail","method":"settings.set","error":crate::support::mock_fault::wire_error("internal","Synthetic backup save refused")}),
    );
    engine.update(cx, |_, cx| cx.emit(EngineEvent::Backups(Vec::new())));
    cx.run_until_parked();
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if engine.read_with(cx, |engine, _| engine.backups_error.is_some()) {
            break;
        }
        assert!(
            started.elapsed() < WAIT,
            "refused backup save must report its error"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    engine.read_with(cx, |engine, _| {
        assert_eq!(engine.backups, next);
        assert!(!engine.backups_saving);
    });
}

#[gpui::test]
fn archive_after_keeps_a_pending_choice_through_a_snapshot_and_rolls_back_a_refusal(
    cx: &mut TestAppContext,
) {
    use minibot_native::settings::archives::{AfterRead, ArchiveEvent};
    let (host, cx, _held) = settings_on(cx, Page::Chats);
    let archives = host.read_with(cx, |host, cx| {
        host.screen
            .as_ref()
            .expect("Settings session")
            .read(cx)
            .archives
            .clone()
    });
    let started = Instant::now();
    while !archives.read_with(cx, |archives, _| archives.after.read == AfterRead::Ready) {
        cx.run_until_parked();
        assert!(started.elapsed() < WAIT);
        std::thread::sleep(Duration::from_millis(10));
    }
    wire_call::<crate::support::mock_fault::MockFault>(
        &host,
        cx,
        serde_json::json!({"action":"hold","method":"settings.set","match":{"key":"sessions.autoArchiveDays.minibot","value":1}}),
    );
    let machine = archives.read_with(cx, |archives, _| archives.machine.clone());
    archives.update(cx, |_, cx| {
        cx.emit(ArchiveEvent::After {
            machine: machine.clone(),
            days: Some(1),
        })
    });
    cx.run_until_parked();
    archives.read_with(cx, |archives, _| {
        assert_eq!(archives.after.saving, Some(Some(1)))
    });
    wire_call::<minicode_connection::minicode_protocol::settings::SettingsSet>(&host, cx,
        serde_json::from_value(serde_json::json!({"key":"accounts.labels","value":{"account:synthetic":"A snapshot while saving"}})).expect("synthetic setting"));
    archives.read_with(cx, |archives, _| {
        assert_eq!(
            archives.after.saving,
            Some(Some(1)),
            "an unrelated snapshot cannot erase the pending archive choice"
        )
    });
    wire_call::<crate::support::mock_fault::MockFault>(
        &host,
        cx,
        serde_json::json!({"action":"release","method":"settings.set"}),
    );
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if archives.read_with(cx, |archives, _| archives.after.saving.is_none()) {
            break;
        }
        assert!(started.elapsed() < WAIT);
        std::thread::sleep(Duration::from_millis(10));
    }
    archives.read_with(cx, |archives, _| assert_eq!(archives.days, Some(1)));
    wire_call::<crate::support::mock_fault::MockFault>(
        &host,
        cx,
        serde_json::json!({"action":"fail","method":"settings.set","error":crate::support::mock_fault::wire_error("internal","Synthetic archive save refused")}),
    );
    archives.update(cx, |_, cx| {
        cx.emit(ArchiveEvent::After {
            machine,
            days: Some(30),
        })
    });
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if archives.read_with(cx, |archives, _| archives.after.save_error.is_some()) {
            break;
        }
        assert!(started.elapsed() < WAIT);
        std::thread::sleep(Duration::from_millis(10));
    }
    archives.read_with(cx, |archives, _| {
        assert_eq!(archives.days, Some(1));
        assert!(archives.after.saving.is_none());
    });
}

#[gpui::test]
fn escape_closes_only_the_top_settings_layer_and_settings_last(cx: &mut TestAppContext) {
    let (host, cx, _held) = settings_on(cx, Page::Accounts);

    host.update(cx, |host, cx| {
        let screen = host.screen.clone().expect("Settings on a machine");
        let accounts = screen.read(cx).accounts.clone();
        accounts.update(cx, |accounts, cx| {
            accounts.session.update(cx, |session, cx| {
                session.open(Dialog::Blocked("Park it first".into()), cx)
            });
        });
        let harness = "claude".parse().expect("a harness");
        host.pending_switch = Some((
            displayed_model(&HostModelCatalog::default(), harness, "claude:opus"),
            false,
        ));
        cx.notify();
    });
    let layers = [
        "confirm-model-switch",
        "cancel-account-dialog",
        "settings-close",
    ];
    assert_eq!(shown(cx, &layers), layers);
    for closed in 1..layers.len() {
        escape(cx);
        assert_eq!(shown(cx, &layers), layers[closed..], "Escape {closed}");
    }

    show_page(&host, Page::Routines, cx);
    let routines = host.read_with(cx, |host, cx| {
        let screen = host
            .screen
            .as_ref()
            .expect("Settings on a machine")
            .read(cx);
        let settings = screen.settings.read(cx);
        settings.pages[&Page::Routines]
            .clone()
            .downcast::<Routines>()
            .expect("the Routines page")
    });
    routines.update(cx, |routines, cx| routines.open(None, cx));
    click(cx, "routine-time");
    let routine = ["done-time", "routine-name-field", "settings-close"];
    assert_eq!(shown(cx, &routine), routine);
    escape(cx);
    assert_eq!(
        shown(cx, &routine),
        routine[1..],
        "the time wheel closes alone"
    );

    show_page(&host, Page::Machines, cx);
    click(cx, "add-machine");
    let machine = ["cancel-pair-machine", "settings-close"];
    assert_eq!(shown(cx, &machine), machine);
    escape(cx);
    assert_eq!(
        shown(cx, &machine),
        machine[1..],
        "the pairing dialog closes alone"
    );

    escape(cx);
    assert!(
        !host.read_with(cx, |host, _| host.is_open()),
        "Settings closes last"
    );
    assert!(!drawn(cx, "settings-close"));
}

const LAST_DEVICE: &str = "synthetic-minicode-mac";

fn wheel_down(cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: at,
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-300.))),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_machines_page_in_settings_wheels_to_its_last_device_and_revokes_it(cx: &mut TestAppContext) {
    let (host, cx, _held) = settings_on(cx, Page::Machines);
    let row = format!("device-{LAST_DEVICE}");
    let revoke = format!("revoke-device-{LAST_DEVICE}");
    until_drawn(cx, &revoke);
    let machines = host.read_with(cx, |host, cx| {
        let screen = host
            .screen
            .as_ref()
            .expect("Settings on a machine")
            .read(cx);
        screen.settings.read(cx).pages[&Page::Machines]
            .clone()
            .downcast::<minibot_native::machines::MachinesPage>()
            .expect("the Machines page")
    });
    let started = Instant::now();
    while machines.read_with(cx, |page, _| page.panels.values().any(|panel| panel.busy)) {
        assert!(started.elapsed() < WAIT, "the device panel stays busy");
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    let top = |cx: &mut VisualTestContext| {
        drawn(cx, "settings-close");
        cx.debug_bounds(row.clone().leak())
            .expect("the last device row")
            .origin
            .y
    };
    let close = cx.debug_bounds("settings-close").expect("the close button");
    let over_page = gpui::point(
        close.origin.x - gpui::px(400.),
        close.origin.y + gpui::px(300.),
    );
    let resting = top(cx);
    let mut shown = resting;
    for _ in 0..10 {
        wheel_down(cx, over_page);
        let now = top(cx);
        if now == shown {
            break;
        }
        shown = now;
    }
    assert!(shown < resting, "the page scrolls toward its last device");
    click(cx, &revoke);
    assert!(
        drawn(cx, "confirm-machine"),
        "the last device's Revoke is reachable"
    );
}

fn tab_to(cx: &mut VisualTestContext, name: &str) {
    cx.simulate_a11y_activation();
    let mut visited = Vec::new();
    for _ in 0..80 {
        cx.simulate_keystrokes("tab");
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let focused = cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .and_then(|tree| tree.focused())
            .map(|control| control.name);
        if focused
            .as_ref()
            .is_some_and(|focused| focused.starts_with(name))
        {
            return;
        }
        visited.push(focused);
    }
    panic!("Tab never reaches {name}; it visits {visited:?}");
}

fn open_by_keyboard(cx: &mut VisualTestContext, name: &str) {
    tab_to(cx, name);
    let enter = gpui::Keystroke::parse("enter").expect("a keystroke");
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    cx.run_until_parked();
}

fn reopened_by_enter(cx: &mut VisualTestContext, layer: &str) -> bool {
    assert!(!drawn(cx, layer), "{layer} closed");
    let enter = gpui::Keystroke::parse("enter").expect("a keystroke");
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui::KeyUpEvent { keystroke: enter });
    cx.run_until_parked();
    drawn(cx, layer)
}

#[gpui::test]
fn a_closed_settings_layer_returns_focus_to_the_control_that_opened_it(cx: &mut TestAppContext) {
    let (host, cx, _held) = settings_on(cx, Page::Machines);
    open_by_keyboard(cx, "Add machine");
    until_drawn(cx, "cancel-pair-machine");
    tab_to(cx, "Cancel");
    escape(cx);
    assert!(
        reopened_by_enter(cx, "cancel-pair-machine"),
        "Escape gives focus back to Add machine"
    );
    click(cx, "cancel-pair-machine");
    assert!(
        reopened_by_enter(cx, "cancel-pair-machine"),
        "Cancel gives focus back to Add machine"
    );
    escape(cx);

    show_page(&host, Page::Routines, cx);
    let routines = host.read_with(cx, |host, cx| {
        let screen = host
            .screen
            .as_ref()
            .expect("Settings on a machine")
            .read(cx);
        screen.settings.read(cx).pages[&Page::Routines]
            .clone()
            .downcast::<Routines>()
            .expect("the Routines page")
    });
    routines.update(cx, |routines, cx| routines.open(None, cx));
    click(cx, "routine-time");
    until_drawn(cx, "done-time");
    tab_to(cx, "Done");
    escape(cx);
    assert!(
        reopened_by_enter(cx, "done-time"),
        "the nested time wheel gives focus back to its opener"
    );
    assert!(drawn(cx, "settings-close"), "Settings stays open");
}

fn seeded_routine(
    home: &str,
    index: usize,
) -> minicode_connection::minicode_protocol::automations::Automation {
    serde_json::from_value(serde_json::json!({
        "id": format!("seeded-{index}"), "name": format!("Seeded routine {index}"),
        "prompt": "Summarize my day", "harness": "claude", "model": "claude:opus",
        "modelSettings": {}, "cwd": "/synthetic/minibot", "workspaceMode": "local",
        "runtimeMode": "supervised", "triggerKind": "time", "triggerEvent": "daily",
        "scheduleKind": "daily", "minute": 0, "time": "08:30", "dayOfWeek": 1,
        "triggers": [], "missedRunGraceMinutes": 30, "enabled": true,
        "targetSessionId": home, "app": "minibot", "createdAt": 1, "updatedAt": 1
    }))
    .expect("a synthetic routine")
}

#[gpui::test]
fn the_routines_page_keeps_new_routine_visible_while_the_list_scrolls(cx: &mut TestAppContext) {
    let (host, cx, _held) = settings_on(cx, Page::Routines);
    let routines = host.read_with(cx, |host, cx| {
        let screen = host
            .screen
            .as_ref()
            .expect("Settings on a machine")
            .read(cx);
        screen.settings.read(cx).pages[&Page::Routines]
            .clone()
            .downcast::<Routines>()
            .expect("the Routines page")
    });
    until_drawn(cx, "new-routine");
    routines.update(cx, |routines, cx| {
        let home = routines
            .profile
            .as_ref()
            .and_then(|profile| profile.home.as_ref())
            .map(|home| home.session_id.clone())
            .expect("the page knows Mini's home");
        let seeded = (0..20).map(|index| seeded_routine(&home, index)).collect();
        routines.set_routines(seeded, cx)
    });
    until_drawn(cx, "routine-seeded-19");
    let top = |cx: &mut VisualTestContext| {
        drawn(cx, "settings-close");
        cx.debug_bounds("new-routine")
            .expect("New routine")
            .origin
            .y
    };
    let close = cx.debug_bounds("settings-close").expect("the close button");
    let over_page = gpui::point(
        close.origin.x - gpui::px(400.),
        close.origin.y + gpui::px(300.),
    );
    let resting = top(cx);
    let mut shown = resting;
    for _ in 0..10 {
        wheel_down(cx, over_page);
        let now = top(cx);
        if now == shown {
            break;
        }
        shown = now;
    }
    assert_eq!(
        shown, resting,
        "New routine stays fixed while its list scrolls"
    );
    click(cx, "new-routine");
    assert!(drawn(cx, "routine-name-field"), "New routine is reachable");
}

#[gpui::test]
fn a_new_routine_follows_an_engine_change_while_settings_stays_open(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::{
        AppId,
        sessions::{RuntimeMode, SessionConfigureParams, SessionsConfigure},
    };
    let (host, cx, _held) = settings_on(cx, Page::Routines);
    until_drawn(cx, "new-routine");
    let routines = host.read_with(cx, |host, cx| {
        let screen = host.screen.as_ref().expect("Settings").read(cx);
        screen.settings.read(cx).pages[&Page::Routines]
            .clone()
            .downcast::<Routines>()
            .expect("Routines")
    });
    let agent = routines.read_with(cx, |routines, _| {
        routines.agent.clone().expect("the home agent")
    });
    let configured = std::rc::Rc::new(std::cell::Cell::new(false));
    let received = configured.clone();
    host.update(cx, |host, cx| {
        let (machines, machine) = host.connection(cx).expect("the settings connection");
        let request = machines.read(cx).request::<SessionsConfigure>(
            &machine,
            SessionConfigureParams {
                session_id: agent.home_session_id.clone(),
                model: "claude:sonnet".into(),
                model_settings: std::collections::BTreeMap::from([(
                    "effort".into(),
                    "high".into(),
                )]),
                runtime_mode: RuntimeMode::Supervised,
                harness: Some(agent.harness),
                app: Some(AppId::new("minibot")),
            },
            cx,
        );
        cx.spawn(async move |_, _| {
            request.await.expect("the mock accepts the engine change");
            received.set(true);
        })
        .detach();
    });
    let started = Instant::now();
    while !routines.read_with(cx, |routines, _| {
        routines
            .agent
            .as_ref()
            .is_some_and(|agent| agent.model == "claude:sonnet")
    }) {
        assert!(
            started.elapsed() < WAIT,
            "Routines must follow the home's changed engine, not its first snapshot; configure completed: {}",
            configured.get()
        );
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = calls.clone();
    cx.update(|_, cx| {
        cx.subscribe(
            &routines,
            move |_, call: &minibot_native::routines::RoutineCall, _| {
                if let minibot_native::routines::RoutineCall::Upsert { automation, .. } = call {
                    seen.borrow_mut().push(automation.clone());
                }
            },
        )
        .detach();
    });
    click(cx, "new-routine");
    click(cx, "routine-name-field");
    cx.simulate_input("Current engine routine");
    click(cx, "routine-prompt-field");
    cx.simulate_input("Summarize today");
    click(cx, "create-routine");
    let calls = calls.borrow();
    let saved = calls.last().expect("Create routine dispatches");
    assert_eq!(saved.model, "claude:sonnet");
    assert_eq!(
        saved.model_settings.get("effort").map(String::as_str),
        Some("high")
    );
    assert_eq!(
        saved.target_session_id.as_deref(),
        Some(agent.home_session_id.as_str())
    );
}

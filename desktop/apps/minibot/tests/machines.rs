mod account_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use jiff::tz::TimeZone;
use minibot_native::machines::{LocalService, MachineCall, MachineTile, MachinesPage};
use minicode_app_client::rules::pairing_qr::PAIRING_CODE_LIFETIME_MS;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::auth::{DeviceView, PairingCreated};
use minicode_minibot_logic::rules::machines::{LocalServiceInfo, MachineControl};
use minicode_platform::date::SystemDateText;
use minicode_theme::MiniMode;
use serde_json::json;

const OPENED_AT: i64 = 1_800_000_000_000;

fn local() -> MachineTile {
    MachineTile {
        id: MachineId::local(),
        name: "Studio".into(),
        address: "This Mac".into(),
        local: true,
        connect_again: None,
        own: None,
    }
}

fn service(installed: bool, state: &str) -> LocalService {
    LocalService {
        info: Some(LocalServiceInfo {
            installed,
            state: state.into(),
            candidate: "same".into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn device(id: &str, name: &str, app: &str, created_at: i64) -> DeviceView {
    serde_json::from_value(json!({
        "deviceId": id, "name": name, "kind": "desktop", "app": app,
        "createdAt": created_at, "lastSeenAt": 0
    }))
    .expect("a synthetic device")
}

type Screen<'a> = (
    Entity<MachinesPage>,
    Rc<RefCell<Vec<MachineCall>>>,
    Rc<Cell<i64>>,
    &'a mut VisualTestContext,
);

fn screen(
    cx: &mut TestAppContext,
    devices: Vec<DeviceView>,
    local_service: LocalService,
) -> Screen<'_> {
    let tokens = minicode_theme::minibot_tokens(MiniMode::Night);
    cx.update(|cx| {
        cx.set_global(minicode_ui::FieldColors {
            placeholder: tokens.ink3,
            selection: tokens.accent,
            caret: tokens.ink,
        });
        cx.set_global(tokens);
    });
    let now = Rc::new(Cell::new(OPENED_AT));
    let clock = now.clone();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    let (page, cx) = cx.add_window_view(move |_, _| {
        MachinesPage::new(
            Rc::new(move || clock.get()),
            Box::new(SystemDateText::new(Some("en-US"))),
            TimeZone::UTC,
        )
    });
    cx.update(|_, cx| {
        cx.subscribe(&page, move |_, call: &MachineCall, _| {
            seen.borrow_mut().push(call.clone())
        })
        .detach();
        page.update(cx, |page, cx| {
            page.set_tiles(vec![local()], cx);
            page.update_panel(
                &MachineId::local(),
                |panel| {
                    panel.online = true;
                    panel.devices = Some(devices);
                },
                cx,
            );
            page.set_local(local_service, cx);
        });
    });
    cx.run_until_parked();
    (page, calls, now, cx)
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    cx.run_until_parked();
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn controls(
    page: &Entity<MachinesPage>,
    cx: &mut VisualTestContext,
) -> Vec<(MachineControl, &'static str)> {
    cx.update(|_, cx| page.read(cx).controls(&local()))
}

#[gpui::test]
fn a_stopped_local_service_shows_start_and_an_absent_one_install_and_start(
    cx: &mut TestAppContext,
) {
    let (page, calls, _, cx) = screen(cx, Vec::new(), service(true, "stopped"));
    assert_eq!(controls(&page, cx), vec![(MachineControl::Start, "Start")]);
    click(cx, "machine-start");
    assert_eq!(
        calls.borrow().as_slice(),
        [MachineCall::Local {
            control: MachineControl::Start,
            force: false
        }],
        "Start asks nothing before starting"
    );
    assert!(
        cx.debug_bounds("machine-off").is_some(),
        "a stopped service shows no monitor"
    );
    cx.update(|_, cx| page.update(cx, |page, cx| page.set_local(service(false, "stopped"), cx)));
    cx.run_until_parked();
    assert_eq!(
        controls(&page, cx),
        vec![(MachineControl::Start, "Install and Start")]
    );
    assert!(cx.debug_bounds("machine-start").is_some());
    assert!(cx.debug_bounds("machine-stop").is_none());
}

#[gpui::test]
fn a_device_another_app_paired_groups_under_its_machine(cx: &mut TestAppContext) {
    let devices = vec![
        device("phone-1", "Pocket", "minibot", 1),
        device("laptop-1", "Work laptop", "minicode", 2),
    ];
    let (_, _, _, cx) = screen(cx, devices, service(true, "running"));
    let bar = cx
        .debug_bounds("pair-device")
        .expect("the machine's devices bar is drawn");
    let other = cx
        .debug_bounds("device-group-minicode")
        .expect("Minicode's devices have their own group");
    let row = cx
        .debug_bounds("device-laptop-1")
        .expect("the other app's device is listed");
    assert!(cx.debug_bounds("device-group-minibot").is_some());
    assert!(
        other.top() > bar.top(),
        "the group sits under the machine's bar"
    );
    assert!(
        row.top() > other.top(),
        "the device sits in its app's group"
    );
}

#[gpui::test]
fn the_pair_dialog_counts_five_local_minutes_despite_a_skewed_remote_clock(
    cx: &mut TestAppContext,
) {
    let (page, _, now, cx) = screen(cx, Vec::new(), service(true, "running"));
    click(cx, "pair-device");
    click(cx, "show-code");
    let minted = OPENED_AT - 900_000;
    let code = PairingCreated {
        code: "ABCD".into(),
        expires_at: minted + PAIRING_CODE_LIFETIME_MS,
        link: "https://studio.example/pair#code=ABCD".into(),
        qr: None,
    };
    cx.update(|_, cx| page.update(cx, |page, cx| page.pairing_created(Ok(code), cx)));
    cx.run_until_parked();
    let left = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| page.read(cx).pair_countdown(cx))
            .expect("a code is shown")
    };
    assert_eq!(
        left(cx).left_ms,
        300_000,
        "a remote clock cannot shorten the local countdown"
    );
    now.set(OPENED_AT + 299_000);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(299_000));
    cx.update(|_, cx| page.update(cx, |_, cx| cx.notify()));
    cx.run_until_parked();
    assert!(!left(cx).expired);
    assert!(cx.debug_bounds("pair-expires").is_some());
    now.set(OPENED_AT + 300_000);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(1_000));
    cx.update(|_, cx| page.update(cx, |_, cx| cx.notify()));
    cx.run_until_parked();
    assert!(
        left(cx).expired,
        "the code expires five local minutes after arrival"
    );
    assert!(cx.debug_bounds("pair-expires").is_none());
    assert!(cx.debug_bounds("new-code").is_some());
}

#[gpui::test]
fn unpairing_this_app_keeps_unpair_words_in_the_confirmation(cx: &mut TestAppContext) {
    let (page, _, _, cx) = screen(
        cx,
        vec![device("this-app", "Mini desktop", "minibot", 1)],
        service(true, "running"),
    );
    page.update(cx, |page, cx| {
        let mut tile = local();
        tile.own = Some("this-app".into());
        page.set_tiles(vec![tile], cx);
    });
    click(cx, "revoke-device-this-app");
    cx.simulate_a11y_activation();
    cx.run_until_parked();
    let controls = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("the confirmation tree")
            .controls()
    });
    assert!(
        controls.iter().any(|control| control.name == "Unpair"),
        "the own-device confirmation must say Unpair: {controls:?}"
    );
}

#[gpui::test]
async fn start_on_this_mac_runs_the_shared_service_lifecycle(cx: &mut TestAppContext) {
    use gpui::AppContext;
    use minibot_native::machine_services::{MINIBOT_APP, MachineServices};
    use minicode_connection::fake_service::FakeService;
    use minicode_connection::local::{LocalAction, LocalController, LocalHost, LocalPolicy};
    use minicode_connection::machines::Machines;
    use minicode_connection::minicode_client::ClientOptions;
    use minicode_connection::minicode_peer_store::{DeviceKey, MemorySecrets, PeerStore};
    use minicode_connection::minicode_protocol::ClientKind;
    use minicode_connection::peers::{Peer, PeerIdentity, PeerPorts, Peers};
    use std::time::{Duration, Instant};

    cx.executor().allow_parking();
    let tokens = minicode_theme::minibot_tokens(MiniMode::Night);
    cx.update(|cx| {
        cx.set_global(minicode_ui::FieldColors {
            placeholder: tokens.ink3,
            selection: tokens.accent,
            caret: tokens.ink,
        });
        cx.set_global(tokens);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let root = tempfile::tempdir().expect("a temp root");
    let service = FakeService::default();
    let host = LocalHost::new(
        service.ports(root.path(), true, true),
        LocalPolicy::ProbeFirst,
        runtime.handle().clone(),
    );
    runtime
        .block_on(host.act(LocalAction::Stop))
        .expect("a stopped service to start from");
    let options = ClientOptions {
        device: None,
        version: None,
        stamp: None,
        id: "minibot-machines-test".into(),
        kind: ClientKind::Desktop,
        name: "Mini".into(),
        app: None,
        grant: None,
        features: Vec::new(),
        observer: None,
    };
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
    let handle = runtime.handle().clone();
    let watched = machines.clone();
    let local = cx.new(|cx| LocalController::new(host, watched, MachineId::local(), cx));
    let ports = PeerPorts {
        store: PeerStore::new(
            root.path().join("peers.json"),
            Box::new(MemorySecrets::default()),
        ),
        key: DeviceKey::new(root.path().join("device-key")),
        app: MINIBOT_APP,
    };
    let watched = machines.clone();
    let peers = cx.new(|cx| Peers::new(ports, watched, handle, cx));
    cx.update(|cx| {
        cx.set_global(MachineServices {
            local,
            peers,
            identity: PeerIdentity {
                name: "Mini".into(),
                icon: None,
                updated_at: 0,
            },
        })
    });
    let (page, cx) = cx.add_window_view(|_, cx| MachinesPage::connected(machines, cx));
    let wait = |cx: &mut VisualTestContext, want: Vec<(MachineControl, &'static str)>| {
        let started = Instant::now();
        loop {
            cx.run_until_parked();
            if controls(&page, cx) == want {
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "controls stayed {:?}",
                controls(&page, cx)
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait(cx, vec![(MachineControl::Start, "Start")]);
    click(cx, "machine-start");
    wait(
        cx,
        vec![
            (MachineControl::Restart, "Restart"),
            (MachineControl::Stop, "Stop"),
        ],
    );
    assert!(
        service
            .calls()
            .iter()
            .any(|call| call == "start --clear-stop")
    );
    cx.update(|_, cx| {
        let peers = cx.global::<MachineServices>().peers.clone();
        peers.update(cx, |peers, cx| {
            peers.rows = vec![Peer {
                device_id: "device-1".into(),
                environment_id: "env-studio".into(),
                name: "Studio".into(),
                base_url: "https://studio.example".into(),
                state: "disconnected".into(),
            }];
            cx.notify();
        });
    });
    cx.run_until_parked();
    let studio = cx
        .update(|_, cx| {
            page.read(cx)
                .tiles
                .iter()
                .find(|tile| tile.id.0 == "env-studio")
                .cloned()
        })
        .expect("a machine whose pairing ended stays listed");
    assert_eq!(studio.name, "Studio");
    assert_eq!(
        studio.connect_again.as_deref(),
        Some("https://studio.example/pair#code=")
    );
}

#[gpui::test]
fn a_disconnected_machine_stays_listed_and_offers_connect_again(cx: &mut TestAppContext) {
    let (page, _, _, cx) = screen(cx, Vec::new(), service(true, "running"));
    let studio = MachineTile {
        id: MachineId("env-studio".into()),
        name: "Studio".into(),
        address: "studio.example".into(),
        local: false,
        connect_again: Some("https://studio.example/pair#code=".into()),
        own: None,
    };
    cx.update(|_, cx| {
        page.update(cx, |page, cx| {
            page.set_tiles(vec![local(), studio.clone()], cx);
            page.selected = Some(studio.id.clone());
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("machine-row-env-studio").is_some());
    assert!(
        cx.update(|_, cx| page.read(cx).controls(&studio))
            .is_empty()
    );
    assert!(cx.debug_bounds("machine-disconnect").is_none());
    click(cx, "machine-connect-again");
    assert_eq!(
        cx.update(|_, cx| page.read(cx).pair_machine_form(cx)),
        Some((
            "Connect Studio again".into(),
            "https://studio.example/pair#code=".into()
        ))
    );
}

fn studio_with(
    page: &Entity<MachinesPage>,
    connection: minicode_connection::link::MachineStatus,
    cx: &mut VisualTestContext,
) {
    let studio = MachineTile {
        id: MachineId("env-studio".into()),
        name: "Studio".into(),
        address: "studio.example".into(),
        local: false,
        connect_again: None,
        own: None,
    };
    cx.update(|_, cx| {
        page.update(cx, |page, cx| {
            page.set_tiles(vec![local(), studio.clone()], cx);
            page.selected = Some(studio.id.clone());
            page.update_panel(
                &studio.id,
                |panel| {
                    panel.connection = Some(connection);
                },
                cx,
            );
        })
    });
    cx.run_until_parked();
}

#[gpui::test]
fn retry_leaves_while_a_machine_reconnects_and_disconnect_asks_before_it_goes(
    cx: &mut TestAppContext,
) {
    use minicode_connection::link::MachineStatus;
    let (page, calls, _, cx) = screen(cx, Vec::new(), service(true, "running"));
    let failed = MachineStatus::Failed {
        reason: "connection_failed".into(),
        message: "Studio refused the connection".into(),
    };
    studio_with(&page, failed, cx);
    assert!(
        cx.debug_bounds("machine-retry").is_some(),
        "a failed machine offers Retry"
    );
    studio_with(&page, MachineStatus::Connecting, cx);
    assert!(
        cx.debug_bounds("machine-retry").is_none(),
        "Retry leaves while it reconnects"
    );

    click(cx, "machine-disconnect");
    assert!(
        cx.debug_bounds("confirm-machine").is_some(),
        "Disconnect asks first"
    );
    click(cx, "cancel-confirm");
    assert!(cx.debug_bounds("confirm-machine").is_none());
    assert!(
        calls.borrow().is_empty(),
        "asking and Cancel disconnect nothing"
    );
    click(cx, "machine-disconnect");
    click(cx, "confirm-machine");
    let sent = calls.borrow().clone();
    assert!(
        matches!(sent.as_slice(), [MachineCall::Disconnect(id)] if id.0 == "env-studio"),
        "{sent:?}"
    );
}

#[gpui::test]
fn control_audit_machine_rows_add_and_identity_edit_open_their_own_targets(
    cx: &mut TestAppContext,
) {
    let (page, _, _, cx) = screen(cx, Vec::new(), service(true, "running"));
    let boreal = MachineTile {
        id: MachineId("boreal".into()),
        name: "Boreal".into(),
        address: "boreal.test".into(),
        local: false,
        connect_again: None,
        own: None,
    };
    page.update(cx, |page, cx| {
        page.set_tiles(vec![local(), boreal.clone()], cx);
        page.update_panel(&boreal.id, |panel| panel.online = true, cx);
    });
    click(cx, "machine-row-boreal");
    assert_eq!(
        page.read_with(cx, |page, _| page.selected.clone()),
        Some(boreal.id)
    );
    click(cx, "edit-machine");
    assert!(
        cx.debug_bounds("save-identity").is_some(),
        "the selected machine's identity editor opens"
    );
    click(cx, "cancel-identity");
    assert!(cx.debug_bounds("save-identity").is_none());
    click(cx, "machine-row-local");
    assert_eq!(
        page.read_with(cx, |page, _| page.selected.clone()),
        Some(MachineId::local())
    );
    click(cx, "add-machine");
    assert!(page.read_with(cx, |page, cx| page.pair_machine_form(cx).is_some()));
    click(cx, "cancel-pair-machine");
    assert!(page.read_with(cx, |page, cx| page.pair_machine_form(cx).is_none()));
}

fn type_and_return(cx: &mut VisualTestContext, field: &'static str, text: &str) {
    cx.update(|window, cx| {
        window.activate_window();
        minicode_ui::field::bind_keys(cx);
    });
    if !field.is_empty() {
        click(cx, field);
    }
    cx.simulate_input(text);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
}

#[gpui::test]
fn return_in_the_pairing_link_pairs(cx: &mut TestAppContext) {
    let (_, calls, _, cx) = screen(cx, Vec::new(), service(true, "running"));
    click(cx, "add-machine");
    type_and_return(
        cx,
        "pair-link-field",
        "https://studio.example/pair#code=ABCD",
    );
    assert!(
        calls
            .borrow()
            .iter()
            .any(|call| matches!(call, MachineCall::Pair(link) if link.contains("code=ABCD"))),
        "Return submits the link as Pair does"
    );
}

#[gpui::test]
fn return_in_a_custom_address_creates_the_code(cx: &mut TestAppContext) {
    let (page, _, _, cx) = screen(cx, Vec::new(), service(true, "running"));
    click(cx, "pair-device");
    click(cx, "pair-via-custom");
    assert_eq!(
        page.read_with(cx, |page, _| page.pair_device_busy()),
        Some(false)
    );
    type_and_return(cx, "", "https://mini.example.dev");
    assert_eq!(
        page.read_with(cx, |page, _| page.pair_device_busy()),
        Some(true),
        "the focused address field's Return asks for the code"
    );
}

#[gpui::test]
fn return_saves_this_apps_name_and_arrows_pick_its_icon(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().expect("an isolated data root");
    cx.update(|cx| cx.set_global(minibot_native::this_app::ThisApp::load(root.path())));
    let (_, _, _, cx) = screen(cx, Vec::new(), service(true, "running"));
    cx.simulate_a11y_activation();
    click(cx, "edit-app");
    cx.update(|window, cx| {
        window.activate_window();
        minicode_ui::field::bind_keys(cx);
    });
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("Desk");
    cx.update(|window, cx| window.focus_next(cx));
    cx.run_until_parked();
    let focused = |cx: &mut VisualTestContext| {
        cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("tree")
                .focused()
                .map(|control| control.name)
        })
    };
    assert_eq!(
        focused(cx).as_deref(),
        Some("Laptop"),
        "Tab reaches the icons"
    );
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    assert_eq!(
        focused(cx).as_deref(),
        Some("Computer"),
        "Right moves focus and the choice to the next icon"
    );
    click(cx, "identity-name-field");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("save-identity").is_none(),
        "Return saved and closed"
    );
    let saved = cx.update(|_, cx| {
        cx.global::<minibot_native::this_app::ThisApp>()
            .identity()
            .clone()
    });
    assert_eq!(saved.name, "Desk");
    assert_eq!(saved.icon.as_deref(), Some("computer"));
}

fn backend_fixture(state: &str, extra: serde_json::Value) -> LocalService {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../backend/server/tests/fixtures/service-status")
        .join(format!("{state}.json"));
    let mut status: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("a backend status fixture"))
            .expect("fixture JSON");
    for (key, value) in extra.as_object().expect("an object") {
        status[key] = value.clone();
    }
    let status: minicode_connection::minicode_desktop_service::ServiceStatus =
        serde_json::from_value(status).expect("a service status");
    LocalService {
        info: Some(minibot_native::machines::service_info(&status)),
        damaged: status.damage.is_some(),
        ..Default::default()
    }
}

#[gpui::test]
fn every_service_state_offers_its_controls_by_id(cx: &mut TestAppContext) {
    let newer = json!({
        "build": { "buildId": "bundled", "version": "0.3.0", "protocol": 6 },
        "order": "newer", "protocolDiffers": false
    });
    let (page, _, _, cx) = screen(cx, Vec::new(), LocalService::default());
    let ids = [
        "machine-update",
        "machine-start",
        "machine-restart",
        "machine-stop",
        "machine-refresh",
    ];
    for (state, extra, want, start) in [
        (
            "not_installed",
            json!({}),
            vec!["machine-start"],
            Some("Install and Start"),
        ),
        (
            "not_installed",
            json!({ "damage": "current/version.json names a build with no runtime folder" }),
            vec!["machine-start"],
            Some("Repair and Start"),
        ),
        ("stopped", json!({}), vec!["machine-start"], Some("Start")),
        (
            "stopped",
            json!({ "candidate": newer }),
            vec!["machine-update", "machine-start"],
            Some("Start"),
        ),
        ("starting", json!({}), vec![], None),
        (
            "starting",
            json!({ "overdue": true }),
            vec!["machine-restart"],
            None,
        ),
        (
            "failed",
            json!({}),
            vec!["machine-start", "machine-refresh"],
            Some("Start"),
        ),
        (
            "running",
            json!({}),
            vec!["machine-restart", "machine-stop"],
            None,
        ),
        (
            "running",
            json!({ "candidate": newer, "runningWork": 2 }),
            vec!["machine-update", "machine-restart", "machine-stop"],
            None,
        ),
        (
            "running",
            json!({
                "installed": false,
                "damage": "current/version.json names a build with no runtime folder",
                "candidate": {
                    "build": { "buildId": "bundled", "version": "0.3.0", "protocol": 6 },
                    "order": "same", "protocolDiffers": false
                }
            }),
            vec!["machine-restart", "machine-stop"],
            None,
        ),
    ] {
        let local = backend_fixture(state, extra.clone());
        cx.update(|_, cx| page.update(cx, |page, cx| page.set_local(local, cx)));
        cx.run_until_parked();
        let drawn: Vec<&str> = ids
            .into_iter()
            .filter(|id| cx.debug_bounds(id).is_some())
            .collect();
        assert_eq!(drawn, want, "{state} {extra}");
        let label = controls(&page, cx)
            .into_iter()
            .find(|(control, _)| *control == MachineControl::Start)
            .map(|(_, label)| label);
        assert_eq!(label, start, "{state} {extra}");
    }
}

fn local_connections<T>(
    page: &Entity<MachinesPage>,
    cx: &gpui::App,
    read: impl Fn(&minibot_native::machines::LocalConnections) -> T,
) -> T {
    read(&page.read(cx).panels[&MachineId::local()].local_connections)
}

#[gpui::test]
fn local_connections_start_off_and_change_only_once_this_mac_confirms(cx: &mut TestAppContext) {
    use account_support::{click, machine, themed, until};
    themed(cx);
    let fixture = machine(cx);
    let machines = fixture.machines.clone();
    let (page, cx) = cx.add_window_view(|_, cx| MachinesPage::connected(machines, cx));
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(2400.)));
    until(cx, "this Mac's settings arrive", |cx| {
        page.read(cx).panels[&MachineId::local()]
            .description
            .is_some()
            && local_connections(&page, cx, |state| state.loaded())
    });
    assert!(!cx.read(|cx| local_connections(&page, cx, |state| state.allowed())));

    let faults = fixture.faults();
    faults.send(json!({"action": "hold", "method": "settings.set"}));
    click(cx, "local-connections");
    until(cx, "the permission is sent", |_| {
        !fixture.calls("settings.set").is_empty()
    });
    assert!(
        cx.read(|cx| local_connections(&page, cx, |state| state.saving() && !state.allowed())),
        "an unanswered write is not shown as saved"
    );
    click(cx, "local-connections");
    faults.send(json!({"action": "release", "method": "settings.set"}));
    until(cx, "the permission is saved", |cx| {
        local_connections(&page, cx, |state| !state.saving() && state.allowed())
    });
    let sent = fixture.calls("settings.set");
    assert_eq!(sent.len(), 1, "a second press while saving sends nothing");
    assert_eq!(sent[0]["params"]["key"], "connections.allowLocal");
    assert_eq!(sent[0]["params"]["value"], true);

    faults.send(json!({
        "action": "fail", "method": "settings.set", "times": 1,
        "error": {"code": "forbidden", "message": "Synthetic refusal", "retryable": false, "uncertain": false},
    }));
    click(cx, "local-connections");
    until(cx, "the refusal arrives", |cx| {
        local_connections(&page, cx, |state| state.error().is_some())
    });
    assert!(
        cx.read(|cx| local_connections(&page, cx, |state| state.allowed())),
        "a refused turn-off must not look off"
    );
    cx.update(|_, cx| {
        page.update(cx, |page, cx| {
            page.update_panel(&MachineId::local(), |panel| panel.record_stats(None), cx)
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("local-connections-error").is_some());
    click(cx, "local-connections");
    until(cx, "the retry turns it off", |cx| {
        local_connections(&page, cx, |state| {
            !state.allowed() && state.error().is_none()
        })
    });
}

#[gpui::test]
fn local_connections_show_only_for_this_mac(cx: &mut TestAppContext) {
    let (page, _, _, cx) = screen(cx, Vec::new(), service(true, "running"));
    let description = |platform: &str| {
        serde_json::from_value(json!({
            "environmentId": "synthetic", "bootId": "synthetic", "build": "synthetic",
            "namespace": "dev", "platform": platform, "arch": "aarch64", "capabilities": [],
            "homeDir": "/synthetic/home", "defaultCwd": "/synthetic", "hostName": "synthetic",
            "harnesses": []
        }))
        .expect("a synthetic description")
    };
    let mut shown = |local: bool, platform: &str| {
        cx.update(|_, cx| {
            page.update(cx, |page, cx| {
                page.set_tiles(
                    vec![MachineTile {
                        local,
                        ..self::local()
                    }],
                    cx,
                );
                page.update_panel(
                    &MachineId::local(),
                    |panel| panel.description = Some(description(platform)),
                    cx,
                );
            })
        });
        cx.run_until_parked();
        cx.debug_bounds("local-connections").is_some()
    };
    assert!(shown(true, "darwin"));
    assert!(!shown(true, "linux"));
    assert!(!shown(false, "darwin"));
}

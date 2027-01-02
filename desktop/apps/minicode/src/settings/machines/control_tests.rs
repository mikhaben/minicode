use super::*;
use crate::settings::flow_tests::Fixture;
use crate::settings::view::control_tests::{click, press_debug};
use gpui::{TestAppContext, px, size};

#[gpui::test]
fn connections_visible_nodes_actions_and_add_rows_open_their_real_targets(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut page = MachinesPage::new(fixture.machine.clone(), cx);
        page.capture_topology(cx);
        page
    });
    cx.simulate_resize(size(px(1240.), px(1600.)));
    cx.simulate_a11y_activation();
    for (id, selected) in [
        (
            "connection-device-d1",
            topology::Selected::Device("d1".into()),
        ),
        (
            "connection-device-d2",
            topology::Selected::Device("d2".into()),
        ),
        (
            "connection-device-d3",
            topology::Selected::Device("d3".into()),
        ),
        (
            "connection-ssh-relay",
            topology::Selected::Ssh("relay".into()),
        ),
        ("connection-peer-m1", topology::Selected::Peer("m1".into())),
        (
            "connection-ssh-workshop",
            topology::Selected::Ssh("workshop".into()),
        ),
        ("connection-ssh-pi", topology::Selected::Ssh("pi".into())),
        ("connection-hub", topology::Selected::Hub),
    ] {
        press_debug(cx, id);
        assert_eq!(
            page.read_with(cx, |page, _| page.selected.clone()),
            selected
        );
    }
    for (label, action) in [
        ("Restart", LocalAction::Restart),
        ("Stop", LocalAction::Stop),
    ] {
        click(cx, label);
        assert!(page.read_with(
            cx,
            |page, _| matches!(&page.confirm, Some(Removal::Service(found)) if *found == action)
        ));
        click(cx, "Cancel");
        assert!(page.read_with(cx, |page, _| page.confirm.is_none()));
    }
    click(cx, "Edit machine");
    assert!(page.read_with(cx, |page, _| page.editing_machine));
    click(cx, "Close");
    assert!(!page.read_with(cx, |page, _| page.editing_machine));
    click(cx, "Automatic");
    crate::settings::flow_tests::until(cx, "remote update mode saved and applied", |app| {
        let page = page.read(app);
        !fixture.calls("settings.set").is_empty()
            && !page.busy
            && page.machine_settings.values().daemon.machines_update_mode
                == minicode_connection::minicode_protocol::settings::MachineUpdateMode::Auto
    });
    let updates = fixture.calls("settings.set").len();
    click(cx, "Manual");
    crate::settings::flow_tests::until(cx, "manual update mode saved", |_| {
        fixture.calls("settings.set").len() > updates
    });
    let paired = std::rc::Rc::new(std::cell::Cell::new(false));
    let observed = paired.clone();
    let _event =
        cx.update(|_, cx| cx.subscribe(&page, move |_, _: &PairRequested, _| observed.set(true)));
    click(cx, "Pair a device");
    assert!(paired.get());
    click(cx, "Add a machine");
    assert_eq!(
        page.read_with(cx, |page, _| page.adding.clone()),
        Some(topology::AddStep::Ssh)
    );
}

#[gpui::test]
fn a_paired_device_shows_its_app_and_its_pencil_opens_edit(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut page = MachinesPage::new(fixture.machine.clone(), cx);
        page.capture_topology(cx);
        page.selected = topology::Selected::Device("d1".into());
        page
    });
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("device-app-badge").is_some());
    click(cx, "Edit device");
    assert_eq!(
        page.read_with(cx, |page, _| page.editing_device.clone())
            .as_deref(),
        Some("d1")
    );
}

#[gpui::test]
fn a_peer_retry_click_redials_its_link_and_history_is_visible(cx: &mut TestAppContext) {
    use minicode_connection::link::{
        ConnectInfoSource, HeldRetries, InfoError, InfoFuture, MachineStatus,
    };
    use minicode_connection::machines::MachineId;
    use minicode_connection::minicode_peer_store::DisconnectCause;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct Unreachable(Arc<AtomicUsize>);
    impl ConnectInfoSource for Unreachable {
        fn connect_info(&self) -> InfoFuture {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(InfoError::Unavailable("synthetic peer unavailable".into())) })
        }
    }
    let fixture = Fixture::new(cx);
    let (services, store) = fixture.services(cx);
    let summary = serde_json::from_value(serde_json::json!({ "deviceId":"peer-device", "environmentId":"synthetic-peer", "name":"Peer fixture", "baseUrl":"https://synthetic.invalid", "state":"paired", "history":[] })).expect("peer summary");
    store
        .paired(summary, "synthetic-token".into(), 1)
        .expect("synthetic pairing");
    store
        .disconnect("peer-device", DisconnectCause::This, 2)
        .expect("synthetic disconnect");
    services.peers.update(cx, |peers, cx| peers.refresh(cx));
    let id = MachineId("synthetic-peer".into());
    crate::settings::flow_tests::until(cx, "history loaded", |cx| {
        !services.peers.read(cx).history(&id).is_empty()
    });
    services.peers.update(cx, |peers, cx| {
        peers.rows[0].state = "paired".into();
        cx.notify();
    });
    let dials = Arc::new(AtomicUsize::new(0));
    services.machines.update(cx, |machines, cx| {
        machines.time_retries(Arc::new(HeldRetries::default()));
        machines.connect(id.clone(), Arc::new(Unreachable(dials.clone())), cx);
    });
    crate::settings::flow_tests::until(cx, "retry scheduled", |cx| {
        matches!(
            services.machines.read(cx).status(&id),
            Some(MachineStatus::Reconnecting { .. })
        )
    });
    let faults = fixture.faults();
    for topic in ["machines", "auth.devices"] {
        faults.send(serde_json::json!({ "action": "hold", "topic": topic }));
    }
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut page = MachinesPage::new(fixture.machine.clone(), cx);
        page.select_node(topology::Selected::Peer("synthetic-peer".into()), cx);
        page
    });
    cx.simulate_a11y_activation();
    assert_eq!(page.read_with(cx, |page, _| page.detail.id.clone()), id);
    assert_eq!(dials.load(Ordering::SeqCst), 1);
    assert!(page.read_with(cx, |page, _| page.machines.is_empty()
        && page.devices.is_empty()));
    for topic in ["machines", "auth.devices"] {
        faults.send(serde_json::json!({ "action": "release", "topic": topic }));
    }
    crate::settings::flow_tests::until(cx, "topology snapshots loaded", |cx| {
        !page.read(cx).machines.is_empty() && !page.read(cx).devices.is_empty()
    });
    click(cx, "Retry");
    crate::settings::flow_tests::until(cx, "clicked retry redials", |_| {
        dials.load(Ordering::SeqCst) == 2
    });
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.debug_bounds("connection-history").is_some(),
        "stored paired-machine history is drawn"
    );
    assert!(cx.debug_bounds("paired-machines-problem").is_none());
    services.peers.update(cx, |peers, cx| {
        peers.problems = vec!["Synthetic peer: refused".into()];
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("paired-machines-problem").is_some());
    services.peers.update(cx, |peers, cx| {
        peers.rows[0].state = "disconnected".into();
        cx.notify();
    });
    click(cx, "Connect");
    page.read_with(cx, |page, cx| {
        assert_eq!(page.adding, Some(topology::AddStep::Ssh));
        assert_eq!(page.target.read(cx).text(), "synthetic.invalid");
        assert_eq!(page.name.read(cx).text(), "Peer fixture");
    });
}

fn synthetic_ssh(connection: &str, problem: Option<&str>) -> Machine {
    serde_json::from_value(serde_json::json!({
        "id": "synthetic-ssh",
        "name": "Synthetic box",
        "ssh": { "target": "me@synthetic" },
        "environmentId": "env-synthetic",
        "target": "linux-x64",
        "createdAt": 1,
        "connection": connection,
        "problem": problem.map(|kind| serde_json::json!({ "kind": kind, "message": "Host key changed" })),
    }))
    .expect("a synthetic SSH machine")
}

fn mount_ssh(
    cx: &mut TestAppContext,
    machine: Machine,
) -> (Fixture, Entity<MachinesPage>, &mut gpui::VisualTestContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        MachinesPage::new(fixture.machine.clone(), cx)
    });
    cx.simulate_resize(size(px(1240.), px(1600.)));
    cx.simulate_a11y_activation();
    crate::settings::flow_tests::until(cx, "the machines feed answers", |app| {
        !page.read(app).machines.is_empty() && page.read(app).description.is_some()
    });
    page.update(cx, |page, cx| {
        page.machines = vec![machine.clone()];
        page.selected = topology::Selected::Ssh(machine.id.clone());
        cx.notify();
    });
    (fixture, page, cx)
}

#[gpui::test]
fn a_refused_ssh_login_offers_reconnect_which_follows_the_reconnect_job(cx: &mut TestAppContext) {
    let (fixture, page, cx) = mount_ssh(cx, synthetic_ssh("offline", Some("host_key_refused")));
    click(cx, "Reconnect");
    crate::settings::flow_tests::until(cx, "machines.reconnect is sent", |_| {
        !fixture.calls("machines.reconnect").is_empty()
    });
    assert!(
        fixture
            .calls("machines.reconnect")
            .iter()
            .all(|call| call["params"]["id"] == "synthetic-ssh")
    );
    assert!(fixture.calls("machines.connect").is_empty());
    assert!(page.read_with(cx, |page, _| page.adding.is_none()));
}

#[gpui::test]
fn connect_on_a_disconnected_ssh_machine_connects_it_without_a_setup_dialog(
    cx: &mut TestAppContext,
) {
    let (fixture, page, cx) = mount_ssh(cx, synthetic_ssh("disconnected", None));
    click(cx, "Connect");
    crate::settings::flow_tests::until(cx, "machines.connect is sent", |_| {
        !fixture.calls("machines.connect").is_empty()
    });
    assert_eq!(
        fixture.calls("machines.connect")[0]["params"]["id"],
        "synthetic-ssh"
    );
    assert!(fixture.calls("machines.reconnect").is_empty());
    assert!(page.read_with(cx, |page, _| page.adding.is_none()));
}

#[gpui::test]
fn cancel_closes_the_add_form_and_enter_saves_the_machine_identity(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(minicode_ui::field::bind_keys);
    let (fixture, page, cx) = mount_ssh(cx, synthetic_ssh("connected", None));
    page.update(cx, |page, cx| {
        page.adding = Some(topology::AddStep::Ssh);
        cx.notify();
    });
    click(cx, "Cancel");
    assert!(page.read_with(cx, |page, _| page.adding.is_none()));
    page.update_in(cx, |page, window, cx| {
        page.editing_machine = true;
        page.identity
            .update(cx, |field, cx| field.set_text("Synthetic rename", cx));
        window.focus(&page.identity.focus_handle(cx), cx);
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    crate::settings::flow_tests::until(cx, "Enter saves the machine identity", |_| {
        !fixture.calls("backend.identity.set").is_empty()
    });
    assert_eq!(
        fixture.calls("backend.identity.set")[0]["params"]["name"],
        "Synthetic rename"
    );
}

#[gpui::test]
fn an_ssh_machine_with_the_reserved_environment_shows_why_and_is_never_bridged(
    cx: &mut TestAppContext,
) {
    let mut namesake = synthetic_ssh("connected", None);
    namesake.environment_id = "local".into();
    let (fixture, page, cx) = mount_ssh(cx, namesake.clone());
    page.update(cx, |page, cx| {
        page.set_machines(vec![namesake]);
        page.select_node(topology::Selected::Ssh("synthetic-ssh".into()), cx);
    });
    minicode_launch::testing::render_frame(cx);
    page.read_with(cx, |page, cx| {
        let problem = page.machines[0].problem.as_ref().expect("a problem");
        assert!(problem.message.contains("environment ID \"local\""));
        assert_eq!(page.detail.id.0, "settings-ssh:synthetic-ssh");
        assert!(page.description.is_none());
        let machines = fixture.machine.machines.read(cx);
        assert!(!machines.knows(&page.detail.id));
    });
    assert!(cx.debug_bounds("machine-problem").is_some());
}

#[gpui::test]
fn accept_agents_defaults_off_and_updates_remote_agent_settings(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        MachinesPage::new(fixture.machine.clone(), cx)
    });
    cx.simulate_resize(size(px(1240.), px(1600.)));
    cx.simulate_a11y_activation();
    crate::settings::flow_tests::until(cx, "jobs and remote agent status arrive", |app| {
        let page = page.read(app);
        page.jobs_state.is_some() && page.remote_agents_status.is_some()
    });
    assert!(
        !page.read_with(cx, |page, _| {
            page.remote_agents_status
                .as_ref()
                .is_some_and(|status| status.accept_remote)
        }),
        "Accept agents must default to false"
    );
    click(cx, "Accept agents");
    crate::settings::flow_tests::until(cx, "agents.acceptRemote saved", |app| {
        !page.read(app).busy
            && fixture.calls("settings.set").iter().any(|call| {
                call["params"]["key"] == "agents.acceptRemote" && call["params"]["value"] == true
            })
    });
    page.update(cx, |page, cx| page.set_agent_limit(3, cx));
    crate::settings::flow_tests::until(cx, "agents.remoteLimit saved", |_| {
        fixture.calls("settings.set").iter().any(|call| {
            call["params"]["key"] == "agents.remoteLimit" && call["params"]["value"] == 3
        })
    });
}

fn allows_local(page: &Entity<MachinesPage>, app: &gpui::App) -> bool {
    page.read(app)
        .machine_settings
        .confirmed
        .daemon
        .connections_allow_local
}

#[gpui::test]
fn local_connections_start_off_and_change_only_once_this_mac_confirms(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        MachinesPage::new(fixture.machine.clone(), cx)
    });
    cx.simulate_resize(size(px(1240.), px(1600.)));
    cx.simulate_a11y_activation();
    crate::settings::flow_tests::until(cx, "this Mac's settings arrive", |app| {
        let page = page.read(app);
        page.settings_loaded && page.status.is_some() && page.description.is_some()
    });
    assert!(!cx.read(|app| allows_local(&page, app)));

    let faults = fixture.faults();
    faults.send(serde_json::json!({ "action": "hold", "method": "settings.set" }));
    click(cx, "Allow local connections");
    crate::settings::flow_tests::until(cx, "the permission is sent", |_| {
        !fixture.calls("settings.set").is_empty()
    });
    assert!(
        !cx.read(|app| allows_local(&page, app)),
        "an unanswered write is not shown as saved"
    );
    minicode_launch::testing::render_frame(cx);
    let switch = cx
        .debug_bounds("machine-local-connections")
        .expect("the saving switch stays drawn");
    cx.simulate_click(switch.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    faults.send(serde_json::json!({ "action": "release", "method": "settings.set" }));
    crate::settings::flow_tests::until(cx, "the permission is saved", |app| {
        !page.read(app).busy && allows_local(&page, app)
    });
    let sent = fixture.calls("settings.set");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["key"], "connections.allowLocal");
    assert_eq!(sent[0]["params"]["value"], true);
    assert!(sent[0].get("env").is_none_or(|env| env.is_null()));

    faults.send(serde_json::json!({
        "action": "fail", "method": "settings.set", "times": 1,
        "error": crate::support::mock_fault::wire_error("forbidden", "Synthetic refusal"),
    }));
    click(cx, "Allow local connections");
    crate::settings::flow_tests::until(cx, "the refusal is shown", |app| {
        !page.read(app).busy && page.read(app).error.is_some()
    });
    assert!(
        cx.read(|app| allows_local(&page, app)),
        "a refused turn-off must not look off"
    );
    click(cx, "Allow local connections");
    crate::settings::flow_tests::until(cx, "the retry turns it off", |app| {
        !page.read(app).busy && !allows_local(&page, app) && page.read(app).error.is_none()
    });
}

#[gpui::test]
fn local_connections_show_only_for_this_mac(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut page = MachinesPage::new(fixture.machine.clone(), cx);
        page.capture_topology(cx);
        page
    });
    cx.simulate_resize(size(px(1240.), px(1600.)));
    let shown = |cx: &mut gpui::VisualTestContext, selected, platform| {
        page.update(cx, |page, cx| {
            page.selected = selected;
            page.description
                .as_mut()
                .expect("a captured description")
                .platform = platform;
            cx.notify();
        });
        minicode_launch::testing::render_frame(cx);
        cx.debug_bounds("machine-local-connections").is_some()
    };
    use minicode_connection::minicode_protocol::backend::Platform;
    use topology::Selected;
    assert!(shown(cx, Selected::Hub, Platform::Darwin));
    assert!(!shown(cx, Selected::Hub, Platform::Linux));
    assert!(!shown(cx, Selected::Ssh("relay".into()), Platform::Darwin));
    assert!(!shown(cx, Selected::Peer("m1".into()), Platform::Darwin));
}

#[gpui::test]
fn stopping_a_job_while_local_connections_save_keeps_both_results(cx: &mut TestAppContext) {
    use crate::settings::view::control_tests::press;
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        MachinesPage::new(fixture.machine.clone(), cx)
    });
    cx.simulate_resize(size(px(1240.), px(2000.)));
    cx.simulate_a11y_activation();
    crate::settings::flow_tests::until(cx, "this Mac's settings and jobs arrive", |app| {
        let page = page.read(app);
        page.settings_loaded
            && page.status.is_some()
            && page.description.is_some()
            && page.jobs_state.is_some()
    });
    let faults = fixture.faults();
    faults.send(serde_json::json!({ "action": "hold", "method": "settings.set" }));
    click(cx, "Allow local connections");
    crate::settings::flow_tests::until(cx, "the permission is sent", |_| {
        !fixture.calls("settings.set").is_empty()
    });
    page.update(cx, |page, cx| {
        let running = serde_json::from_value(serde_json::json!({
            "id": "synthetic-job", "seq": 1, "role": "local", "app": "minicode",
            "cwd": "/synthetic", "title": "Synthetic build", "status": "running",
            "createdAt": 1, "updatedAt": 1
        }))
        .expect("a synthetic running job");
        page.jobs_state
            .as_mut()
            .expect("the jobs state")
            .running
            .push(running);
        cx.notify();
    });
    press(cx, "stop-job-synthetic-job");
    crate::settings::flow_tests::until(cx, "the mock refuses the unknown job", |app| {
        page.read(app).error.is_some()
    });
    assert_eq!(fixture.calls("jobs.stop").len(), 1);

    faults.send(serde_json::json!({ "action": "release", "method": "settings.set" }));
    crate::settings::flow_tests::until(cx, "the permission is saved", |app| {
        !page.read(app).busy
            && allows_local(&page, app)
            && page.read(app).machine_settings.pending.is_empty()
    });
    assert!(
        page.read_with(cx, |page, _| page.error.is_some()),
        "the save must not hide why the job was not stopped"
    );
}

mod support;

use std::rc::Rc;
use std::sync::Arc;

use gpui::{AppContext, Entity, TestAppContext};
use minicode_connection::link::{ConnectInfo, MachineStatus};
use minicode_connection::local_plugins::LocalPlugins;
use minicode_connection::local_plugins::RESUBSCRIBE;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_peer_store::ReservedEnvironment;
use minicode_connection::minicode_protocol::backend::NoParams;
use minicode_connection::minicode_protocol::plugins::{EnabledPlugin, PluginSlot, PluginsList};
use minicode_connection::minicode_protocol::settings::{
    SettingKey, SettingsSet, SettingsSetParams,
};
use serde_json::json;
use support::mock_fault::FaultControl;
use support::{MockServer, options, serve};

const PLUGIN: &str = "git-dirty";

struct Desk {
    machines: Entity<Machines>,
    server: MockServer,
    daemon: FaultControl,
    digest: String,
    _runtime: tokio::runtime::Runtime,
}

impl Desk {
    fn new(cx: &mut TestAppContext) -> Desk {
        cx.executor().allow_parking();
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let server = serve("demo");
        let daemon = FaultControl::open(runtime.handle(), &server);
        let digest = daemon
            .call::<PluginsList>(NoParams {})
            .plugins
            .into_iter()
            .find(|plugin| plugin.id == PLUGIN)
            .expect("the synthetic plugin with both buttons")
            .digest;
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options()));
        Desk {
            machines,
            server,
            daemon,
            digest,
            _runtime: runtime,
        }
    }

    fn connect(&self, id: MachineId, cx: &mut TestAppContext) {
        let (url, ticket) = (self.server.url.clone(), self.server.ticket.clone());
        self.machines
            .update(cx, |machines, cx| machines.connect_url(id, url, ticket, cx));
    }

    fn connect_local(&self, cx: &mut TestAppContext) {
        let endpoint = Arc::new(ConnectInfo {
            url: self.server.url.clone(),
            ticket: self.server.ticket.clone(),
        });
        self.machines.update(cx, |machines, cx| {
            machines.connect_local_fixture(endpoint, cx)
        });
    }

    fn enable(&self, digest: Option<&str>) {
        let entries: Vec<_> = digest
            .map(|digest| EnabledPlugin {
                id: PLUGIN.into(),
                digest: digest.into(),
            })
            .into_iter()
            .collect();
        self.daemon.call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::PluginsEnabled,
            value: serde_json::to_value(entries).expect("enabled plugins encode"),
        });
    }

    fn source(&self, cx: &mut TestAppContext) -> Entity<LocalPlugins> {
        cx.update(|cx| LocalPlugins::shared(&self.machines, cx))
    }
}

fn titles(plugins: &LocalPlugins) -> Vec<String> {
    [PluginSlot::SessionToolbar, PluginSlot::ComposerActions]
        .into_iter()
        .flat_map(|slot| plugins.buttons(slot).to_vec())
        .map(|button| button.title)
        .collect()
}

#[gpui::test]
async fn buttons_follow_the_local_daemons_enabled_plugins_and_end_with_its_connection(
    cx: &mut TestAppContext,
) {
    let desk = Desk::new(cx);
    desk.connect_local(cx);
    let source = desk.source(cx);
    assert_eq!(
        desk.source(cx).entity_id(),
        source.entity_id(),
        "every view reads the one shared list"
    );
    assert!(cx.read(|cx| titles(source.read(cx)).is_empty()));
    desk.enable(Some(&desk.digest));
    cx.condition(&source, |plugins, _| {
        titles(plugins) == ["Git docs", "Paste"]
    })
    .await;
    desk.enable(Some(&"0".repeat(64)));
    cx.condition(&source, |plugins, _| titles(plugins).is_empty())
        .await;
    desk.enable(Some(&desk.digest));
    cx.condition(&source, |plugins, _| !titles(plugins).is_empty())
        .await;
    desk.enable(None);
    cx.condition(&source, |plugins, _| titles(plugins).is_empty())
        .await;
    desk.enable(Some(&desk.digest));
    cx.condition(&source, |plugins, _| !titles(plugins).is_empty())
        .await;
    desk.machines.update(cx, |machines, cx| {
        machines.disconnect(&MachineId::local(), cx)
    });
    cx.run_until_parked();
    assert!(
        cx.read(|cx| titles(source.read(cx)).is_empty()),
        "buttons outlive the local daemon's connection"
    );
}

#[gpui::test]
async fn turning_a_plugin_off_removes_its_buttons_before_the_list_is_read_again(
    cx: &mut TestAppContext,
) {
    let desk = Desk::new(cx);
    desk.enable(Some(&desk.digest));
    desk.connect_local(cx);
    let source = desk.source(cx);
    cx.condition(&source, |plugins, _| !titles(plugins).is_empty())
        .await;
    desk.daemon
        .send(json!({ "action": "hold", "method": "plugins.list" }));
    desk.enable(None);
    cx.condition(&source, |plugins, _| titles(plugins).is_empty())
        .await;
}

#[gpui::test]
async fn another_machines_enabled_plugins_draw_no_buttons_here(cx: &mut TestAppContext) {
    let desk = Desk::new(cx);
    desk.enable(Some(&desk.digest));
    let remote = MachineId("peer-studio".into());
    desk.connect(remote.clone(), cx);
    let source = desk.source(cx);
    cx.condition(&desk.machines, |machines, _| {
        matches!(machines.status(&remote), Some(MachineStatus::Open { .. }))
    })
    .await;
    let listed = desk.machines.read_with(cx, |machines, cx| {
        machines.request::<PluginsList>(&remote, NoParams {}, cx)
    });
    let listed = listed.await.expect("the remote list");
    assert!(
        listed.plugins.iter().any(|plugin| plugin.enabled),
        "the remote machine has an enabled plugin"
    );
    cx.run_until_parked();
    assert!(cx.read(|cx| titles(source.read(cx)).is_empty()));
}

#[gpui::test]
async fn replacing_the_local_link_with_a_namesake_cannot_supply_plugin_buttons(
    cx: &mut TestAppContext,
) {
    let desk = Desk::new(cx);
    desk.enable(Some(&desk.digest));
    desk.connect_local(cx);
    let source = desk.source(cx);
    cx.condition(&source, |plugins, _| !titles(plugins).is_empty())
        .await;

    let remote = serve("demo");
    let remote_control = FaultControl::open(desk._runtime.handle(), &remote);
    remote_control.call::<SettingsSet>(SettingsSetParams {
        key: SettingKey::PluginsEnabled,
        value: json!([{ "id": PLUGIN, "digest": desk.digest }]),
    });
    let id = MachineId::local();
    desk.machines.update(cx, |machines, cx| {
        machines.connect_url(id.clone(), &remote.url, &remote.ticket, cx);
    });
    cx.condition(&desk.machines, |machines, _| {
        matches!(machines.status(&id), Some(MachineStatus::Open { .. }))
    })
    .await;
    let list = desk
        .machines
        .read_with(cx, |machines, cx| {
            machines.request::<PluginsList>(&id, NoParams {}, cx)
        })
        .await
        .expect("the peer's own plugin list");
    assert!(list.plugins.iter().any(|plugin| plugin.enabled));
    cx.run_until_parked();
    assert!(!cx.read(|cx| desk.machines.read(cx).owns_local_service(&id)));
    assert!(cx.read(|cx| titles(source.read(cx)).is_empty()));
}

#[gpui::test]
async fn bridging_the_local_id_revokes_its_plugin_buttons(cx: &mut TestAppContext) {
    let desk = Desk::new(cx);
    desk.enable(Some(&desk.digest));
    desk.connect_local(cx);
    let source = desk.source(cx);
    cx.condition(&source, |plugins, _| !titles(plugins).is_empty())
        .await;
    let via = MachineId("peer-studio".into());
    desk.connect(via.clone(), cx);
    cx.condition(&desk.machines, |machines, _| {
        matches!(machines.status(&via), Some(MachineStatus::Open { .. }))
    })
    .await;
    desk.machines.update(cx, |machines, cx| {
        machines.inject_bridge(
            MachineId::local(),
            minicode_connection::machines::Bridge {
                via,
                env: "work".into(),
            },
            cx,
        );
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| titles(source.read(cx)).is_empty()));
}

#[gpui::test]
async fn every_read_shares_the_button_list_built_when_the_listing_arrived(cx: &mut TestAppContext) {
    let desk = Desk::new(cx);
    desk.enable(Some(&desk.digest));
    desk.connect_local(cx);
    let source = desk.source(cx);
    cx.condition(&source, |plugins, _| !titles(plugins).is_empty())
        .await;
    for slot in [PluginSlot::SessionToolbar, PluginSlot::ComposerActions] {
        let (first, again) = cx.read(|cx| {
            let plugins = source.read(cx);
            (plugins.buttons(slot), plugins.buttons(slot))
        });
        assert!(
            Rc::ptr_eq(&first, &again),
            "{slot:?} buttons are rebuilt on a read instead of when the listing changes"
        );
    }
    desk.enable(None);
}

#[gpui::test]
async fn a_failed_plugin_refresh_clears_actions_and_recovers_on_the_app_clock(
    cx: &mut TestAppContext,
) {
    let desk = Desk::new(cx);
    desk.enable(Some(&desk.digest));
    desk.connect_local(cx);
    let source = desk.source(cx);
    cx.condition(&source, |plugins, _| !titles(plugins).is_empty())
        .await;
    let toolbar = PluginSlot::SessionToolbar;
    let shown = cx.read(|cx| source.read(cx).buttons(toolbar)[0].clone());
    assert!(cx.read(|cx| source.read(cx).active_button(toolbar, &shown, cx).is_some()));
    desk.daemon.send(json!({
        "action": "fail",
        "method": "plugins.list",
        "error": { "code": "unavailable", "message": "list failed", "retryable": false, "uncertain": false },
    }));
    source.update(cx, |plugins, cx| plugins.refresh(cx));
    cx.condition(&source, |plugins, _| {
        plugins
            .listing()
            .is_some_and(|listing| listing.result.is_err())
    })
    .await;
    assert!(cx.read(|cx| titles(source.read(cx)).is_empty()));
    assert!(cx.read(|cx| source.read(cx).active_button(toolbar, &shown, cx).is_none()));
    cx.executor().advance_clock(RESUBSCRIBE);
    cx.condition(&source, |plugins, _| {
        titles(plugins) == ["Git docs", "Paste"]
    })
    .await;
}

#[gpui::test]
async fn a_route_lasts_through_its_reconnects_and_ends_when_the_id_leads_elsewhere(
    cx: &mut TestAppContext,
) {
    let desk = Desk::new(cx);
    desk.connect_local(cx);
    let id = MachineId::local();
    let route = |cx: &mut TestAppContext| cx.read(|cx| desk.machines.read(cx).route(&id));
    let is_open = |machines: &Machines| {
        matches!(
            machines.status(&MachineId::local()),
            Some(MachineStatus::Open { .. })
        )
    };
    cx.condition(&desk.machines, |machines, _| is_open(machines))
        .await;
    let first = route(cx).expect("the local route");
    desk.daemon.drop_link();
    cx.condition(&desk.machines, |machines, _| !is_open(machines))
        .await;
    desk.daemon.release_link();
    cx.read(|cx| desk.machines.read(cx).reconnect(&id));
    cx.condition(&desk.machines, |machines, _| is_open(machines))
        .await;
    assert!(route(cx).is_some_and(|route| route == first));

    let via = MachineId("peer-studio".into());
    desk.connect(via.clone(), cx);
    let bridge = |env: &str, cx: &mut TestAppContext| {
        let bridge = minicode_connection::machines::Bridge {
            via: via.clone(),
            env: env.into(),
        };
        desk.machines.update(cx, |machines, cx| {
            machines.inject_bridge(id.clone(), bridge, cx)
        });
        route(cx).expect("the bridged route")
    };
    let work = bridge("work", cx);
    assert!(work != first);
    assert!(bridge("home", cx) != work);
    assert!(bridge("work", cx) == work);
    desk.machines
        .update(cx, |machines, cx| machines.disconnect(&id, cx));
    assert!(route(cx).is_none());
    desk.connect_local(cx);
    assert!(route(cx).is_some_and(|route| route != first));
}

#[gpui::test]
async fn an_id_is_trusted_only_while_its_own_machine_answers(cx: &mut TestAppContext) {
    let desk = Desk::new(cx);
    let trusted = |id: &str, cx: &mut TestAppContext| {
        let id = MachineId(id.into());
        cx.read(|cx| desk.machines.read(cx).leads_to_its_machine(&id))
    };
    desk.connect_local(cx);
    assert!(trusted("local", cx));
    desk.connect(MachineId::local(), cx);
    assert!(!trusted("local", cx));
    desk.connect_local(cx);
    assert!(trusted("local", cx));
    desk.machines.update(cx, |machines, cx| {
        machines.disconnect(&MachineId::local(), cx);
    });
    desk.connect(MachineId::local(), cx);
    assert!(!trusted("local", cx), "removing it first changes nothing");

    let via = MachineId("mock-local".into());
    desk.connect_local(cx);
    let bridge = |id: &str, env: &str| {
        let bridge = minicode_connection::machines::Bridge {
            via: via.clone(),
            env: env.into(),
        };
        (MachineId(id.into()), bridge)
    };
    for (id, env) in [("local", "local"), ("local", "work"), ("work", "local")] {
        let (id, bridge) = bridge(id, env);
        let refused = desk
            .machines
            .update(cx, |machines, cx| machines.bridge(id, bridge, cx));
        assert_eq!(refused, Err(ReservedEnvironment));
    }
    assert!(cx.read(|cx| {
        let machines = desk.machines.read(cx);
        machines.owns_local_service(&MachineId::local())
            && !machines.knows(&MachineId("work".into()))
    }));
    assert!(trusted("local", cx), "a refused bridge changes nothing");
    let (id, namesake) = bridge("local", "local");
    desk.machines
        .update(cx, |machines, cx| machines.inject_bridge(id, namesake, cx));
    assert!(
        !trusted("local", cx),
        "a same-name bridge is another machine"
    );

    for (id, expected) in [("mock-local", true), ("another-machine", false)] {
        let machine = MachineId(id.into());
        desk.connect(machine.clone(), cx);
        assert!(!trusted(id, cx), "{id} has not answered yet");
        cx.condition(&desk.machines, |machines, _| {
            matches!(machines.status(&machine), Some(MachineStatus::Open { .. }))
        })
        .await;
        assert_eq!(trusted(id, cx), expected, "{id}");
    }
    desk.daemon.drop_link();
    let machine = MachineId("mock-local".into());
    cx.condition(&desk.machines, |machines, _| {
        !matches!(machines.status(&machine), Some(MachineStatus::Open { .. }))
    })
    .await;
    assert!(
        trusted("mock-local", cx),
        "an offline machine keeps its name"
    );
}

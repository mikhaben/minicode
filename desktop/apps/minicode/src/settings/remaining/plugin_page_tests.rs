use super::plugins::*;
use crate::machine::Machine;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::view::control_tests::press;
use crate::support::mock_fault::FaultControl;
use crate::support::{MockServer, serve};
use gpui::{
    App, AppContext, Context, Entity, IntoElement, Render, ScrollHandle, TestAppContext,
    VisualTestContext, Window, div, prelude::*, px, size,
};
use minicode_connection::link::{ConnectInfo, MachineStatus};
use minicode_connection::local_plugins::{Listing, Moment};
use minicode_connection::machines::{Bridge, MachineId};
use minicode_connection::minicode_peer_store::ReservedEnvironment;
use minicode_connection::minicode_protocol::plugins::{
    PLUGIN_TEXT_SETTING_CHARS, PluginSettingControl, PluginsSettingsSet, PluginsSettingsSetParams,
};
use minicode_connection::minicode_protocol::settings::{
    SettingKey, SettingsGet, SettingsGetParams, SettingsSet, SettingsSetParams,
};
use minicode_ui::locator::{Find, Located};
use serde_json::{Value, json};

const ROW: &str = "plugin-git-dirty";
const SWITCH: &str = "plugin-toggle-git-dirty";
const SHORT: &str = "plugin-setting-short";
const SCOPE: &str = "plugin-setting-scope";
const PREFIX: &str = "plugin-setting-prefix-field";
const LOCAL_COMPUTER: &str = if cfg!(target_os = "macos") {
    "this Mac"
} else {
    "this computer"
};

fn runs_here() -> String {
    format!(
        "Runs ./changes.sh on {LOCAL_COMPUTER} as its user at the start and end of each turn. Not sandboxed. Edits to the script take effect without asking again."
    )
}

struct Host(Option<Entity<Plugins>>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(self.0.clone())
    }
}

fn mount_on<'a>(
    machine: Machine,
    name: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Host>, &'a mut VisualTestContext) {
    let name = name.to_owned();
    let page = cx.new(|cx| Plugins::new(machine, cx).shown_in(name, ScrollHandle::new()));
    until(cx, "the plugin list arrives", |cx| {
        page.read(cx).listed().is_some()
    });
    let (host, cx) = cx.add_window_view(|_, _| Host(Some(page)));
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    cx.simulate_resize(size(px(900.), px(1100.)));
    cx.run_until_parked();
    (host, cx)
}

fn mount<'a>(
    fixture: &Fixture,
    cx: &'a mut TestAppContext,
) -> (Entity<Host>, &'a mut VisualTestContext) {
    mount_on(fixture.machine.clone(), "Studio Mac", cx)
}

fn located(cx: &mut VisualTestContext, id: &str) -> Option<Located> {
    minicode_launch::testing::locate(cx, &Find::Id(id.into()), None)
}

fn label(cx: &mut VisualTestContext, id: &str) -> String {
    let found = located(cx, id).unwrap_or_else(|| panic!("{id} is drawn"));
    found.label.to_string()
}

fn writes(fixture: &Fixture, key: &str) -> Vec<Value> {
    fixture
        .calls("settings.set")
        .into_iter()
        .filter(|call| call["params"]["key"] == key)
        .map(|call| call["params"]["value"].clone())
        .collect()
}

fn store(daemon: &FaultControl, values: Value) {
    for (plugin, entries) in values.as_object().expect("plugin values") {
        for (setting, value) in entries.as_object().expect("values for one plugin") {
            daemon.call::<PluginsSettingsSet>(PluginsSettingsSetParams {
                plugin_id: plugin.clone(),
                setting_id: setting.clone(),
                value: serde_json::from_value(value.clone()).expect("setting value"),
            });
        }
    }
}

fn setting_writes(fixture: &Fixture) -> Vec<Value> {
    fixture
        .calls("plugins.settings.set")
        .into_iter()
        .map(|call| call["params"].clone())
        .collect()
}

fn stored(fixture: &Fixture) -> Value {
    fixture
        .faults()
        .call::<SettingsGet>(SettingsGetParams {
            keys: vec![SettingKey::PluginsSettings],
        })
        .values[0]
        .value()
        .expect("plugin settings")
}

struct Peer {
    server: MockServer,
    daemon: FaultControl,
    _runtime: tokio::runtime::Runtime,
}

impl Peer {
    fn new() -> Self {
        let runtime = minicode_connection::runtime().expect("the peer's client runtime");
        let server = serve("demo");
        let daemon = FaultControl::open(runtime.handle(), &server);
        Self {
            server,
            daemon,
            _runtime: runtime,
        }
    }

    fn connect_as(&self, machine: &Machine, cx: &mut App) {
        machine.machines.update(cx, |machines, cx| {
            machines.connect_url(
                machine.id.clone(),
                &self.server.url,
                &self.server.ticket,
                cx,
            );
        });
    }

    fn machine(&self, fixture: &Fixture, cx: &mut TestAppContext) -> Machine {
        let machine = Machine {
            machines: fixture.machine.machines.clone(),
            id: MachineId("mock-local".into()),
        };
        cx.update(|cx| self.connect_as(&machine, cx));
        until(cx, "the peer opens", |cx| is_open(&machine, cx));
        machine
    }
}

fn is_open(machine: &Machine, cx: &App) -> bool {
    matches!(machine.status(cx), Some(MachineStatus::Open { .. }))
}

fn stored_through(machine: &Machine, cx: &mut VisualTestContext) -> Value {
    until(cx, "the route opens", |cx| is_open(machine, cx));
    let answer = std::rc::Rc::new(std::cell::RefCell::new(None));
    let arrived = answer.clone();
    cx.update(|_, cx| {
        let request = machine.request::<SettingsGet>(
            SettingsGetParams {
                keys: vec![SettingKey::PluginsSettings],
            },
            cx,
        );
        cx.spawn(async move |_| *arrived.borrow_mut() = Some(request.await))
            .detach();
    });
    until(cx, "the route answers", |_| answer.borrow().is_some());
    let values = answer.take().expect("an answer").expect("plugin settings");
    values.values[0].value().expect("plugin settings")
}

fn leave_text_unsaved(cx: &mut VisualTestContext) {
    press(cx, ROW);
    press(cx, PREFIX);
    cx.simulate_input("typed here");
}

fn blur_offline(fixture: &Fixture, daemon: &FaultControl, cx: &mut VisualTestContext) {
    daemon.drop_link();
    until(cx, "the local link goes offline", |cx| {
        !is_open(&fixture.machine, cx)
    });
    cx.update(|window, cx| window.focus(&cx.focus_handle(), cx));
    minicode_launch::testing::render_frame(cx);
    cx.run_until_parked();
    assert!(setting_writes(fixture).is_empty());
}

fn close(host: &Entity<Host>, cx: &mut App) {
    host.update(cx, |host, cx| {
        host.0 = None;
        cx.notify();
    });
}

fn page(host: &Entity<Host>, cx: &mut VisualTestContext) -> Entity<Plugins> {
    host.read_with(cx, |host, _| host.0.clone().expect("the mounted page"))
}

fn enabled(host: &Entity<Host>, cx: &mut VisualTestContext) -> bool {
    let rows = page(host, cx).read_with(cx, |page, _| page.rows());
    rows.iter().any(|row| row.id == "git-dirty" && row.enabled)
}

#[gpui::test]
fn a_row_opens_the_plugins_page_and_back_returns_to_the_list(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (_, cx) = mount(&fixture, cx);
    assert!(located(cx, "plugin-edited").is_some());
    press(cx, ROW);
    assert!(
        located(cx, "plugin-edited").is_none(),
        "the page replaces the list"
    );
    for id in [SWITCH, SHORT, SCOPE, PREFIX] {
        assert!(located(cx, id).is_some(), "{id} is on the page");
    }
    assert_eq!(label(cx, "plugin-ability-0"), runs_here());
    assert!(label(cx, "plugin-ability-1").starts_with(&format!(
        "Adds a \"Paste\" button above the composer on {LOCAL_COMPUTER}."
    )));
    assert!(label(cx, "plugin-ability-2").contains("opens https://example.invalid/git in"));
    press(cx, BACK);
    assert!(located(cx, "plugin-edited").is_some());
}

#[gpui::test]
fn another_machines_plugin_says_where_its_badge_runs_and_buttons_appear(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let remote = cx
        .update(|cx| fixture.machine.bridged("mock-remote", cx))
        .expect("an SSH machine");
    let (_, cx) = mount_on(remote, "Build box", cx);
    press(cx, ROW);
    assert_eq!(
        label(cx, "plugin-ability-0"),
        "Runs ./changes.sh on Build box as its user at the start and end of each turn. Not sandboxed. Edits to the script take effect without asking again."
    );
    assert_eq!(
        label(cx, "plugin-ability-1"),
        "Adds a \"Paste\" button above the composer only in Minicode running on Build box. Clicking it there puts the clipboard's text and images into your draft. Runs no code and sends nothing."
    );
    assert_eq!(
        label(cx, "plugin-ability-2"),
        "Adds a \"Git docs\" button to the session toolbar only in Minicode running on Build box. Clicking it there opens https://example.invalid/git in another app."
    );
}

#[gpui::test]
fn turning_on_asks_first_and_cancel_or_escape_leave_the_plugin_off(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (host, cx) = mount(&fixture, cx);
    for close in [CANCEL, "escape"] {
        press(cx, SWITCH);
        assert_eq!(
            label(cx, "plugin-review-ability-0"),
            runs_here(),
            "the sheet shows what the page shows"
        );
        if close == CANCEL {
            press(cx, CANCEL);
        } else {
            cx.simulate_keystrokes(close);
            cx.run_until_parked();
        }
        assert!(page(&host, cx).read_with(cx, |page, _| page.reviewed().is_none()));
        assert!(located(cx, ENABLE).is_none(), "{close} closes the sheet");
    }
    assert!(writes(&fixture, "plugins.enabled").is_empty());
    assert!(!enabled(&host, cx));
}

#[gpui::test]
fn enable_writes_the_reviewed_digest_and_turning_off_asks_nothing(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (host, cx) = mount(&fixture, cx);
    press(cx, ROW);
    press(cx, SWITCH);
    let digest = page(&host, cx).read_with(cx, |page, _| {
        page.reviewed().expect("the reviewed plugin").digest.clone()
    });
    press(cx, ENABLE);
    let watched = page(&host, cx);
    until(cx, "the plugin turns on", |cx| {
        let rows = watched.read(cx).rows();
        rows.iter().any(|row| row.id == "git-dirty" && row.enabled)
    });
    let written = writes(&fixture, "plugins.enabled");
    assert!(
        written[0]
            .as_array()
            .expect("the whole list")
            .contains(&json!({ "id": "git-dirty", "digest": digest }))
    );
    press(cx, SWITCH);
    assert!(
        page(&host, cx).read_with(cx, |page, _| page.reviewed().is_none()),
        "turning off opens no sheet"
    );
    let watched = page(&host, cx);
    until(cx, "the plugin turns off", |cx| {
        let rows = watched.read(cx).rows();
        rows.iter().any(|row| row.id == "git-dirty" && !row.enabled)
    });
}

#[gpui::test]
fn a_changed_plugin_is_reviewed_again_before_it_turns_on(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (host, cx) = mount(&fixture, cx);
    press(cx, "plugin-toggle-edited");
    let reviewed = page(&host, cx).read_with(cx, |page, _| {
        page.reviewed().map(|plugin| plugin.id.clone())
    });
    assert_eq!(reviewed.as_deref(), Some("edited"));
    assert!(writes(&fixture, "plugins.enabled").is_empty());
}

#[gpui::test]
fn each_plugin_control_saves_only_its_own_setting(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    store(
        &fixture.faults(),
        json!({ "git-dirty": { "scope": "staged" } }),
    );
    let (_, cx) = mount(&fixture, cx);
    press(cx, ROW);
    assert!(label(cx, SCOPE).ends_with("Staged only"));
    let saved = |count: usize, cx: &mut VisualTestContext| {
        until(cx, "the setting is written", |_| {
            setting_writes(&fixture).len() == count
        });
        setting_writes(&fixture).pop().expect("a settings write")
    };
    press(cx, SHORT);
    assert_eq!(
        saved(1, cx),
        json!({ "pluginId": "git-dirty", "settingId": "short", "value": false })
    );
    press(cx, SCOPE);
    press(cx, "plugin-setting-scope-option-0");
    assert_eq!(
        saved(2, cx),
        json!({ "pluginId": "git-dirty", "settingId": "scope", "value": "all" })
    );
    press(cx, PREFIX);
    cx.simulate_input("git ");
    cx.run_until_parked();
    assert_eq!(
        setting_writes(&fixture).len(),
        2,
        "typing alone writes nothing"
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(
        saved(3, cx),
        json!({ "pluginId": "git-dirty", "settingId": "prefix", "value": "git " })
    );
}

#[gpui::test]
fn typed_text_is_saved_when_the_page_is_left(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (host, cx) = mount(&fixture, cx);
    press(cx, ROW);
    press(cx, PREFIX);
    cx.simulate_input("a");
    press(cx, BACK);
    until(cx, "Back saves the typed text", |_| {
        setting_writes(&fixture)
            == [json!({ "pluginId": "git-dirty", "settingId": "prefix", "value": "a" })]
    });
    press(cx, ROW);
    press(cx, PREFIX);
    cx.simulate_input("b");
    host.update(cx, |host, cx| {
        host.0 = None;
        cx.notify();
    });
    until(cx, "closing Settings saves the typed text", |_| {
        setting_writes(&fixture).len() == 2
    });
}

#[gpui::test]
fn a_refused_write_shows_the_machines_error_and_restores_the_drawn_value(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    store(
        &fixture.faults(),
        json!({ "git-dirty": { "prefix": "kept" } }),
    );
    let (host, cx) = mount(&fixture, cx);
    press(cx, ROW);
    let shown = |cx: &mut VisualTestContext| {
        page(&host, cx).read_with(cx, |page, cx| page.typed("prefix", cx))
    };
    assert_eq!(shown(cx).as_deref(), Some("kept"));
    press(cx, PREFIX);
    cx.simulate_input(&"x".repeat(PLUGIN_TEXT_SETTING_CHARS));
    cx.simulate_keystrokes("enter");
    let watched = page(&host, cx);
    until(cx, "the long text is refused", |cx| {
        watched.read(cx).settings_error(cx).is_some()
    });
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds(SETTINGS_ERROR).is_some());
    assert_eq!(
        shown(cx).as_deref(),
        Some("kept"),
        "the refused text stays in the field"
    );
    fixture.faults().send(json!({
        "action": "fail",
        "method": "plugins.settings.set",
        "match": { "settingId": "short" },
        "error": {
            "code": "bad_request", "message": "synthetic refusal",
            "retryable": false, "uncertain": false
        },
    }));
    press(cx, SHORT);
    until(cx, "the switch is refused", |cx| {
        watched
            .read(cx)
            .setting_error("short", cx)
            .is_some_and(|error| error.contains("synthetic refusal"))
    });
    press(cx, SHORT);
    until(cx, "the next change is written", |_| {
        setting_writes(&fixture).len() == 3
    });
    let written = setting_writes(&fixture);
    assert_eq!(
        written[2],
        json!({ "pluginId": "git-dirty", "settingId": "short", "value": false }),
        "the refused switch was drawn on again, so this click turns it off"
    );
    assert_eq!(
        watched.read_with(cx, |page, cx| page
            .setting_error("short", cx)
            .map(str::to_owned)),
        None,
        "the next change clears the error for that setting"
    );
    assert!(watched.read_with(cx, |page, cx| page.setting_error("prefix", cx).is_some()));
}

#[gpui::test]
fn a_removed_plugins_dirty_text_cannot_follow_another_plugin_on_reconnect(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    store(
        &fixture.faults(),
        json!({ "git-dirty": { "prefix": "kept" } }),
    );
    let (host, cx) = mount(&fixture, cx);
    let watched = page(&host, cx);
    watched.update(cx, |page, cx| {
        let mut list = page.listed().expect("the initial list").clone();
        let mut former = list
            .plugins
            .iter()
            .find(|plugin| plugin.id == "git-dirty")
            .expect("the fixture plugin has the shared text setting")
            .clone();
        former.id = "former".into();
        list.plugins.push(former);
        let listing = Listing {
            asked: Moment::next(),
            result: Ok(list),
        };
        page.accept_listing(Some(listing), cx);
    });
    press(cx, "plugin-former");
    press(cx, PREFIX);
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("only for the former plugin");
    assert_eq!(
        watched
            .read_with(cx, |page, cx| page.typed("prefix", cx))
            .as_deref(),
        Some("only for the former plugin")
    );
    let daemon = fixture.faults();
    daemon.drop_link();
    until(cx, "the local link goes offline", |cx| {
        !matches!(fixture.machine.status(cx), Some(MachineStatus::Open { .. }))
    });
    cx.update(|window, cx| window.focus(&cx.focus_handle(), cx));
    daemon.release_link();
    cx.read(|cx| fixture.machine.reconnect(cx));
    until(
        cx,
        "the reconnected daemon lists only its current plugins",
        |cx| {
            watched.read(cx).listed().is_some_and(|list| {
                list.plugins.iter().any(|plugin| plugin.id == "git-dirty")
                    && list.plugins.iter().all(|plugin| plugin.id != "former")
            })
        },
    );
    press(cx, ROW);
    assert_eq!(
        watched
            .read_with(cx, |page, cx| page.typed("prefix", cx))
            .as_deref(),
        Some("kept")
    );
    press(cx, BACK);
    assert!(setting_writes(&fixture).is_empty());
    assert_eq!(
        stored(&fixture),
        json!({ "git-dirty": { "prefix": "kept" } })
    );
}

#[gpui::test]
fn a_plugin_save_refused_after_back_stays_with_its_own_page_and_list_row(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    store(
        &fixture.faults(),
        json!({ "git-dirty": { "prefix": "kept" } }),
    );
    let (host, cx) = mount(&fixture, cx);
    let daemon = fixture.faults();
    daemon.send(json!({ "action": "hold", "method": "plugins.settings.set" }));
    press(cx, ROW);
    press(cx, PREFIX);
    cx.simulate_input(&"x".repeat(PLUGIN_TEXT_SETTING_CHARS));
    press(cx, BACK);
    press(cx, "plugin-ci-status");
    until(cx, "Back submits one save", |_| {
        setting_writes(&fixture).len() == 1
    });
    daemon.send(json!({ "action": "release", "method": "plugins.settings.set" }));
    let watched = page(&host, cx);
    until(cx, "the refused save completes", |cx| {
        !watched.read(cx).settings_saving(cx)
    });
    assert!(watched.read_with(cx, |page, cx| page.settings_error(cx).is_none()));
    press(cx, BACK);
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("plugin-git-dirty-settings-error").is_some());
    press(cx, ROW);
    assert!(watched.read_with(cx, |page, cx| page.settings_error(cx).is_some()));
    assert_eq!(
        stored(&fixture),
        json!({ "git-dirty": { "prefix": "kept" } })
    );
}

#[gpui::test]
fn closing_settings_does_not_repeat_an_inflight_plugin_save_or_lose_its_refusal(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    store(
        &fixture.faults(),
        json!({ "git-dirty": { "prefix": "kept" } }),
    );
    let (host, cx) = mount(&fixture, cx);
    let daemon = fixture.faults();
    daemon.send(json!({ "action": "hold", "method": "plugins.settings.set" }));
    press(cx, ROW);
    press(cx, PREFIX);
    cx.simulate_input(&"x".repeat(PLUGIN_TEXT_SETTING_CHARS));
    cx.simulate_keystrokes("enter");
    until(cx, "the write is in flight", |_| {
        setting_writes(&fixture).len() == 1
    });
    host.update(cx, |host, cx| {
        host.0 = None;
        cx.notify();
    });
    cx.run_until_parked();
    daemon.send(json!({ "action": "release", "method": "plugins.settings.set" }));
    let (reopened, cx) = mount(&fixture, cx);
    let watched = page(&reopened, cx);
    until(cx, "the original write finishes", |cx| {
        !watched.read(cx).settings_saving(cx)
    });
    press(cx, ROW);
    assert!(watched.read_with(cx, |page, cx| page.settings_error(cx).is_some()));
    assert_eq!(setting_writes(&fixture).len(), 1);
    assert_eq!(
        stored(&fixture),
        json!({ "git-dirty": { "prefix": "kept" } })
    );
}

#[gpui::test]
fn text_typed_for_this_computer_never_reaches_the_namesake_that_replaces_it(
    cx: &mut TestAppContext,
) {
    for closed_by_the_same_update in [true, false] {
        let fixture = Fixture::new(cx);
        let peer = Peer::new();
        let (host, cx) = mount(&fixture, cx);
        let watched = page(&host, cx);
        leave_text_unsaved(cx);
        blur_offline(&fixture, &fixture.faults(), cx);
        assert_eq!(
            watched
                .read_with(cx, |page, cx| page.typed("prefix", cx))
                .as_deref(),
            Some("typed here"),
            "the offline blur keeps the text unsaved"
        );
        drop(watched);
        cx.update(|_, cx| {
            peer.connect_as(&fixture.machine, cx);
            if closed_by_the_same_update {
                close(&host, cx);
            }
        });
        assert_eq!(stored_through(&fixture.machine, cx), json!({}));
        cx.update(|_, cx| close(&host, cx));
        assert_eq!(stored_through(&fixture.machine, cx), json!({}));
        assert!(setting_writes(&fixture).is_empty());
    }
}

#[gpui::test]
fn text_typed_for_a_remote_machine_never_follows_its_replaced_route(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (first, second) = (Peer::new(), Peer::new());
    let remote = first.machine(&fixture, cx);
    let (host, cx) = mount_on(remote.clone(), "Build box", cx);
    let watched = page(&host, cx);
    leave_text_unsaved(cx);
    cx.update(|_, cx| second.connect_as(&remote, cx));
    assert_eq!(stored_through(&remote, cx), json!({}));
    until(cx, "the page lists the replacement's plugins", |cx| {
        watched.read(cx).listed().is_some()
    });
    let kept = watched.read_with(cx, |page, cx| page.typed("prefix", cx));
    drop(watched);
    cx.update(|_, cx| close(&host, cx));
    assert_eq!(stored_through(&remote, cx), json!({}));
    assert!(setting_writes(&fixture).is_empty());
    assert_eq!(kept, None, "the replacement starts at its own list");
}

fn reviewed_on(cx: &mut VisualTestContext) -> String {
    press(cx, SWITCH);
    label(cx, "plugin-review-ability-0")
}

fn assert_nothing_can_be_approved(fixture: &Fixture, cx: &mut VisualTestContext) {
    minicode_launch::testing::render_frame(cx);
    for id in [ENABLE, SWITCH, ROW, SHORT, SCOPE, PREFIX] {
        assert!(located(cx, id).is_none(), "{id} is drawn");
    }
    assert!(cx.debug_bounds(UNIDENTIFIED).is_some());
    assert!(writes(fixture, "plugins.enabled").is_empty());
    assert!(setting_writes(fixture).is_empty());
}

#[gpui::test]
fn a_namesake_is_never_reviewed_or_approved_as_this_computer(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (own, peer) = (Peer::new(), Peer::new());
    let (host, cx) = mount(&fixture, cx);
    assert_eq!(reviewed_on(cx), runs_here());
    cx.update(|_, cx| peer.connect_as(&fixture.machine, cx));
    stored_through(&fixture.machine, cx);
    assert_nothing_can_be_approved(&fixture, cx);
    assert!(page(&host, cx).read_with(cx, |page, _| page.reviewed().is_none()));

    let reopened = cx.new(|cx| {
        Plugins::new(fixture.machine.clone(), cx).shown_in("Studio Mac".into(), ScrollHandle::new())
    });
    host.update(cx, |host, cx| {
        host.0 = Some(reopened.clone());
        cx.notify();
    });
    stored_through(&fixture.machine, cx);
    assert_nothing_can_be_approved(&fixture, cx);

    peer.machine(&fixture, cx);
    fixture.machine.machines.update(cx, |machines, cx| {
        let namesake = Bridge {
            via: MachineId("mock-local".into()),
            env: MachineId::local().0,
        };
        assert_eq!(
            machines.bridge(MachineId::local(), namesake.clone(), cx),
            Err(ReservedEnvironment)
        );
        machines.inject_bridge(MachineId::local(), namesake, cx);
    });
    cx.run_until_parked();
    assert_nothing_can_be_approved(&fixture, cx);

    let source = std::sync::Arc::new(ConnectInfo {
        url: own.server.url.clone(),
        ticket: own.server.ticket.clone(),
    });
    fixture.machine.machines.update(cx, |machines, cx| {
        machines.connect_local_fixture(source, cx);
    });
    until(cx, "this computer's own service lists again", |cx| {
        reopened.read(cx).listed().is_some()
    });
    assert_eq!(reviewed_on(cx), runs_here());
    press(cx, ENABLE);
    until(cx, "the approval reaches this computer's service", |cx| {
        let rows = reopened.read(cx).rows();
        rows.iter().any(|row| row.id == "git-dirty" && row.enabled)
    });
    let approved = |daemon: &FaultControl| {
        let values = daemon.call::<SettingsGet>(SettingsGetParams {
            keys: vec![SettingKey::PluginsEnabled],
        });
        values.values[0]
            .value()
            .expect("enabled plugins")
            .to_string()
            .contains("git-dirty")
    };
    assert!(approved(&own.daemon));
    assert!(!approved(&peer.daemon));
}

#[gpui::test]
fn a_remote_name_is_shown_only_for_the_machine_it_belongs_to(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let peer = Peer::new();
    let remote = peer.machine(&fixture, cx);
    let (host, cx) = mount_on(remote.clone(), "Build box", cx);
    assert!(reviewed_on(cx).contains("on Build box"));
    cx.update(|_, cx| {
        let elsewhere = Bridge {
            via: fixture.machine.id.clone(),
            env: "mock-remote".into(),
        };
        let id = remote.id.clone();
        remote
            .machines
            .update(cx, |machines, cx| machines.bridge(id, elsewhere, cx))
            .expect("another machine's bridge");
    });
    stored_through(&remote, cx);
    assert_nothing_can_be_approved(&fixture, cx);
    cx.update(|_, cx| {
        remote.forget(cx);
        peer.connect_as(&remote, cx);
    });
    stored_through(&remote, cx);
    let watched = page(&host, cx);
    until(cx, "the named machine's plugins are listed again", |cx| {
        watched.read(cx).listed().is_some()
    });
    assert!(reviewed_on(cx).contains("on Build box"));
}

#[gpui::test]
fn text_typed_before_a_reconnect_of_the_same_route_is_still_saved(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (host, cx) = mount(&fixture, cx);
    let daemon = fixture.faults();
    leave_text_unsaved(cx);
    blur_offline(&fixture, &daemon, cx);
    daemon.release_link();
    cx.read(|cx| fixture.machine.reconnect(cx));
    until(cx, "the same route opens again", |cx| {
        is_open(&fixture.machine, cx)
    });
    cx.update(|_, cx| close(&host, cx));
    until(cx, "closing Settings saves the typed text", |_| {
        stored(&fixture) == json!({ "git-dirty": { "prefix": "typed here" } })
    });
    assert_eq!(setting_writes(&fixture).len(), 1);
}

#[gpui::test]
fn a_replacement_inherits_no_pending_value_or_error(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (first, second) = (Peer::new(), Peer::new());
    let remote = first.machine(&fixture, cx);
    let (host, cx) = mount_on(remote.clone(), "Build box", cx);
    let before = page(&host, cx);
    let daemon = &first.daemon;
    daemon.send(json!({
        "action": "fail",
        "method": "plugins.settings.set",
        "error": {
            "code": "bad_request", "message": "synthetic refusal",
            "retryable": false, "uncertain": false
        },
    }));
    press(cx, ROW);
    press(cx, SHORT);
    until(cx, "the switch is refused", |cx| {
        before.read(cx).setting_error("short", cx).is_some()
    });
    daemon.send(json!({ "action": "hold", "method": "plugins.settings.set" }));
    press(cx, SCOPE);
    press(cx, "plugin-setting-scope-option-1");
    until(cx, "the choice is in flight", |_| {
        setting_writes(&fixture).len() == 2
    });
    assert!(label(cx, SCOPE).ends_with("Staged only"));
    cx.update(|_, cx| second.connect_as(&remote, cx));
    assert_eq!(stored_through(&remote, cx), json!({}));
    let (reopened, cx) = mount_on(remote, "Build box", cx);
    press(cx, ROW);
    assert!(label(cx, SCOPE).ends_with("All changes"));
    let reopened = page(&reopened, cx);
    assert_eq!(
        reopened.read_with(cx, |page, cx| page.settings_error(cx).map(str::to_owned)),
        None
    );
    assert!(!reopened.read_with(cx, |page, cx| page.settings_saving(cx)));
    until(cx, "the page left open lists the replacement", |cx| {
        before.read(cx).listed().is_some()
    });
    assert!(!before.read_with(cx, |page, cx| page.settings_saving(cx)));
}

#[gpui::test]
fn a_saved_control_stays_drawn_until_a_list_read_after_the_save_replaces_it(
    cx: &mut TestAppContext,
) {
    for remote in [false, true] {
        let fixture = Fixture::new(cx);
        let peer = Peer::new();
        let (machine, daemon) = if remote {
            (peer.machine(&fixture, cx), &peer.daemon)
        } else {
            (fixture.machine.clone(), &fixture.faults())
        };
        let (host, cx) = mount_on(machine, "Studio Mac", cx);
        let watched = page(&host, cx);
        let settled = |count: usize, cx: &mut VisualTestContext| {
            until(cx, "the write completes", |cx| {
                setting_writes(&fixture).len() == count && !watched.read(cx).settings_saving(cx)
            });
            setting_writes(&fixture).pop().expect("a settings write")["value"].clone()
        };
        press(cx, ROW);
        daemon.send(json!({ "action": "hold", "method": "plugins.list" }));

        press(cx, SHORT);
        assert_eq!(settled(1, cx), json!(false));
        press(cx, SCOPE);
        press(cx, "plugin-setting-scope-option-1");
        assert_eq!(settled(2, cx), json!("staged"));
        assert!(label(cx, SCOPE).ends_with("Staged only"));

        daemon.send(json!({
            "action": "fail",
            "method": "plugins.settings.set",
            "error": {
                "code": "bad_request", "message": "synthetic refusal",
                "retryable": false, "uncertain": false
            },
        }));
        press(cx, SHORT);
        assert_eq!(settled(3, cx), json!(true), "the switch was drawn off");
        assert!(watched.read_with(cx, |page, cx| page.setting_error("short", cx).is_some()));
        press(cx, SHORT);
        assert_eq!(
            settled(4, cx),
            json!(true),
            "the refusal restored the saved value, not the older listed one"
        );

        store(
            daemon,
            json!({ "git-dirty": { "short": false, "scope": "all" } }),
        );
        daemon.send(json!({ "action": "release", "method": "plugins.list" }));
        until(cx, "another client's newer values are listed", |cx| {
            let list = watched.read(cx).listed().expect("the listed plugins");
            list.plugins
                .iter()
                .filter(|plugin| plugin.id == "git-dirty")
                .flat_map(|plugin| &plugin.settings)
                .any(|setting| {
                    matches!(
                        setting.control,
                        PluginSettingControl::Toggle { value: false, .. }
                    )
                })
        });
        assert!(label(cx, SCOPE).ends_with("All changes"));
        press(cx, SHORT);
        assert_eq!(settled(5, cx), json!(true), "the newer switch was drawn");
    }
}

#[gpui::test]
fn a_saved_switch_stays_drawn_until_a_list_read_after_the_save_replaces_it(
    cx: &mut TestAppContext,
) {
    for remote in [false, true] {
        let fixture = Fixture::new(cx);
        let peer = Peer::new();
        let (machine, daemon) = if remote {
            (peer.machine(&fixture, cx), &peer.daemon)
        } else {
            (fixture.machine.clone(), &fixture.faults())
        };
        let (host, cx) = mount_on(machine, "Studio Mac", cx);
        let watched = page(&host, cx);
        let digest = watched.read_with(cx, |page, _| {
            let rows = page.rows();
            let row = rows.iter().find(|row| row.id == "git-dirty");
            row.expect("the fixture plugin").digest.clone()
        });
        let entry = json!({ "id": "git-dirty", "digest": digest });
        let wrote = |count: usize, cx: &mut VisualTestContext| {
            until(cx, "the write completes", |cx| {
                writes(&fixture, "plugins.enabled").len() == count && !watched.read(cx).enabling()
            });
            let sent = writes(&fixture, "plugins.enabled").pop().expect("a write");
            sent.as_array().expect("the whole list").contains(&entry)
        };
        let asks = |cx: &mut VisualTestContext| {
            press(cx, SWITCH);
            watched.read_with(cx, |page, _| page.reviewed().is_some())
        };
        let refuse_the_next_write = || {
            daemon.send(json!({
                "action": "fail",
                "method": "settings.set",
                "error": {
                    "code": "bad_request", "message": "synthetic refusal",
                    "retryable": false, "uncertain": false
                },
            }));
        };
        let refused = |cx: &mut VisualTestContext| {
            watched.read_with(cx, |page, _| {
                page.enable_error()
                    .is_some_and(|error| error.contains("synthetic refusal"))
            })
        };
        let another_client_edits = |prefix: &str, cx: &mut VisualTestContext| {
            let before = fixture.calls("plugins.list").len();
            store(daemon, json!({ "git-dirty": { "prefix": prefix } }));
            until(cx, "the settings event asks for the list again", |_| {
                fixture.calls("plugins.list").len() > before
            });
        };
        daemon.send(json!({ "action": "hold", "method": "plugins.list" }));

        assert!(asks(cx));
        press(cx, ENABLE);
        assert!(wrote(1, cx));
        another_client_edits("a", cx);
        refuse_the_next_write();
        assert!(!asks(cx), "the switch is drawn on, so a click turns it off");
        assert!(!wrote(2, cx));
        assert!(refused(cx));
        assert!(!asks(cx), "the refusal restored the saved on state");
        assert!(!wrote(3, cx));
        assert!(!refused(cx));

        refuse_the_next_write();
        assert!(asks(cx));
        press(cx, ENABLE);
        assert!(wrote(4, cx));
        assert!(refused(cx));
        daemon.call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::PluginsEnabled,
            value: json!([entry]),
        });
        daemon.send(json!({ "action": "release", "method": "plugins.list" }));
        until(cx, "another client's newer state is listed", |cx| {
            let rows = watched.read(cx).rows();
            rows.iter().any(|row| row.id == "git-dirty" && row.enabled)
        });
        assert!(refused(cx), "a list reply does not hide the refusal");

        daemon.send(json!({ "action": "hold", "method": "plugins.list" }));
        assert!(!asks(cx));
        assert!(!wrote(5, cx));
        another_client_edits("b", cx);
        assert!(asks(cx), "the switch is drawn off, so a click asks first");
        assert_eq!(writes(&fixture, "plugins.enabled").len(), 5);
    }
}

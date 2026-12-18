use super::plugins::*;
use crate::settings::flow_tests::{Fixture, until};
use crate::settings::view::control_tests::press;
use gpui::{
    AppContext, Context, Entity, IntoElement, Render, TestAppContext, VisualTestContext, Window,
    div, prelude::*,
};
use minicode_connection::minicode_protocol::plugins::{
    EnabledPlugin, PluginBadge, PluginInfo, PluginRunError,
};

struct Host(Entity<Plugins>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

fn mount<'a>(
    fixture: &Fixture,
    cx: &'a mut TestAppContext,
) -> (Entity<Plugins>, &'a mut VisualTestContext) {
    let page = cx.new(|cx| Plugins::new(fixture.machine.clone(), cx));
    until(cx, "the plugin list arrives", |cx| {
        page.read(cx).listed().is_some()
    });
    let (_, window) = cx.add_window_view(|_, _| Host(page.clone()));
    window.run_until_parked();
    (page, window)
}

fn row(page: &Entity<Plugins>, id: &str, cx: &mut VisualTestContext) -> PluginRow {
    let rows = page.read_with(cx, |page, _| page.rows());
    rows.into_iter()
        .find(|row| row.id == id)
        .unwrap_or_else(|| panic!("{id} is listed"))
}

fn click(id: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx.debug_bounds(id);
    let bounds = bounds.unwrap_or_else(|| panic!("{id} is drawn"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

fn enable(toggle: &'static str, cx: &mut VisualTestContext) {
    click(toggle, cx);
    press(cx, ENABLE);
}

fn last_enabled(fixture: &Fixture) -> Vec<serde_json::Value> {
    let sets = fixture.calls("settings.set");
    let set = sets.last().expect("a settings.set call");
    assert_eq!(set["params"]["key"], "plugins.enabled");
    set["params"]["value"]
        .as_array()
        .expect("the whole enabled array")
        .clone()
}

fn info(problem: Option<&str>, changed: bool, failed: Option<&str>) -> PluginInfo {
    PluginInfo {
        id: "synthetic".into(),
        name: None,
        version: None,
        description: None,
        badges: vec![PluginBadge {
            key: "status".into(),
            command: vec!["./status.sh".into(), "--short".into()],
        }],
        commands: Vec::new(),
        placements: Vec::new(),
        settings: Vec::new(),
        digest: "f".repeat(64),
        enabled: false,
        changed,
        problem: problem.map(str::to_owned),
        last_error: failed.map(|message| PluginRunError {
            at: 0,
            badge_key: "status".into(),
            message: message.into(),
        }),
    }
}

#[gpui::test]
fn the_page_lists_the_machines_plugins_with_their_commands(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (page, cx) = mount(&fixture, cx);
    for id in [
        "plugin-broken",
        "plugin-ci-status",
        "plugin-edited",
        "plugin-git-dirty",
    ] {
        assert!(cx.debug_bounds(id).is_some(), "{id} has its row");
    }
    let git = row(&page, "git-dirty", cx);
    assert_eq!(git.title, "Git changes");
    assert_eq!(git.version.as_deref(), Some("1.0.0"));
    assert_eq!(git.commands, ["./changes.sh"]);
    assert!(!git.enabled, "every plugin starts off");
    assert_eq!(git.state, None);
    assert!(cx.debug_bounds("plugin-toggle-git-dirty").is_some());
    assert!(cx.debug_bounds(TRUST_NOTE).is_some());
    let unnamed = plugin_row(&info(None, false, None));
    assert_eq!(
        unnamed.title, "synthetic",
        "a plugin without a name shows its id"
    );
    assert_eq!(unnamed.commands, ["./status.sh --short"]);
}

#[gpui::test]
fn turning_a_plugin_on_writes_its_id_and_digest_to_that_machine_and_reloads(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let (page, cx) = mount(&fixture, cx);
    let digest = row(&page, "git-dirty", cx).digest;
    let lists = fixture.calls("plugins.list").len();
    enable("plugin-toggle-git-dirty", cx);
    until(cx, "git-dirty turns on", |cx| {
        page.read(cx)
            .rows()
            .iter()
            .any(|row| row.id == "git-dirty" && row.enabled)
    });
    let written = last_enabled(&fixture);
    assert!(
        written.contains(&serde_json::json!({ "id": "git-dirty", "digest": digest })),
        "the listed id and digest are written: {written:?}"
    );
    assert!(
        written.iter().any(|entry| entry["id"] == "edited"),
        "the whole array is written, keeping the other entries: {written:?}"
    );
    assert!(
        fixture.calls("plugins.list").len() > lists,
        "the list reloads"
    );
    click("plugin-toggle-git-dirty", cx);
    until(cx, "git-dirty turns off", |cx| {
        page.read(cx)
            .rows()
            .iter()
            .any(|row| row.id == "git-dirty" && !row.enabled)
    });
    let written = last_enabled(&fixture);
    assert!(
        !written.iter().any(|entry| entry["id"] == "git-dirty"),
        "turning off removes the id: {written:?}"
    );
    assert!(written.iter().any(|entry| entry["id"] == "edited"));
}

#[gpui::test]
fn a_changed_plugin_is_off_and_says_so(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (page, cx) = mount(&fixture, cx);
    let edited = row(&page, "edited", cx);
    assert!(!edited.enabled, "a changed manifest turns the plugin off");
    assert!(edited.can_enable, "it can be turned on again");
    assert_eq!(edited.state, Some(PluginState::Changed));
    assert_eq!(
        plugin_row(&info(None, true, Some("exit 1"))).state,
        Some(PluginState::Changed),
        "Changed outranks the last error"
    );
    assert_eq!(
        enabled_after(
            vec![EnabledPlugin {
                id: "edited".into(),
                digest: "0".repeat(64),
            }],
            "edited",
            &edited.digest,
            true,
        ),
        [EnabledPlugin {
            id: "edited".into(),
            digest: edited.digest.clone(),
        }],
        "enabling replaces the older entry of the same id"
    );
}

#[gpui::test]
fn a_plugin_with_a_problem_cannot_be_enabled_and_shows_it(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (page, cx) = mount(&fixture, cx);
    let broken = row(&page, "broken", cx);
    assert!(!broken.can_enable);
    assert!(broken.commands.is_empty());
    assert!(matches!(broken.state, Some(PluginState::Problem(_))));
    let writes = || fixture.calls("settings.get").len() + fixture.calls("settings.set").len();
    let before = writes();
    click("plugin-toggle-broken", cx);
    assert_eq!(
        writes(),
        before,
        "a disabled toggle reads and writes nothing"
    );
    assert!(!row(&page, "broken", cx).enabled);
    assert_eq!(
        plugin_row(&info(
            Some("command must not be empty"),
            true,
            Some("exit 1")
        ))
        .state,
        Some(PluginState::Problem("command must not be empty".into())),
        "the problem outranks every other state"
    );
}

#[gpui::test]
fn a_last_error_is_shown_on_its_row(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (page, cx) = mount(&fixture, cx);
    let message = page.read_with(cx, |page, _| {
        let list = page.listed().expect("listed");
        let ci = list.plugins.iter().find(|plugin| plugin.id == "ci-status");
        let error = ci.and_then(|plugin| plugin.last_error.as_ref());
        error.expect("ci-status has a last error").message.clone()
    });
    assert_eq!(
        row(&page, "ci-status", cx).state,
        Some(PluginState::Failed(message))
    );
    assert!(cx.debug_bounds("plugin-ci-status").is_some());
}

#[gpui::test]
fn no_plugins_names_the_folder(cx: &mut TestAppContext) {
    let fixture = Fixture::with_scenario(cx, "empty");
    let (page, cx) = mount(&fixture, cx);
    let (empty, folder) = page.read_with(cx, |page, _| {
        let list = page.listed().expect("listed");
        (empty_line(list), list.folder.clone())
    });
    assert!(!folder.is_empty(), "the result names its folder");
    assert_eq!(empty, Some(format!("No plugins in {folder}")));
    assert!(page.read_with(cx, |page, _| page.rows().is_empty()));
    assert!(
        cx.debug_bounds(TRUST_NOTE).is_none(),
        "the empty line is the page's only line"
    );
}

#[gpui::test]
fn a_plugin_switch_saving_leaves_the_other_switches_usable_and_both_land(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let (page, cx) = mount(&fixture, cx);
    let faults = fixture.faults();
    faults.send(serde_json::json!({
        "action": "hold",
        "method": "settings.set",
        "match": {"key": "plugins.enabled"},
    }));
    enable("plugin-toggle-git-dirty", cx);
    until(cx, "the first write reaches the machine", |_| {
        !fixture.calls("settings.set").is_empty()
    });
    enable("plugin-toggle-edited", cx);
    faults.send(serde_json::json!({"action": "release", "method": "settings.set"}));
    until(cx, "both switches land", |cx| {
        let rows = page.read(cx).rows();
        rows.iter().any(|row| row.id == "git-dirty" && row.enabled)
            && rows.iter().any(|row| row.id == "edited" && row.enabled)
    });
    let written = last_enabled(&fixture);
    assert!(written.iter().any(|entry| entry["id"] == "git-dirty"));
    assert!(written.iter().any(|entry| entry["id"] == "edited"));
}

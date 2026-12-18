use super::*;
use crate::nav;
use crate::workspace::narrow::tests::explorer_window;
use minicode_connection::local_plugins::LocalPlugins;
use minicode_connection::minicode_protocol::backend::NoParams;
use minicode_connection::minicode_protocol::plugins::{PluginSlot, PluginsList};
use minicode_connection::minicode_protocol::settings::{
    SettingKey, SettingsSet, SettingsSetParams,
};
use minicode_ui::locator::Find;

const PLUGIN: &str = "git-dirty";
const TOOLBAR: &str = "toolbar-plugin-git-dirty.docs";
const COMPOSER: &str = "composer-plugin-git-dirty.paste";
const URL: &str = "https://example.invalid/git";

fn enable(fixture: &Fixture, on: bool) {
    let daemon = fixture.faults();
    let entries: Vec<_> = daemon
        .call::<PluginsList>(NoParams {})
        .plugins
        .into_iter()
        .filter(|plugin| on && plugin.id == PLUGIN)
        .map(|plugin| serde_json::json!({ "id": plugin.id, "digest": plugin.digest }))
        .collect();
    daemon.call::<SettingsSet>(SettingsSetParams {
        key: SettingKey::PluginsEnabled,
        value: entries.into(),
    });
}

fn located(cx: &mut VisualTestContext, id: &str) -> Option<gpui::Bounds<gpui::Pixels>> {
    minicode_launch::testing::locate(cx, &Find::Id(id.into()), None).map(|found| found.bounds)
}

async fn expect_drawn(fixture: &Fixture, cx: &mut VisualTestContext, drawn: bool) {
    let source = cx.update(|_, cx| LocalPlugins::shared(&fixture.machine.machines, cx));
    cx.condition(&source, |plugins, _| {
        [PluginSlot::SessionToolbar, PluginSlot::ComposerActions]
            .into_iter()
            .all(|slot| plugins.buttons(slot).is_empty() != drawn)
    })
    .await;
    for id in [TOOLBAR, COMPOSER] {
        assert_eq!(
            located(cx, id).is_some(),
            drawn,
            "{id} drawn after the local plugin list changed"
        );
    }
}

#[gpui::test]
async fn an_enabled_plugin_adds_both_buttons_and_turning_it_off_removes_them(
    cx: &mut TestAppContext,
) {
    let (fixture, _view, cx) = mounted(cx);
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    assert!(located(cx, TOOLBAR).is_none());
    enable(&fixture, true);
    expect_drawn(&fixture, cx, true).await;
    let button = located(cx, TOOLBAR).expect("the toolbar button");
    let toggle = located(cx, "toggle-explorer").expect("Toggle Explorer");
    assert!(
        button.right() <= toggle.left() && toggle.left() - button.right() <= px(4.),
        "{button:?} sits beside {toggle:?}"
    );
    assert_eq!(button.center().y, toggle.center().y);
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(cx.opened_url().as_deref(), Some(URL));
    enable(&fixture, false);
    expect_drawn(&fixture, cx, false).await;
    assert!(located(cx, "toggle-explorer").is_some());
}

#[gpui::test]
async fn the_toolbar_buttons_stay_with_the_explorer_open_or_the_sessions_in_it(
    cx: &mut TestAppContext,
) {
    let (fixture, _view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    enable(&fixture, true);
    expect_drawn(&fixture, cx, true).await;
    workspace.update(cx, |workspace, cx| workspace.toggle_session_sidebar(cx));
    cx.run_until_parked();
    let panel = cx.debug_bounds("side-panel").expect("the open Explorer");
    let button = located(cx, TOOLBAR).expect("the button with the Explorer open");
    assert!(
        button.right() <= panel.left() && button.bottom() <= px(nav::HEADER_HEIGHT),
        "{button:?} leaves the Explorer's tabs their width: {panel:?}"
    );
    explorer_window(cx);
    assert!(located(cx, "toggle-explorer").is_none());
    let button = located(cx, TOOLBAR).expect("the button with sessions in the Explorer");
    assert!(button.bottom() <= px(nav::HEADER_HEIGHT));
}

#[gpui::test]
async fn losing_the_local_daemon_removes_both_buttons(cx: &mut TestAppContext) {
    let (fixture, _view, cx) = mounted(cx);
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    enable(&fixture, true);
    expect_drawn(&fixture, cx, true).await;
    fixture.faults().drop_link();
    expect_drawn(&fixture, cx, false).await;
}

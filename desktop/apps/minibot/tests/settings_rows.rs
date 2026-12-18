use std::cell::Cell;
use std::rc::Rc;

use gpui::{Modifiers, TestAppContext, VisualTestContext};
use minibot_native::machine_tools::{Connectors, Read, Skills};
use minibot_native::settings::permissions::{OpenFullDiskAccess, Permissions};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_theme::MiniMode;

fn tokens(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(minicode_theme::minibot_tokens(MiniMode::Night)));
}

fn drawn(cx: &mut VisualTestContext, id: &str) -> bool {
    cx.debug_bounds(Box::leak(id.to_owned().into_boxed_str()))
        .is_some()
}

fn skills<'c>(engine: Option<&str>, cx: &'c mut TestAppContext) -> &'c mut VisualTestContext {
    tokens(cx);
    let list = serde_json::from_value(serde_json::json!({"truncated": false, "skills": [
        {"name": "review", "description": "Review a change", "path": "/synthetic/review/SKILL.md", "scope": "user", "harnesses": ["codex"]},
        {"name": "test", "description": "Run tests", "path": "/synthetic/test/SKILL.md", "scope": "user", "harnesses": ["claude"]}
    ]}))
    .expect("synthetic skills");
    let engine = engine.map(HarnessId::new);
    let (_, cx) = cx.add_window_view(move |_, _| {
        let mut page = Skills::new("Atlas".into());
        page.read = Read::Ready(list);
        page.engine = engine;
        page
    });
    cx.run_until_parked();
    cx
}

fn connectors<'c>(engine: Option<&str>, cx: &'c mut TestAppContext) -> &'c mut VisualTestContext {
    tokens(cx);
    let servers = serde_json::from_value(serde_json::json!({"servers": [
        {"provider": "claude", "name": "github", "scope": "user", "configPath": "/synthetic/.mcp.json", "transport": "stdio", "enabled": true},
        {"provider": "codex", "name": "reference", "scope": "user", "configPath": "/synthetic/config.toml", "transport": "http", "enabled": true}
    ]}))
    .expect("synthetic connectors");
    let engine = engine.map(HarnessId::new);
    let (_, cx) = cx.add_window_view(move |_, _| {
        let mut page = Connectors::new("Atlas".into());
        page.read = Read::Ready(servers);
        page.engine = engine;
        page
    });
    cx.run_until_parked();
    cx
}

#[gpui::test]
fn skills_list_only_the_engines_own_once_the_engine_is_known(cx: &mut TestAppContext) {
    let cx = skills(Some("claude"), cx);
    assert!(drawn(cx, "skill-/synthetic/test/SKILL.md"));
    assert!(!drawn(cx, "skill-/synthetic/review/SKILL.md"));
}

#[gpui::test]
fn skills_list_every_harness_while_the_engine_is_unknown(cx: &mut TestAppContext) {
    let cx = skills(None, cx);
    assert!(drawn(cx, "skill-/synthetic/test/SKILL.md"));
    assert!(drawn(cx, "skill-/synthetic/review/SKILL.md"));
}

#[gpui::test]
fn connectors_list_only_the_engines_own_once_the_engine_is_known(cx: &mut TestAppContext) {
    let cx = connectors(Some("codex"), cx);
    assert!(drawn_any(cx, "reference"));
    assert!(!drawn_any(cx, "github"));
}

#[gpui::test]
fn connectors_list_every_harness_while_the_engine_is_unknown(cx: &mut TestAppContext) {
    let cx = connectors(None, cx);
    assert!(drawn_any(cx, "github") && drawn_any(cx, "reference"));
}

fn drawn_any(cx: &mut VisualTestContext, name: &str) -> bool {
    let servers: minicode_connection::minicode_protocol::context::McpServers =
        serde_json::from_value(serde_json::json!({"servers": [
            {"provider": "claude", "name": "github", "scope": "user", "configPath": "/synthetic/.mcp.json", "transport": "stdio", "enabled": true},
            {"provider": "codex", "name": "reference", "scope": "user", "configPath": "/synthetic/config.toml", "transport": "http", "enabled": true}
        ]}))
        .expect("synthetic connectors");
    minicode_minibot_logic::rules::machine_tools::connector_rows(&servers)
        .into_iter()
        .filter(|row| row.name == name)
        .any(|row| drawn(cx, &format!("connector-{}", row.key)))
}

fn permissions(local: bool, cx: &mut TestAppContext) -> (Rc<Cell<u32>>, &mut VisualTestContext) {
    tokens(cx);
    let report = serde_json::from_value(serde_json::json!({
        "platform": "darwin",
        "executable": "/Applications/Minicode.app/Contents/MacOS/minicode-host",
        "fullDiskAccess": "off",
        "listedAs": "Minicode"
    }))
    .expect("synthetic report");
    let opened = Rc::new(Cell::new(0));
    let seen = opened.clone();
    let (_, cx) = cx.add_window_view(move |_, cx| {
        cx.subscribe_self(move |_, _: &OpenFullDiskAccess, _| seen.set(seen.get() + 1))
            .detach();
        Permissions {
            report: Some(report),
            machine_name: "Atlas".into(),
            local,
            error: None,
        }
    });
    cx.run_until_parked();
    (opened, cx)
}

#[gpui::test]
fn permissions_show_the_badge_both_paths_and_open_system_settings_here(cx: &mut TestAppContext) {
    let (opened, cx) = permissions(true, cx);
    assert!(drawn(cx, "full-disk-access-badge"));
    assert!(drawn(cx, "permission-path"));
    assert!(drawn(cx, "permission-executable"));
    let open = cx
        .debug_bounds("open-full-disk-access")
        .expect("Open System Settings");
    cx.simulate_click(open.center(), Modifiers::none());
    assert_eq!(opened.get(), 1);
}

#[gpui::test]
fn a_remote_machines_permissions_offer_no_local_opener(cx: &mut TestAppContext) {
    let (_, cx) = permissions(false, cx);
    assert!(drawn(cx, "full-disk-access-badge"));
    assert!(!drawn(cx, "open-full-disk-access"));
}

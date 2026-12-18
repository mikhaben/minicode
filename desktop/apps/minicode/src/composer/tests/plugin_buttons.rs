use super::badges::badge_attributes;
use super::*;
use crate::composer::badges::BADGES;
use crate::composer::workspace::WORKSPACE_BUBBLE;
use minicode_app_client::rules::plugins::BUTTONS_SHOWN;
use minicode_connection::local_plugins::LocalPlugins;
use minicode_connection::minicode_protocol::plugins::{
    PluginAction, PluginCommand, PluginIcon, PluginInfo, PluginPlacement, PluginSlot,
};
use minicode_ui::settled::{bounds, click};

const ABOVE: &str = "composer-above";
const ROW: &str = "composer-plugins";
const MORE: &str = "composer-plugins-more";
const PASTE: &str = "composer-plugin-synthetic.paste";
const OPEN: &str = "composer-plugin-synthetic.open";
const URL: &str = "https://example.invalid/plugin";

fn plugin(id: &str) -> PluginInfo {
    let command = |id: &str, icon, action| PluginCommand {
        id: id.into(),
        title: format!("Title {id}"),
        icon,
        action,
    };
    let place = |id: &str| PluginPlacement {
        slot: PluginSlot::ComposerActions,
        command_id: id.into(),
    };
    PluginInfo {
        id: id.into(),
        name: Some(format!("Plugin {id}")),
        version: None,
        description: None,
        badges: Vec::new(),
        commands: vec![
            command("paste", PluginIcon::Clipboard, PluginAction::ComposerPaste),
            command(
                "open",
                PluginIcon::Pen,
                PluginAction::UrlOpen { url: URL.into() },
            ),
        ],
        placements: vec![place("paste"), place("open")],
        settings: Vec::new(),
        digest: "a".repeat(64),
        enabled: true,
        changed: false,
        problem: None,
        last_error: None,
    }
}

fn install(host: &Entity<Host>, plugins: Vec<PluginInfo>, cx: &mut VisualTestContext) {
    let machines = composer(host, cx).read_with(cx, |composer, _| composer.machine.clone());
    cx.update(|_, cx| {
        LocalPlugins::shared(&machines.machines, cx)
            .update(cx, |local, cx| local.set_plugins(plugins, cx))
    });
    cx.run_until_parked();
}

fn text(host: &Entity<Host>, cx: &mut VisualTestContext) -> String {
    composer(host, cx).read_with(cx, |composer, cx| {
        composer.field().read(cx).text().to_owned()
    })
}

#[gpui::test]
fn the_row_comes_and_goes_with_the_plugin_in_a_local_and_a_remote_session(cx: &mut TestAppContext) {
    for machine in [MachineId::local(), MachineId("peer-studio".into())] {
        let (host, cx) = open_on(None, machine.clone(), cx);
        assert!(cx.debug_bounds(ABOVE).is_none());
        install(&host, vec![plugin("synthetic")], cx);
        for id in [ROW, PASTE, OPEN] {
            assert!(cx.debug_bounds(id).is_some(), "{id} on {machine}");
        }
        install(&host, Vec::new(), cx);
        assert!(
            cx.debug_bounds(ABOVE).is_none(),
            "an empty row stays on {machine}"
        );
    }
}

#[gpui::test]
fn the_paste_button_puts_the_clipboard_at_the_cursor_and_returns_to_typing(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    install(&host, vec![plugin("synthetic")], cx);
    composer(&host, cx).update(cx, |composer, cx| {
        composer.set_text("left  right", cx);
        composer
            .field
            .update(cx, |field, cx| field.select_range(5..5, cx));
    });
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("middle".into()));
    click(cx, PASTE);
    assert_eq!(text(&host, cx), "left middle right");
    cx.simulate_input("!");
    assert_eq!(
        text(&host, cx),
        "left middle! right",
        "the field has the focus after the click"
    );
}

#[gpui::test]
fn a_locked_composer_disables_the_paste_button_but_not_the_link(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    install(&host, vec![plugin("synthetic")], cx);
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("refused".into()));
    composer(&host, cx).update(cx, |composer, cx| composer.set_loading(true, cx));
    cx.run_until_parked();
    let pressable = |id: &str, cx: &mut VisualTestContext| {
        minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Id(id.to_owned()),
            Some(minicode_ui::locator::Target::Press),
        )
        .is_some()
    };
    assert!(
        !pressable(PASTE, cx),
        "the button offers a paste that is locked"
    );
    assert!(pressable(OPEN, cx));
    click(cx, PASTE);
    assert_eq!(text(&host, cx), "");
    composer(&host, cx).update(cx, |composer, cx| composer.set_loading(false, cx));
    cx.run_until_parked();
    assert!(pressable(PASTE, cx), "the button returns with the composer");
}

#[gpui::test]
fn the_link_button_opens_the_declared_address(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    install(&host, vec![plugin("synthetic")], cx);
    assert_eq!(cx.opened_url(), None);
    click(cx, OPEN);
    assert_eq!(cx.opened_url().as_deref(), Some(URL));
    assert_eq!(text(&host, cx), "");
}

#[gpui::test]
fn a_queued_message_editor_draws_no_plugin_buttons(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    composer(&host, cx).update(cx, |composer, _| {
        composer.queued_editor = Some(gpui::WeakEntity::new_invalid());
    });
    install(&host, vec![plugin("synthetic")], cx);
    assert!(cx.debug_bounds(ABOVE).is_none());
}

#[gpui::test]
fn many_buttons_fold_into_a_menu_and_never_push_the_badges_out(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    cx.update(|_, cx| {
        cx.set_reduce_motion(true);
        minicode_ui::locator::start_locating(cx);
    });
    host.update(cx, |host, cx| {
        host.width = px(420.);
        cx.notify();
    });
    let mut session = host_session(
        false,
        serde_json::json!({ "cwd": "/work", "branch": "main", "worktreeBase": "main", "blocks": [] }),
    );
    session.attributes = badge_attributes(&[("role", "a-thirty-two-character-badge-001")]);
    composer(&host, cx).update(cx, |composer, cx| composer.follow_session(&session, cx));
    let many = (0..8).map(|index| plugin(&format!("p{index}"))).collect();
    install(&host, many, cx);
    let above = bounds(cx, ABOVE);
    let buttons = bounds(cx, ROW);
    let badges = bounds(cx, BADGES);
    assert!(bounds(cx, WORKSPACE_BUBBLE).right() <= buttons.left());
    assert!(buttons.right() <= badges.left());
    assert_eq!(badges.right(), above.right(), "badges end inside the row");
    assert!(
        bounds(cx, "composer-badge-role").size.width > px(0.),
        "the badge is squeezed out"
    );
    assert!(buttons.size.width <= px(BUTTONS_SHOWN as f32 * 26.));
    let label = |cx: &mut VisualTestContext, id: &str| {
        minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Id(id.into()),
            Some(minicode_ui::locator::Target::Press),
        )
        .expect("the named action")
        .label
    };
    assert_eq!(
        label(cx, "composer-plugin-p0.open"),
        "Title open · Plugin p0"
    );
    assert!(cx.debug_bounds("composer-plugin-p1.paste").is_none());
    click(cx, MORE);
    let items = bounds(cx, "composer-plugins-menu-items");
    assert!(
        items.bottom() <= buttons.top(),
        "the menu covers the composer"
    );
    assert!(cx.debug_bounds("composer-plugins-menu-item-13").is_some());
    assert_eq!(
        label(cx, "composer-plugins-menu-item-1"),
        "Title open · Plugin p1"
    );
    click(cx, "composer-plugins-menu-item-1");
    assert_eq!(cx.opened_url().as_deref(), Some(URL));
    assert!(
        cx.debug_bounds("composer-plugins-menu-items").is_none(),
        "a pick closes the menu"
    );
}

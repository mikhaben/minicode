use super::*;
use gpui::TestAppContext;
use minicode_connection::machines::{MachineId, Machines};
use serde_json::json;

#[gpui::test]
fn the_tools_modal_lift_settles_and_restarts(cx: &mut TestAppContext) {
    let (page, _runtime) = setup(cx, Kind::Skills);
    page.update(cx, |page, cx| {
        let list = serde_json::from_value(json!({"skills":[
            {"name":"test","description":"Test","path":"/synthetic/test/SKILL.md","scope":"project","harnesses":["codex"]}
        ],"truncated":false})).expect("synthetic skill");
        page.skills = Some(merge_catalog(&list));
        page.opened = Some("/synthetic/test/SKILL.md".into());
        page.text = Some(Ok("Test".into()));
        cx.notify();
    });
    crate::objective_editor::tests::assert_owner_lift(page, "settings-tool-dialog", 1., cx);
}

fn setup(cx: &mut TestAppContext, kind: Kind) -> (Entity<Tools>, tokio::runtime::Runtime) {
    cx.update(|cx| crate::settings::appearance::Preferences::default().apply(cx));
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let machines =
        cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
    let page = cx.new(|cx| {
        Tools::new(
            Machine {
                machines,
                id: MachineId::local(),
            },
            kind,
            Some("/synthetic".into()),
            None,
            cx,
        )
    });
    (page, runtime)
}

#[gpui::test]
fn removing_the_open_server_never_retargets_another_server_with_the_same_name(
    cx: &mut TestAppContext,
) {
    let (page, _runtime) = setup(cx, Kind::Mcp);
    page.update(cx, |page, cx| {
        let listing: McpServers = serde_json::from_value(json!({"servers":[
            {"provider":"claude","name":"search","scope":"user","configPath":"/synthetic/one","transport":"stdio","enabled":true},
            {"provider":"claude","name":"search","scope":"project","configPath":"/synthetic/two","transport":"stdio","enabled":true}
        ]})).expect("synthetic MCP list");
        page.opened = Some(mcp_server_key(&listing.servers[0].connection));
        page.servers = Some(listing);
        assert!(page.dialog(cx).is_some());
        page.servers.as_mut().expect("list").servers.remove(0);
        assert!(page.dialog(cx).is_none());
    });
}

#[gpui::test]
fn a_disconnected_skill_list_still_filters_its_last_snapshot(cx: &mut TestAppContext) {
    let (page, _runtime) = setup(cx, Kind::Skills);
    page.update(cx, |page, cx| {
        let list = serde_json::from_value(json!({"skills":[
            {"name":"deploy","description":"Ship safely","path":"/synthetic/deploy/SKILL.md","scope":"user","harnesses":["claude"]},
            {"name":"test","description":"Run checks","path":"/synthetic/test/SKILL.md","scope":"project","harnesses":["codex"]}
        ],"truncated":false})).expect("synthetic skills");
        page.skills = Some(merge_catalog(&list));
        page.error = Some("machine disconnected".into());
        assert!(!super::super::online(&page.machine, cx));
    });
    struct Host(Entity<Tools>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let (_, cx) = cx.add_window_view(|_, _| Host(page.clone()));
    cx.run_until_parked();
    assert!(cx.debug_bounds("skill-row-test").is_some());
    page.update_in(cx, |page, window, cx| {
        use gpui::Focusable;
        window.focus(&page.query.focus_handle(cx), cx);
    });
    cx.simulate_input("safely");
    cx.run_until_parked();
    assert!(cx.debug_bounds("skill-row-deploy").is_some());
    assert!(cx.debug_bounds("skill-row-test").is_none());
}

#[gpui::test]
fn reopening_mcp_keeps_only_that_machines_folder_snapshot(cx: &mut TestAppContext) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let page = cx.new(|cx| Tools::new(fixture.machine.clone(), Kind::Mcp, None, None, cx));
    crate::settings::flow_tests::until(cx, "MCP snapshot arrives", |cx| {
        page.read(cx).servers.is_some()
    });
    let expected = page.read_with(cx, |page, _| {
        serde_json::to_value(page.servers.as_ref().expect("snapshot")).expect("snapshot value")
    });
    drop(page);
    let cached = cx.new(|cx| Tools::new(fixture.machine.clone(), Kind::Mcp, None, None, cx));
    assert_eq!(
        cached.read_with(cx, |page, _| serde_json::to_value(
            page.servers
                .as_ref()
                .expect("cached snapshot before resubscription")
        )
        .expect("snapshot value")),
        expected
    );
    let other = cx.new(|cx| {
        Tools::new(
            fixture.machine.clone(),
            Kind::Mcp,
            Some("/synthetic/other".into()),
            None,
            cx,
        )
    });
    assert!(
        other.read_with(cx, |page, _| page.servers.is_none()),
        "a different folder must not show the first folder's servers"
    );
    let mut other_machine = fixture.machine.clone();
    other_machine.id = MachineId("different-machine".into());
    let other = cx.new(|cx| Tools::new(other_machine, Kind::Mcp, None, None, cx));
    assert!(
        other.read_with(cx, |page, _| page.servers.is_none()),
        "a different machine must not inherit a matching path"
    );
}

#[gpui::test]
fn mcp_status_uses_reacts_eighteen_point_neutral_badge(cx: &mut TestAppContext) {
    let (page, _runtime) = setup(cx, Kind::Mcp);
    page.update(cx, |page, _| {
        page.servers = Some(serde_json::from_value(json!({"servers":[
            {"provider":"codex","name":"reference","scope":"user","configPath":"/synthetic/config","transport":"http","enabled":true}
        ]})).expect("synthetic MCP server"));
    });
    struct Host(Entity<Tools>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().root_type().size_full().child(self.0.clone())
        }
    }
    let (_, cx) = cx.add_window_view(|_, _| Host(page));
    cx.run_until_parked();
    let found = cx.update(|window, cx| {
        window.painted_quads().iter().any(|quad| {
            quad.background.as_solid() == Some(minicode_ui::theme(cx).fill_hover)
                && (quad.bounds.size.height.0 / window.scale_factor() - 18.).abs() < 0.01
        })
    });
    assert!(
        found,
        "Enabled must have the shared neutral status-badge fill and height"
    );
}

#[gpui::test]
fn mcp_visible_filters_and_each_server_open_the_selected_provider_and_detail(
    cx: &mut TestAppContext,
) {
    use crate::settings::view::control_tests::click;
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Tools::new(
            fixture.machine.clone(),
            Kind::Mcp,
            Some("/Users/demo/code/minicode".into()),
            None,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(px(960.), px(860.)));
    cx.simulate_a11y_activation();
    crate::settings::flow_tests::until(cx, "MCP servers loaded", |cx| {
        page.read(cx).servers.is_some()
    });
    click(cx, "Refresh MCP servers");
    crate::settings::flow_tests::until(cx, "MCP refresh sent", |_| {
        !fixture.calls("mcp.refresh").is_empty()
    });
    crate::settings::flow_tests::until(cx, "MCP refresh finished", |cx| !page.read(cx).refreshing);
    for (label, provider) in [
        ("Claude Code", "claude"),
        ("Codex", "codex"),
        ("OpenCode", "opencode"),
        ("All", "all"),
    ] {
        click(cx, label);
        assert_eq!(
            page.read_with(cx, |page, _| page.provider.clone()),
            provider
        );
    }
    let servers = page.read_with(cx, |page, _| {
        page.servers.as_ref().expect("servers").servers.clone()
    });
    for server in servers {
        minicode_launch::testing::render_frame(cx);
        let control = cx
            .update(|window, _| {
                minicode_ui::a11y::Tree::read(window)
                    .expect("reader")
                    .controls()
            })
            .into_iter()
            .find(|control| {
                control.role == "Button"
                    && control
                        .name
                        .starts_with(&format!("{},", server.connection.name))
            })
            .expect("server row");
        click(cx, &control.name);
        assert_eq!(
            page.read_with(cx, |page, _| page.opened.clone()),
            Some(mcp_server_key(&server.connection))
        );
        cx.simulate_keystrokes("escape");
        assert!(page.read_with(cx, |page, _| page.opened.is_none()));
    }
}

pub(crate) fn many_skills(count: usize) -> SkillCatalog {
    let skills: Vec<serde_json::Value> = (0..count)
        .map(|index| {
            json!({"name": format!("skill-{index:03}"), "description": format!("Does part {index} of the work"),
                   "path": format!("/synthetic/skills/{index:03}/SKILL.md"),
                   "scope": if index % 2 == 0 { "user" } else { "project" }, "harnesses": ["claude", "codex"]})
        })
        .collect();
    merge_catalog(
        &serde_json::from_value(json!({ "skills": skills, "truncated": false }))
            .expect("synthetic skills"),
    )
}

struct SkillsHost(Entity<Tools>);

impl Render for SkillsHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_key_down(minicode_ui::focus::traverse)
            .child(self.0.clone())
    }
}

#[gpui::test]
fn three_hundred_skills_are_short_rows(cx: &mut TestAppContext) {
    let (page, _runtime) = setup(cx, Kind::Skills);
    page.update(cx, |page, cx| {
        page.skills = Some(many_skills(300));
        cx.notify();
    });
    let (_, cx) = cx.add_window_view(|_, _| SkillsHost(page.clone()));
    cx.simulate_resize(gpui::size(px(900.), px(700.)));
    cx.run_until_parked();
    let rows = page.read_with(cx, |page, _| page.listed.state().item_count());
    assert!(rows > 300, "a row per skill, not one page subtree: {rows}");
    for item_ix in (0..rows).step_by(29) {
        page.update(cx, |page, _| {
            page.listed.state().scroll_to(gpui::ListOffset {
                item_ix,
                offset_in_item: px(0.),
            })
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let tall = page.read_with(cx, |page, _| page.listed.record_tall_rows());
        assert_eq!(tall, 0, "a skills row from {item_ix} outgrew the page");
    }
}

#[gpui::test]
fn tab_walks_the_drawn_skills_and_reveals_the_focused_one(cx: &mut TestAppContext) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let page = cx.new(|cx| Tools::new(fixture.machine.clone(), Kind::Skills, None, None, cx));
    let (_, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        SkillsHost(page.clone())
    });
    cx.simulate_resize(gpui::size(px(900.), px(700.)));
    crate::settings::flow_tests::until(cx, "the machine is online", |cx| {
        super::super::online(&page.read(cx).machine, cx)
    });
    page.update(cx, |page, cx| {
        page._feed = None;
        page.skills = Some(many_skills(300));
        cx.notify();
    });
    cx.run_until_parked();
    page.update_in(cx, |page, window, cx| {
        use gpui::Focusable;
        window.focus(&page.query.focus_handle(cx), cx);
    });
    for _ in 0..40 {
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    page.read_with(cx, |page, _| {
        let focused = page.listed.focused_row().expect("Tab reached a skill row");
        assert!(focused > 30, "Tab walked down the skills to row {focused}");
        let state = page.listed.state();
        let shown = state
            .bounds_for_item(focused)
            .expect("the focused skill is drawn");
        let viewport = state.viewport_bounds();
        assert!(
            shown.top() >= viewport.top() && shown.bottom() <= viewport.bottom(),
            "the focused skill {focused} is revealed: {shown:?} in {viewport:?}"
        );
    });
}

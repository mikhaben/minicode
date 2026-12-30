use gpui::{TestAppContext, point, px};
use minicode_app_client::rules::navigator::SessionSort;

use super::*;
use crate::workspace::narrow::tests::{listed, open, open_explorer};

fn paths(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

struct ArchiveHost(gpui::Entity<Workspace>);
impl gpui::Render for ArchiveHost {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        self.0.clone()
    }
}

#[gpui::test]
fn archiving_from_the_project_menu_closes_only_that_projects_tabs(cx: &mut TestAppContext) {
    use crate::settings::flow_tests::{Fixture, until};
    let fixture = Fixture::new(cx);
    cx.update(|cx| {
        cx.set_global(minicode_files::desktop_os::DesktopOs {
            copy_file: std::sync::Arc::new(|_| Ok(())),
            list_editors: std::sync::Arc::new(Vec::new),
            open_editor: std::sync::Arc::new(|_, _| Ok(())),
        })
    });
    let workspace = fixture.workspace().clone();
    until(cx, "two projects with sessions", |cx| {
        workspace
            .read(cx)
            .sessions
            .projects()
            .iter()
            .filter(|project| !project.rows.is_empty())
            .count()
            >= 2
    });
    let projects = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .projects()
            .iter()
            .filter(|project| !project.rows.is_empty())
            .take(2)
            .map(|project| (project.cwd.clone(), project.rows[0].id.clone()))
            .collect::<Vec<_>>()
    });
    let (_, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        ArchiveHost(workspace.clone())
    });
    cx.simulate_a11y_activation();
    for (_, id) in &projects {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_id(id, window, cx);
        });
    }
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_project_menu(&projects[0].0, point(px(180.), px(150.)), window, cx)
    });
    crate::settings::view::control_tests::click(cx, "Archive");
    until(cx, "archive request sent", |_| {
        fixture
            .calls("projects.update")
            .iter()
            .any(|call| call["params"]["archived"] == true)
    });
    until(cx, "project archived", |cx| {
        !workspace
            .read(cx)
            .listed_projects()
            .iter()
            .any(|project| project.cwd == projects[0].0)
    });
    until(cx, "archive closes project tabs", |cx| {
        workspace
            .read(cx)
            .decks
            .session_tab(&projects[0].1)
            .is_none()
    });
    assert!(workspace.read_with(cx, |workspace, _| {
        workspace.decks.session_tab(&projects[1].1).is_some()
    }));
    assert!(
        fixture
            .calls("projects.update")
            .iter()
            .any(|call| call["params"]["archived"] == true)
    );
}

#[test]
fn stored_groups_drop_bad_entries_and_keep_one_colour() {
    let groups = read_groups(Some(
        r##"[{"id":"a","name":" Work ","colorIndex":2,"customColor":"#ABCDEF","mascot":"nope"},
             {"id":"a","name":"Again"},{"id":"","name":"x"},{"id":"b","name":"  "},
             {"id":"c","name":"Side","collapsed":true,"colorIndex":99}]"##,
    ));
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].name, "Work");
    assert_eq!(groups[0].custom_color.as_deref(), Some("#abcdef"));
    assert_eq!(groups[0].color_index, None);
    assert_eq!(groups[0].mascot, None);
    assert!(groups[1].collapsed && groups[1].color_index.is_none());
    assert!(read_groups(Some("{}")).is_empty() && read_groups(Some("garbage")).is_empty());
    let assignments = read_assignments(
        Some(r#"{"/w/one":"a","/w/two":"gone","":"a","/w/three":3}"#),
        &groups,
    );
    assert_eq!(
        assignments.into_iter().collect::<Vec<_>>(),
        [("/w/one".to_string(), "a".to_string())]
    );
    assert_eq!(
        read_paths(Some(r#"["/w/a/","/w/a","",7,"/w/b"]"#)),
        paths(&["/w/a", "/w/b"])
    );
}

#[test]
fn the_rail_keeps_its_saved_order_appends_newcomers_and_splits_pins() {
    let projects = paths(&["/w/new", "/w/a", "/w/b", "/", "/Apps/X.app/y"]);
    let sections = rail_sections(
        &projects,
        &paths(&["/w/b", "/w/gone", "/w/a"]),
        &paths(&["/w/a/"]),
    );
    assert_eq!(sections.pinned, paths(&["/w/a"]));
    assert_eq!(sections.projects, paths(&["/w/b", "/w/new"]));
    assert_eq!(
        sync_order(&paths(&["/w/b", "/w/b/"]), &paths(&["/w/a", "/w/b"])),
        paths(&["/w/b", "/w/a"])
    );
    let groups = read_groups(Some(r#"[{"id":"g","name":"G"}]"#));
    let assignments = BTreeMap::from([("/w/new".to_string(), "g".to_string())]);
    let (ungrouped, by_group) = grouped(&sections.projects, &groups, &assignments);
    assert_eq!(ungrouped, [&"/w/b".to_string()]);
    assert_eq!(by_group, [vec![&"/w/new".to_string()]]);
    assert_eq!(
        toggled_pin(&paths(&["/w/a"]), "/w/a/"),
        Vec::<String>::new()
    );
    assert_eq!(
        toggled_pin(&paths(&["/w/a"]), "/w/b/"),
        paths(&["/w/a", "/w/b"])
    );
    assert_eq!(
        reorder_subset(&paths(&["/a", "/x", "/b"]), &paths(&["/b", "/a"])),
        paths(&["/b", "/x", "/a"])
    );
}

#[test]
fn a_new_group_gets_the_first_free_name() {
    let named = |names: &[&str]| {
        names
            .iter()
            .map(|name| ProjectGroup {
                id: name.to_string(),
                name: name.to_string(),
                collapsed: false,
                color_index: None,
                custom_color: None,
                mascot: None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(next_group_name(&[]), "New group");
    assert_eq!(
        next_group_name(&named(&["new GROUP", "New group 2"])),
        "New group 3"
    );
}

#[gpui::test]
fn projects_pin_group_rename_and_ungroup_from_their_menus_and_persist(cx: &mut TestAppContext) {
    let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = opened.clone();
    cx.update(|cx| {
        cx.set_global(minicode_files::desktop_os::DesktopOs {
            copy_file: std::sync::Arc::new(|_| Ok(())),
            list_editors: std::sync::Arc::new(|| {
                vec![minicode_platform::external_editor::ExternalEditor {
                    id: "zed",
                    name: "Zed",
                }]
            }),
            open_editor: std::sync::Arc::new(move |id, folder| {
                seen.lock()
                    .expect("opened editors")
                    .push((id.to_owned(), folder.to_path_buf()));
                Ok(())
            }),
        });
    });
    let (workspace, cx, data) = open_explorer(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    cx.run_until_parked();
    let model = |cx: &mut gpui::VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| workspace.rail_model(cx))
    };
    let shown = model(cx);
    assert_eq!(
        shown
            .projects
            .iter()
            .map(|project| project.path.as_str())
            .collect::<Vec<_>>(),
        ["/work/p"]
    );
    assert!(shown.all_selected);
    let row = cx
        .debug_bounds("rail-project-/work/p")
        .expect("the project row")
        .center();
    cx.simulate_click(row, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(model(cx).projects[0].selected);
    assert_eq!(listed(&workspace, cx), ["Plan the trip", "Weekly sync"]);
    cx.simulate_event(gpui::MouseDownEvent {
        position: row,
        modifiers: gpui::Modifiers::none(),
        button: gpui::MouseButton::Right,
        click_count: 1,
        first_mouse: false,
    });
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |workspace, _| matches!(
        workspace.projects_ui.menu,
        Some(RailMenu::Project { .. })
    )));
    let actions = workspace.read_with(cx, |workspace, _| {
        workspace
            .projects_ui
            .actions
            .clone()
            .expect("the project actions")
    });
    assert_eq!(
        actions.read_with(cx, |actions, _| actions.editors().cloned()),
        Some(minicode_files::project_menu::Editors::Found(vec![
            minicode_platform::external_editor::ExternalEditor {
                id: "zed",
                name: "Zed",
            }
        ]))
    );
    actions.update(cx, |actions, cx| {
        actions.pick(ProjectPick::Editor("zed".into()), None, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        *opened.lock().expect("opened editors"),
        [("zed".to_owned(), std::path::PathBuf::from("/work/p"))]
    );
    workspace.update(cx, |workspace, cx| {
        workspace.toggle_project_pin("/work/p", cx)
    });
    assert_eq!(model(cx).pinned.len(), 1);
    workspace.update(cx, |workspace, cx| {
        workspace.toggle_project_pin("/work/p", cx);
        workspace.create_project_group(Some("/work/p"), point(px(10.), px(10.)), cx);
    });
    let grouped = model(cx);
    assert_eq!(grouped.groups.len(), 1);
    assert_eq!(grouped.groups[0].name, NEW_GROUP);
    assert_eq!(grouped.groups[0].projects[0].path, "/work/p");
    let id = grouped.groups[0].id.clone();
    assert!(workspace.read_with(cx, |workspace, _| matches!(
        &workspace.projects_ui.menu,
        Some(RailMenu::Group { id: open, .. }) if *open == id
    )));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.start_group_rename(&id, window, cx)
    });
    let field = workspace.read_with(cx, |workspace, _| {
        workspace
            .projects_ui
            .renaming
            .as_ref()
            .expect("renaming")
            .field
            .clone()
    });
    field.update(cx, |field, cx| field.set_text("  Clients ", cx));
    workspace.update(cx, |workspace, cx| workspace.finish_group_rename(true, cx));
    workspace.update(cx, |workspace, cx| {
        workspace.set_project_group_color(&id, 3, cx)
    });
    let stored = DeviceSettings::load(data.path());
    let reloaded = ProjectRail::load(&stored);
    assert_eq!(reloaded.groups[0].name, "Clients");
    assert_eq!(reloaded.groups[0].color_index, Some(3));
    assert_eq!(reloaded.group_of("/work/p"), Some(id.as_str()));
    assert_eq!(reloaded.selected, "/work/p");
    workspace.update(cx, |workspace, cx| workspace.delete_project_group(&id, cx));
    let left = model(cx);
    assert!(left.groups.is_empty());
    assert_eq!(left.projects.len(), 1);
    assert!(
        ProjectRail::load(&DeviceSettings::load(data.path()))
            .assignments
            .is_empty()
    );
}

const PICKED: u32 = 0x12ab34;

#[gpui::test]
fn escape_cancels_a_project_reorder_even_when_the_mouse_is_released_over_another_row(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, data) = open_explorer(cx);
    cx.update(|window, _| window.activate_window());
    workspace.update(cx, |workspace, cx| {
        workspace.sessions.set_projects(
            None,
            ["p", "q", "r"]
                .map(|id| crate::sessions::ProjectRef {
                    id: id.into(),
                    cwd: format!("/work/{id}"),
                    listed: true,
                    look: crate::sessions::ProjectLook::default(),
                })
                .to_vec(),
        );
        workspace.set_session_sort(SessionSort::Project, cx);
    });
    cx.run_until_parked();
    let from = cx
        .debug_bounds("rail-project-/work/r")
        .expect("source")
        .center();
    let to = cx
        .debug_bounds("rail-project-/work/p")
        .expect("destination")
        .center()
        - point(px(0.), px(4.));
    let none = gpui::Modifiers::none();
    let left = gpui::MouseButton::Left;
    cx.simulate_mouse_down(from, left, none);
    cx.simulate_mouse_move(from + point(px(20.), px(0.)), Some(left), none);
    cx.simulate_mouse_move(to, Some(left), none);
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(to, left, none);
    cx.run_until_parked();
    let shown = workspace.read_with(cx, |workspace, cx| {
        workspace
            .rail_model(cx)
            .projects
            .into_iter()
            .map(|project| project.path)
            .collect::<Vec<_>>()
    });
    assert_eq!(shown, paths(&["/work/p", "/work/q", "/work/r"]));
    let saved = ProjectRail::load(&DeviceSettings::load(data.path()));
    assert_eq!(
        rail_sections(
            &paths(&["/work/p", "/work/q", "/work/r"]),
            &saved.order,
            &saved.pinned
        )
        .projects,
        shown
    );
}

#[gpui::test]
fn dragging_projects_from_machine_order_and_pinning_survive_restart(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open_explorer(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.sessions.set_projects(
            None,
            ["p", "q", "r"]
                .map(|id| crate::sessions::ProjectRef {
                    id: id.into(),
                    cwd: format!("/work/{id}"),
                    listed: true,
                    look: crate::sessions::ProjectLook::default(),
                })
                .to_vec(),
        );
        workspace.set_session_sort(SessionSort::Project, cx);
    });
    cx.run_until_parked();
    let order = |cx: &mut gpui::VisualTestContext| {
        workspace.read_with(cx, |workspace, cx| {
            workspace
                .rail_model(cx)
                .projects
                .into_iter()
                .map(|p| p.path)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(order(cx), paths(&["/work/p", "/work/q", "/work/r"]));
    let from = cx
        .debug_bounds("rail-project-/work/r")
        .expect("source")
        .center();
    let to = cx
        .debug_bounds("rail-project-/work/p")
        .expect("target")
        .center()
        - point(px(0.), px(4.));
    let none = gpui::Modifiers::none();
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, none);
    cx.simulate_mouse_move(
        from + point(px(20.), px(0.)),
        Some(gpui::MouseButton::Left),
        none,
    );
    cx.simulate_mouse_move(to, Some(gpui::MouseButton::Left), none);
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, none);
    cx.run_until_parked();
    assert_eq!(order(cx), paths(&["/work/r", "/work/p", "/work/q"]));
    workspace.update(cx, |workspace, cx| {
        workspace.toggle_project_pin("/work/q", cx)
    });
    let reloaded = ProjectRail::load(&DeviceSettings::load(data.path()));
    let sections = rail_sections(
        &paths(&["/work/p", "/work/q", "/work/r"]),
        &reloaded.order,
        &reloaded.pinned,
    );
    assert_eq!(sections.pinned, paths(&["/work/q"]));
    assert_eq!(sections.projects, paths(&["/work/r", "/work/p"]));
}

fn rail_top(path: &'static str, cx: &mut gpui::VisualTestContext) -> f32 {
    f32::from(cx.debug_bounds(path).expect(path).top())
}

fn filled(path: &'static str, cx: &mut gpui::VisualTestContext) -> bool {
    let bounds = cx.debug_bounds(path).expect(path);
    cx.update(|window, cx| {
        let fill = minicode_ui::theme(cx).fill_subtle;
        let scale = window.scale_factor();
        let inset = f32::from(minicode_ui::row_fill::ROW_FILL_INSET);
        window.painted_quads().iter().any(|quad| {
            (quad.bounds.origin.y.0 / scale - f32::from(bounds.top()) - inset).abs() < 0.5
                && (quad.bounds.size.height.0 / scale - f32::from(bounds.size.height) + 2. * inset)
                    .abs()
                    < 0.5
                && quad.background.as_solid() == Some(fill)
        })
    })
}

#[gpui::test]
fn a_dragged_project_follows_the_pointer_while_the_row_it_passes_slides_and_both_rest_after_the_drop(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = open_explorer(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.sessions.set_projects(
            None,
            ["p", "q", "r"]
                .map(|id| crate::sessions::ProjectRef {
                    id: id.into(),
                    cwd: format!("/work/{id}"),
                    listed: true,
                    look: crate::sessions::ProjectLook::default(),
                })
                .to_vec(),
        );
        workspace.set_session_sort(SessionSort::Project, cx);
    });
    cx.run_until_parked();
    let (q, r) = ("rail-project-/work/q", "rail-project-/work/r");
    let (q_rest, r_rest) = (rail_top(q, cx), rail_top(r, cx));
    let row = r_rest - q_rest;
    assert!(row > 0., "q {q_rest}, r {r_rest}");
    let from = cx.debug_bounds(r).expect("source").center();
    let none = gpui::Modifiers::none();
    let left = Some(gpui::MouseButton::Left);
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, none);
    cx.simulate_mouse_move(from + point(px(0.), px(-4.)), left, none);
    let lift = -(row * 0.75);
    cx.simulate_mouse_move(from + point(px(0.), px(lift)), left, none);
    cx.run_until_parked();
    assert!(
        (rail_top(r, cx) - (r_rest + lift)).abs() < 0.5,
        "the dragged row sits under the pointer: {} vs {}",
        rail_top(r, cx),
        r_rest + lift
    );
    assert!(filled(r, cx), "the dragged row takes the subtle fill");
    let sort = minicode_ui::reorder::MAKE_ROOM;
    let started = rail_top(q, cx);
    assert!((started - q_rest).abs() < 0.5, "q jumped to {started}");
    cx.executor().advance_clock(sort.duration / 4);
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    let quarter = rail_top(q, cx) - q_rest;
    let eased = row * sort.ease.at(0.25);
    assert!(
        quarter > 0.5 && quarter < row - 0.5 && (quarter - eased).abs() < row * 0.2,
        "a quarter in, q moved {quarter} of {row}, the curve says {eased}"
    );
    cx.executor().advance_clock(sort.duration);
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    assert!(
        (rail_top(q, cx) - r_rest).abs() < 0.5,
        "q made room in r's slot: {} vs {r_rest}",
        rail_top(q, cx)
    );
    cx.simulate_mouse_up(
        from + point(px(0.), px(lift)),
        gpui::MouseButton::Left,
        none,
    );
    cx.run_until_parked();
    assert!(
        (rail_top(r, cx) - (r_rest + lift)).abs() < 0.5,
        "the dropped row starts settling from where it was held: {}",
        rail_top(r, cx)
    );
    cx.executor().advance_clock(sort.duration);
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    let order = workspace.read_with(cx, |workspace, cx| {
        workspace
            .rail_model(cx)
            .projects
            .into_iter()
            .map(|p| p.path)
            .collect::<Vec<_>>()
    });
    assert_eq!(order, paths(&["/work/p", "/work/r", "/work/q"]));
    assert!(
        (rail_top(r, cx) - q_rest).abs() < 0.5,
        "r rests in q's slot"
    );
    assert!(
        (rail_top(q, cx) - r_rest).abs() < 0.5,
        "q rests in r's slot"
    );
    assert!(
        filled(r, cx),
        "the dropped row stays hovered under the pointer"
    );
    cx.simulate_mouse_move(point(px(900.), px(500.)), None, none);
    cx.run_until_parked();
    assert!(!filled(r, cx), "the hover fill leaves with the pointer");
}

fn group_for_p(workspace: &Entity<Workspace>, cx: &mut gpui::VisualTestContext) -> String {
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx);
        workspace.create_project_group(Some("/work/p"), point(px(10.), px(10.)), cx);
        workspace.projects.groups[0].id.clone()
    })
}

#[gpui::test]
fn a_groups_custom_swatch_opens_the_picker_and_a_picked_colour_replaces_the_palette_one(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, data) = open(cx);
    let id = group_for_p(&workspace, cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_project_group_color(&id, 3, cx);
        workspace.open_group_menu(&id, point(px(40.), px(40.)), cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("custom-accent-picker").is_none());
    let custom = cx
        .debug_bounds("swatch-custom")
        .expect("the custom colour swatch")
        .center();
    cx.simulate_click(custom, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("custom-accent-picker").is_some());
    let picker = workspace.read_with(cx, |workspace, _| {
        workspace.group_colour_picker(&id).expect("the open picker")
    });
    picker.update(cx, |_, cx| {
        cx.emit(crate::settings::color_picker::Picked(PICKED))
    });
    cx.run_until_parked();
    let picked = format!("#{PICKED:06x}");
    let live = workspace.read_with(cx, |workspace, _| workspace.projects.groups[0].clone());
    assert_eq!(
        (live.color_index, live.custom_color.as_deref()),
        (None, Some(picked.as_str()))
    );
    let reloaded = ProjectRail::load(&DeviceSettings::load(data.path()));
    assert_eq!(
        reloaded.groups[0].custom_color.as_deref(),
        Some(picked.as_str())
    );
    assert_eq!(reloaded.groups[0].color_index, None);
}

#[gpui::test]
fn a_project_menu_carries_its_appearance_and_background_opens_the_dialog(cx: &mut TestAppContext) {
    use crate::settings::flow_tests::{Fixture, until};

    let fixture = Fixture::new(cx);
    cx.update(|cx| {
        cx.set_global(minicode_files::desktop_os::DesktopOs {
            copy_file: std::sync::Arc::new(|_| Ok(())),
            list_editors: std::sync::Arc::new(Vec::new),
            open_editor: std::sync::Arc::new(|_, _| Ok(())),
        })
    });
    let workspace = fixture.workspace().clone();
    until(cx, "a project with sessions", |cx| {
        workspace
            .read(cx)
            .sessions
            .projects()
            .iter()
            .any(|project| !project.rows.is_empty())
    });
    let path = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .projects()
            .iter()
            .find(|project| !project.rows.is_empty())
            .expect("listed project")
            .cwd
            .clone()
    });
    let (_, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        ArchiveHost(workspace.clone())
    });
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx);
    });
    cx.simulate_resize(gpui::size(gpui::px(1100.), gpui::px(1000.)));
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_project_menu(
            &path,
            gpui::point(gpui::px(220.), gpui::px(140.)),
            window,
            cx,
        )
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("project-appearance-controls").is_some());
    let appearance = cx
        .debug_bounds("project-rail-menu-item-0")
        .expect("Appearance submenu");
    cx.simulate_mouse_move(appearance.center(), None, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("project-rail-menu-submenu-0-items")
            .is_some()
    );
    assert!(cx.debug_bounds("choose-project-logo").is_some());
    assert!(cx.debug_bounds("project-icon-0").is_some());
    assert!(cx.debug_bounds("project-mascot-0").is_some());
    assert!(
        cx.debug_bounds("swatch-custom").is_some(),
        "None keeps its colour picker"
    );
    let faults = fixture.faults();
    faults.send(serde_json::json!({ "action": "hold", "method": "projects.update" }));
    let icon = cx
        .debug_bounds("project-icon-0")
        .expect("icon choice")
        .center();
    cx.simulate_mouse_move(icon, None, gpui::Modifiers::none());
    cx.simulate_click(icon, gpui::Modifiers::none());
    until(cx, "icon update sent", |_| {
        !fixture.calls("projects.update").is_empty()
    });
    assert!(
        cx.debug_bounds("swatch-custom").is_some(),
        "Icon exposes colour while its update is pending"
    );
    faults.send(serde_json::json!({ "action": "release", "method": "projects.update" }));
    until(cx, "icon update persists", |cx| {
        workspace
            .read(cx)
            .sessions
            .projects()
            .iter()
            .any(|project| {
                project.cwd == path
                    && project.look.identity
                        == Some(
                            minicode_connection::minicode_protocol::sessions::ProjectIdentity::Icon,
                        )
            })
    });
    assert!(cx.debug_bounds("swatch-custom").is_some());
    let background = cx
        .debug_bounds("project-rail-menu-item-1")
        .expect("the background action")
        .center();
    cx.simulate_click(background, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |workspace, _| workspace.projects_ui.menu.is_none()));
    assert!(cx.debug_bounds("project-background-panel").is_some());
}

#[gpui::test]
fn the_project_options_button_is_a_named_button_that_opens_the_project_menu(
    cx: &mut TestAppContext,
) {
    use minicode_ui::locator::{Find, Target};
    cx.update(|cx| {
        minicode_ui::locator::start_locating(cx);
        cx.set_global(minicode_files::desktop_os::DesktopOs {
            copy_file: std::sync::Arc::new(|_| Ok(())),
            list_editors: std::sync::Arc::new(Vec::new),
            open_editor: std::sync::Arc::new(|_, _| Ok(())),
        });
    });
    let (workspace, cx, _data) = open_explorer(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    cx.simulate_a11y_activation();
    cx.run_until_parked();
    let row = cx
        .debug_bounds("rail-project-/work/p")
        .expect("the project row")
        .center();
    cx.simulate_mouse_move(row, None, gpui::Modifiers::none());
    cx.run_until_parked();
    let options = minicode_launch::testing::locate(
        cx,
        &Find::Id("options-/work/p".into()),
        Some(Target::Press),
    )
    .expect("the hovered row draws its options button");
    let buttons = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the reader tree")
        .controls()
        .into_iter()
        .filter(|control| control.role == "Button")
        .map(|control| control.name)
        .collect::<Vec<_>>();
    assert!(
        buttons.iter().any(|name| name == "Project options"),
        "a named button, which GPUI draws with the pointing hand: {buttons:?}"
    );
    cx.simulate_click(options.bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, cx| {
        assert!(matches!(
            &workspace.projects_ui.menu,
            Some(RailMenu::Project { path, .. }) if path == "/work/p"
        ));
        assert!(
            workspace.rail_model(cx).all_selected,
            "the click opens the menu without choosing the project"
        );
    });
}

#[gpui::test]
fn a_saved_project_logo_shows_on_its_rail_card_only_while_the_identity_is_logo(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, data) = open(cx);
    cx.update(|_, cx| crate::settings::runtime::init(data.path(), cx));
    crate::workspace::narrow::tests::explorer_window(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    cx.run_until_parked();
    let source = data.path().join("logo.png");
    std::fs::write(&source, b"\x89PNG\r\n\x1a\n").expect("a synthetic logo");
    cx.update(|_, cx| crate::project_appearance::logos::seed("/work/p", source, cx));
    let logo_on_card = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let card = cx
            .debug_bounds("rail-project-/work/p")
            .expect("the project card");
        cx.debug_bounds("project-mark-logo")
            .is_some_and(|logo| card.contains(&logo.center()))
    };
    assert!(
        !logo_on_card(cx),
        "a project without an identity draws no mark, even with a saved logo"
    );
    workspace.update(cx, |workspace, _| {
        workspace.sessions.set_projects(
            None,
            vec![crate::sessions::ProjectRef {
                id: "p".into(),
                cwd: "/work/p".into(),
                listed: true,
                look: crate::sessions::ProjectLook {
                    identity: Some(
                        minicode_connection::minicode_protocol::sessions::ProjectIdentity::Logo,
                    ),
                    ..Default::default()
                },
            }],
        );
    });
    assert!(logo_on_card(cx), "the card draws the saved logo");
}

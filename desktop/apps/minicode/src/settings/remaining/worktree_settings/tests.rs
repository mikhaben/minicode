use super::*;
use crate::settings::flow_tests::{Fixture, until};
use gpui::{FocusHandle, InteractiveElement, TestAppContext, px};
use minicode_ui::locator::{Find, Target};

struct Host {
    page: Entity<WorktreesPage>,
    focus: FocusHandle,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(minicode_ui::focus::traverse)
            .child(self.page.clone())
    }
}

#[gpui::test]
fn project_worktrees_hold_the_picker_create_and_refresh_in_one_header_row(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let (page, cx) = cx.add_window_view(|_, cx| {
        WorktreeSettings::new(fixture.machine.clone(), String::new(), false, cx)
    });
    cx.simulate_resize(gpui::size(px(1440.), px(1600.)));
    until(cx, "worktrees load", |cx| {
        page.read(cx).worktrees.read(cx).data().is_some()
    });
    let centre = |cx: &mut gpui::VisualTestContext, id: &str| {
        minicode_launch::testing::locate(cx, &Find::Id(id.into()), Some(Target::Press))
            .unwrap_or_else(|| panic!("{id} in Project worktrees"))
            .bounds
            .center()
            .y
    };
    let create = centre(cx, "worktrees-create");
    for id in ["project-picker", "worktrees-refresh"] {
        let other = centre(cx, id);
        assert!(
            (other - create).abs() < px(1.),
            "{id} centre {other:?} is not on Create worktree's header row at {create:?}"
        );
    }
}

#[gpui::test]
fn an_archived_remote_project_can_be_picked_and_routes_worktrees_to_its_owner(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{
        ProjectUpdateParams, ProjectsList, ProjectsListParams, ProjectsUpdate,
    };
    let fixture = Fixture::new(cx);
    let faults = fixture.faults();
    let project = faults
        .call::<ProjectsList>(ProjectsListParams { app: None })
        .remove(0);
    faults.call::<ProjectsUpdate>(ProjectUpdateParams {
        project_id: project.id,
        archived: Some(true),
        ..Default::default()
    });
    let remote = cx
        .update(|cx| fixture.machine.bridged("mock-remote", cx))
        .expect("an SSH machine");
    let page = cx.new(|cx| {
        WorktreesPage::new(
            fixture.machine.clone(),
            String::new(),
            true,
            crate::project_picker::worktree_picker,
            cx,
        )
    });
    page.update(cx, |page, cx| {
        page.set_machines(vec![fixture.machine.clone(), remote.clone()], cx)
    });
    until(cx, "all machine project choices", |cx| {
        page.read(cx)
            .project_sources()
            .keys()
            .any(|key| key.starts_with("remote://"))
    });
    let (key, cwd) = page.read_with(cx, |page, _| {
        page.project_sources()
            .iter()
            .find(|(_, (machine, _))| machine.id == remote.id)
            .map(|(key, (_, cwd))| (key.clone(), cwd.clone()))
            .expect("remote project")
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Host {
            page: page.clone(),
            focus: cx.focus_handle(),
        }
    });
    cx.simulate_a11y_activation();
    minicode_app_core::testing::controls::press(cx, "project-picker");
    minicode_launch::testing::render_frame(cx);
    let archived_label = minicode_app_client::rules::paths::project_name(&project.cwd);
    assert!(
        cx.update(|window, _| minicode_ui::a11y::Tree::read(window)
            .expect("reader")
            .controls())
            .iter()
            .any(|control| control.role == "Button" && control.name == archived_label),
        "archived projects remain available in the worktree picker"
    );
    let label = minicode_app_client::rules::paths::project_name(&cwd);
    let rows = cx
        .update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("reader")
                .measurements()
        })
        .into_iter()
        .filter(|control| control.control.name == label && control.control.role == "Button")
        .collect::<Vec<_>>();
    assert!(!rows.is_empty(), "remote project is visible: {key}");
    let row = rows.last().expect("remote project row");
    cx.simulate_click(
        gpui::point(
            px((row.bounds[0] + row.bounds[2] / 2.) as f32),
            px((row.bounds[1] + row.bounds[3] / 2.) as f32),
        ),
        gpui::Modifiers::none(),
    );
    until(cx, "worktree request uses remote owner", |_| {
        fixture
            .calls("worktrees.project")
            .iter()
            .any(|call| call["env"] == "mock-remote" && call["params"]["cwd"] == cwd)
    });
    assert_eq!(
        page.read_with(cx, |page, _| page.machine().id.clone()),
        remote.id
    );
}

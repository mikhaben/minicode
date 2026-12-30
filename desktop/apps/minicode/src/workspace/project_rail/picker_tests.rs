use super::*;
use crate::project_picker::{PickerLook, ProjectPicker, ProjectPickerEvent};
use crate::sessions::ProjectRef;
use gpui::{
    Bounds, InteractiveElement, Modifiers, MouseButton, Render, Styled, TestAppContext,
    VisualTestContext, point,
};
use std::cell::RefCell;

const REMOTE: &str = "remote://studio/work/a";

struct Screen {
    workspace: Entity<Workspace>,
    heading: Entity<ProjectPicker>,
    chip: Entity<ProjectPicker>,
}

impl Render for Screen {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("screen")
            .size_full()
            .flex()
            .flex_col()
            .justify_between()
            .p(px(40.))
            .child(div().h(px(32.)).child(self.heading.clone()))
            .child(div().h(px(32.)).child(self.chip.clone()))
    }
}

fn project(cwd: &str, listed: bool) -> ProjectRef {
    ProjectRef {
        id: cwd.into(),
        cwd: cwd.into(),
        listed,
        look: Default::default(),
    }
}

fn screen<'a>(
    order: &[&str],
    pinned: &[&str],
    current: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Screen>, &'a mut VisualTestContext, tempfile::TempDir) {
    let data = tempfile::tempdir().expect("a temporary data root");
    let root = data.path().to_owned();
    cx.update(|cx| {
        crate::settings::runtime::init(&root, cx);
        cx.set_reduce_motion(true);
    });
    let (screen, cx) = cx.add_window_view(|window, cx| {
        let workspace = crate::app::workspace_for(None, &root, false, cx);
        crate::window::watch(&workspace, crate::window::state::MAIN, window, cx);
        let owned = |list: &[&str]| list.iter().map(|path| (*path).to_owned()).collect();
        let (everywhere, here) = workspace.update(cx, |workspace, _| {
            let local = order.iter().filter(|path| **path != REMOTE);
            let local = local
                .map(|path| project(path, !path.ends_with("hidden")))
                .collect();
            workspace.sessions.set_projects(None, local);
            if order.contains(&REMOTE) {
                workspace
                    .sessions
                    .set_projects(Some("studio"), vec![project(REMOTE, true)]);
            }
            workspace.projects.order = owned(order);
            workspace.projects.pinned = owned(pinned);
            (
                workspace.all_picker_projects(),
                workspace.picker_projects(None),
            )
        });
        let heading = cx.new(|cx| {
            let mut picker = ProjectPicker::new(current.to_owned(), cx);
            picker.set_look(PickerLook::Heading, false);
            picker.name_any_folder();
            picker.offer_new_project(true);
            picker.set_projects(everywhere, cx);
            picker
        });
        let chip = cx.new(|cx| {
            let mut picker = ProjectPicker::new(current.to_owned(), cx);
            picker.set_projects(here, cx);
            picker
        });
        Screen {
            workspace,
            heading,
            chip,
        }
    });
    cx.run_until_parked();
    (screen, cx, data)
}

fn open(picker: &Entity<ProjectPicker>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open(window, cx)));
    cx.run_until_parked();
}

fn drawn(selector: String, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    let selector: &'static str = selector.leak();
    cx.debug_bounds(selector).expect(selector)
}

fn hold(from: Point<Pixels>, to: Point<Pixels>, cx: &mut VisualTestContext) {
    let none = Modifiers::none();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(from + point(px(0.), px(6.)), MouseButton::Left, none);
    cx.run_until_parked();
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.run_until_parked();
}

fn release(at: Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

fn saved(data: &tempfile::TempDir) -> Vec<String> {
    read_paths(DeviceSettings::load(data.path()).get(RAIL_ORDER))
}

#[gpui::test]
fn a_project_dragged_in_one_picker_keeps_its_place_in_the_others_without_being_selected(
    cx: &mut TestAppContext,
) {
    let order = [
        "/work/a",
        "/work/b",
        "/work/hidden",
        "/work/c",
        "/work/d",
        REMOTE,
    ];
    let (screen, cx, data) = screen(&order, &[], "/work/c", cx);
    let (heading, chip) = screen.read_with(cx, |screen, _| {
        (screen.heading.clone(), screen.chip.clone())
    });
    let picked = Rc::new(RefCell::new(Vec::new()));
    cx.update(|_, cx| {
        for picker in [&heading, &chip] {
            let heard = picked.clone();
            cx.subscribe(picker, move |_, event: &ProjectPickerEvent, _| {
                heard.borrow_mut().push(event.clone())
            })
            .detach();
        }
    });

    open(&heading, cx);
    let first = drawn("project-picker-menu-item-0".into(), cx);
    let last = drawn("project-picker-menu-item-3".into(), cx);
    let aside = point(first.right() + px(300.), first.top() - px(60.));
    hold(last.center(), aside, cx);
    let lifted = drawn("project-picker-lifted".into(), cx);
    assert_eq!(
        (lifted.left(), lifted.top(), lifted.size.width),
        (first.left(), first.top(), first.size.width),
        "the dragged row stays in the list's column and stops at its first row"
    );
    release(aside, cx);
    assert_eq!(
        saved(&data),
        [
            "/work/d",
            "/work/a",
            "/work/hidden",
            "/work/b",
            "/work/c",
            REMOTE
        ],
        "a hidden project keeps its position"
    );
    assert!(heading.read_with(cx, |picker, _| picker.is_open()));

    heading.update(cx, |picker, cx| picker.close(cx));
    open(&heading, cx);
    let tops =
        ["d", "a", "b", "c"].map(|name| drawn(format!("project-menu-mark-/work/{name}"), cx).top());
    assert!(tops.is_sorted(), "reopening shows the new order: {tops:?}");
    heading.update(cx, |picker, cx| picker.close(cx));

    open(&chip, cx);
    let first = drawn("project-picker-row-0".into(), cx);
    let last = drawn("project-picker-row-3".into(), cx);
    let above = point(first.center().x, first.top() + px(2.));
    hold(last.center(), above, cx);
    release(above, cx);
    assert_eq!(
        saved(&data),
        [
            "/work/c",
            "/work/d",
            "/work/hidden",
            "/work/a",
            "/work/b",
            REMOTE
        ],
        "the current project sat last, and the other machine's project keeps its position"
    );
    assert!(picked.borrow().is_empty(), "dragging never selects");
}

#[gpui::test]
fn dragging_stays_among_unpinned_projects_and_leaves_an_unregistered_folder_alone(
    cx: &mut TestAppContext,
) {
    let order = ["/work/a", "/work/b", "/work/c", "/work/d"];
    let (screen, cx, data) = screen(&order, &["/work/b"], "/work/loose", cx);
    let chip = screen.read_with(cx, |screen, _| screen.chip.clone());
    open(&chip, cx);
    let loose = drawn("project-picker-row-0".into(), cx);
    let last = drawn("project-picker-row-4".into(), cx);
    hold(loose.center(), last.center(), cx);
    assert!(!cx.read(|cx| cx.has_active_drag()));
    release(last.center(), cx);
    assert!(saved(&data).is_empty());

    hold(last.center(), loose.center(), cx);
    let lifted = drawn("project-picker-lifted".into(), cx);
    assert_eq!(
        lifted.top(),
        drawn("project-picker-row-2".into(), cx).top() - lifted_step(),
        "the row stops below the pinned project while the others make room"
    );
    release(loose.center(), cx);
    assert_eq!(saved(&data), ["/work/d", "/work/b", "/work/a", "/work/c"]);
    let workspace = screen.read_with(cx, |screen, _| screen.workspace.clone());
    assert!(workspace.read_with(cx, |workspace, _| workspace.projects.is_pinned("/work/b")));
}

fn lifted_step() -> Pixels {
    px(30. + minicode_ui::menu::picker::PICKER_ROW_GAP)
}

#[gpui::test]
fn holding_a_project_past_the_edge_scrolls_a_long_list_to_its_end(cx: &mut TestAppContext) {
    let paths: Vec<String> = (0..25).map(|index| format!("/work/p{index:02}")).collect();
    let order: Vec<&str> = paths.iter().map(String::as_str).collect();
    let (screen, cx, data) = screen(&order, &[], "/work/p03", cx);
    let heading = screen.read_with(cx, |screen, _| screen.heading.clone());
    open(&heading, cx);
    let first = drawn("project-picker-menu-item-0".into(), cx);
    let menu = drawn("project-picker-menu-items".into(), cx);
    let below = point(first.center().x, menu.bottom() + px(80.));
    hold(first.center(), below, cx);
    for _ in 0..paths.len() {
        cx.executor()
            .advance_clock(minicode_ui::text_selection::AUTOSCROLL_TICK);
        cx.run_until_parked();
    }
    release(below, cx);
    let mut expected = paths[1..].to_vec();
    expected.push(paths[0].clone());
    assert_eq!(saved(&data), expected);
}

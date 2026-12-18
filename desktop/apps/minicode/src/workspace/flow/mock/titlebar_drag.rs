use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Bounds, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, point, px,
};
use minicode_ui::locator::{Find, Target, start_locating};

use super::journeys::{demo_flow, restored, until_drawn};
use super::*;
use crate::window::{TitlebarGesture, TitlebarGestures};

type Heard = Rc<RefCell<Vec<TitlebarGesture>>>;

fn listen(flow: &mut Flow) -> Heard {
    let heard = Heard::default();
    let gestures = heard.clone();
    flow.cx.update(|_, cx| {
        cx.set_global(TitlebarGestures(Rc::new(move |gesture, _| {
            gestures.borrow_mut().push(gesture)
        })))
    });
    heard
}

fn press(flow: &mut Flow, at: Point<Pixels>, clicks: usize) {
    flow.cx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::none(),
        click_count: clicks,
        first_mouse: false,
    });
    flow.cx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::none(),
        click_count: clicks,
    });
    flow.cx.run_until_parked();
}

fn heard_after(flow: &mut Flow, heard: &Heard, at: Point<Pixels>) -> Vec<TitlebarGesture> {
    heard.borrow_mut().clear();
    press(flow, at, 1);
    heard.borrow().clone()
}

fn control(flow: &mut Flow, role: &str, name: &str) -> Bounds<Pixels> {
    flow.cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(flow.cx);
    let [x, y, width, height] = flow.cx.update(|window, _| {
        let found = minicode_ui::a11y::Tree::read(window)
            .expect("the accessibility tree")
            .measurements()
            .into_iter()
            .filter(|row| row.control.role == role && row.control.name.starts_with(name))
            .collect::<Vec<_>>();
        assert_eq!(found.len(), 1, "one {role} named {name}: {found:?}");
        found[0].bounds
    });
    Bounds::new(
        point(px(x as f32), px(y as f32)),
        gpui::size(px(width as f32), px(height as f32)),
    )
}

fn surface(flow: &mut Flow, id: &str) -> Bounds<Pixels> {
    flow.cx.update(|_, cx| start_locating(cx));
    minicode_launch::testing::wait_for(
        flow.cx,
        &Find::Id(id.into()),
        Some(Target::Surface),
        std::time::Duration::from_secs(20),
    )
    .bounds
}

fn header_point(bounds: Bounds<Pixels>, x: f32) -> Point<Pixels> {
    point(bounds.left() + px(x), bounds.top() + px(20.))
}

const MOVE: [TitlebarGesture; 1] = [TitlebarGesture::Move];

#[gpui::test]
fn empty_title_space_moves_and_zooms_the_window_and_the_tabs_do_not(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let heard = listen(&mut flow);
    let empty = until_drawn(&mut flow, "title-tabs-empty");
    press(&mut flow, empty.center(), 1);
    press(&mut flow, empty.center(), 2);
    let tab = until_drawn(&mut flow, "title-tabs-tab-0");
    press(&mut flow, tab.center(), 1);
    let close = until_drawn(&mut flow, "title-tabs-tab-0-close");
    press(&mut flow, close.center(), 1);
    assert_eq!(
        *heard.borrow(),
        [TitlebarGesture::Move, TitlebarGesture::DoubleClick],
        "empty header space drags the window and a double-click zooms it, as React's deep drag region does; a tab and its close button start nothing"
    );
}

#[gpui::test]
fn the_project_and_sidebar_headers_drag_from_empty_space_and_their_buttons_and_tabs_do_not(
    cx: &mut TestAppContext,
) {
    crate::workspace::narrow::tests::explorer_layout(cx);
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    if !flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.layout.rail_open)
    {
        flow.workspace
            .update(flow.cx, |workspace, cx| workspace.toggle_project_rail(cx));
    }
    let heard = listen(&mut flow);
    let toggle = control(&mut flow, "Button", "Toggle Projects");
    let sessions = control(&mut flow, "Tab", "Sessions");
    let traffic_lights = point(px(40.), toggle.center().y);
    let above_the_tab = point(sessions.center().x, sessions.top() - px(4.));
    assert_eq!(heard_after(&mut flow, &heard, traffic_lights), MOVE);
    assert_eq!(heard_after(&mut flow, &heard, above_the_tab), MOVE);
    assert_eq!(heard_after(&mut flow, &heard, sessions.center()), []);
    assert_eq!(
        heard_after(&mut flow, &heard, toggle.center()),
        [],
        "the header's buttons stay out of the drag, as React's data-tauri-drag-region=\"false\" does"
    );
}

#[gpui::test]
fn settings_inbox_notes_and_automations_headers_drag_and_their_controls_do_not(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let root = tempfile::tempdir().expect("a settings root");
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(root.path(), cx));
    restored(&mut flow);
    let heard = listen(&mut flow);

    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_settings_page("appearance", window, cx)
    });
    let settings = until_drawn(&mut flow, "settings");
    assert_eq!(
        heard_after(&mut flow, &heard, header_point(settings, 240.)),
        MOVE,
        "the Settings title drags"
    );
    assert_eq!(
        heard_after(&mut flow, &heard, header_point(settings, 20.)),
        MOVE,
        "the Settings history row drags beside its arrows"
    );
    flow.cx.update(|_, cx| start_locating(cx));
    let restore = minicode_launch::testing::wait_for(
        flow.cx,
        &Find::Id("restore-appearance".into()),
        Some(Target::Press),
        std::time::Duration::from_secs(20),
    )
    .bounds;
    assert_eq!(heard_after(&mut flow, &heard, restore.center()), []);

    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_inbox(window, cx)
    });
    let inbox = surface(&mut flow, "inbox");
    assert_eq!(
        heard_after(&mut flow, &heard, header_point(inbox, 120.)),
        MOVE
    );

    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_notes(window, cx)
    });
    let notes = until_drawn(&mut flow, "notes-view");
    assert_eq!(
        heard_after(&mut flow, &heard, header_point(notes, 120.)),
        MOVE
    );

    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_automations(None, window, cx)
    });
    let automations = until_drawn(&mut flow, "automations");
    assert_eq!(
        heard_after(&mut flow, &heard, header_point(automations, 120.)),
        MOVE
    );

    if flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.layout.rail_open)
    {
        flow.workspace
            .update(flow.cx, |workspace, cx| workspace.toggle_project_rail(cx));
    }
    let compact = until_drawn(&mut flow, "compact-rail");
    assert_eq!(
        heard_after(&mut flow, &heard, header_point(compact, 24.)),
        MOVE,
        "the compact rail's header drags while a page hides the title bar"
    );
}

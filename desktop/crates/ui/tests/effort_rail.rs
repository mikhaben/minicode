use gpui::{
    Context, Entity, Hsla, IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    ParentElement, Pixels, PlatformInput, Point, Render, Styled, TestAppContext, VisualTestContext,
    Window, div, point, px,
};
use minicode_ui::effort_rail::{EFFORT_RAIL, EFFORT_THUMB, EffortRail, EffortRailLook};
use minicode_ui::reorder::GLIDE;

const LEVELS: usize = 5;

struct Host {
    index: usize,
    picks: Vec<usize>,
    confirms: bool,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = cx.entity();
        let ink = Hsla::default();
        div().w(px(300.)).p(px(20.)).child(EffortRail::new(
            LEVELS,
            self.index,
            "Effort",
            EffortRailLook {
                start: ink,
                end: ink,
                thumb: ink,
                reached: ink,
                ahead: ink,
                track: ink,
                border: ink,
                ring: ink,
                shadow: Vec::new(),
            },
            move |index, _, cx| {
                host.update(cx, |host, cx| {
                    host.picks.push(index);
                    if host.confirms {
                        host.index = index;
                        cx.notify();
                    }
                })
            },
        ))
    }
}

fn open(cx: &mut TestAppContext, index: usize) -> (Entity<Host>, &mut VisualTestContext) {
    let (host, cx) = cx.add_window_view(|_, _| Host {
        index,
        picks: Vec::new(),
        confirms: true,
    });
    cx.run_until_parked();
    (host, cx)
}

fn level_point(cx: &mut VisualTestContext, level: usize) -> Point<Pixels> {
    let rail = cx.debug_bounds(EFFORT_RAIL).expect("the rail is drawn");
    let inset = rail.size.height / 2.;
    let travel = rail.size.width - inset * 2.;
    point(
        rail.left() + inset + travel * (level as f32 / (LEVELS - 1) as f32),
        rail.center().y,
    )
}

fn index(host: &Entity<Host>, cx: &mut VisualTestContext) -> usize {
    host.read_with(cx, |host, _| host.index)
}

fn repaint(host: &Entity<Host>, cx: &mut VisualTestContext) {
    host.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
}

#[gpui::test]
fn a_click_releases_the_knob_so_a_hover_without_a_held_button_moves_nothing(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(cx, 1);
    for clicked in [1, 3] {
        let at = level_point(cx, clicked);
        cx.simulate_click(at, Modifiers::default());
        assert_eq!(index(&host, cx), clicked);
        repaint(&host, cx);
        let away = level_point(cx, 0);
        cx.simulate_mouse_move(away, None, Modifiers::default());
        repaint(&host, cx);
        let far = level_point(cx, LEVELS - 1);
        cx.simulate_mouse_move(far, None, Modifiers::default());
        assert_eq!(
            index(&host, cx),
            clicked,
            "a released knob ignores the pointer"
        );
    }
}

#[gpui::test]
fn a_held_press_drags_the_knob_until_the_button_is_released(cx: &mut TestAppContext) {
    let (host, cx) = open(cx, 0);
    let start = level_point(cx, 0);
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    repaint(&host, cx);
    let to = level_point(cx, 3);
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    repaint(&host, cx);
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(index(&host, cx), 3);
    repaint(&host, cx);
    let back = level_point(cx, 1);
    cx.simulate_mouse_move(back, None, Modifiers::default());
    assert_eq!(index(&host, cx), 3);
}

#[gpui::test]
fn a_click_released_before_the_next_frame_still_lets_go_of_the_knob(cx: &mut TestAppContext) {
    let (host, cx) = open(cx, 1);
    let at = level_point(cx, 3);
    cx.update(|window, cx| {
        for event in [
            PlatformInput::MouseDown(MouseDownEvent {
                position: at,
                modifiers: Modifiers::default(),
                button: MouseButton::Left,
                click_count: 1,
                first_mouse: false,
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                position: at,
                modifiers: Modifiers::default(),
                button: MouseButton::Left,
                click_count: 1,
            }),
        ] {
            window.dispatch_event(event, cx);
        }
    });
    cx.run_until_parked();
    assert_eq!(index(&host, cx), 3);
    repaint(&host, cx);
    let away = level_point(cx, 0);
    cx.simulate_mouse_move(away, None, Modifiers::default());
    assert_eq!(index(&host, cx), 3, "a released knob ignores the pointer");
}

fn thumb_x(cx: &mut VisualTestContext) -> f32 {
    f32::from(
        cx.debug_bounds(EFFORT_THUMB)
            .expect("the thumb is drawn")
            .center()
            .x,
    )
}

fn redraw_after(host: &Entity<Host>, cx: &mut VisualTestContext, by: std::time::Duration) {
    cx.executor().advance_clock(by);
    repaint(host, cx);
}

#[gpui::test]
fn a_picked_level_glides_the_knob_there(cx: &mut TestAppContext) {
    let (host, cx) = open(cx, 1);
    let (from, to) = (
        f32::from(level_point(cx, 1).x),
        f32::from(level_point(cx, 3).x),
    );
    assert!((thumb_x(cx) - from).abs() < 0.5);
    let target = level_point(cx, 3);
    cx.simulate_click(target, Modifiers::default());
    assert!((thumb_x(cx) - from).abs() < 0.5, "it starts where it was");
    redraw_after(&host, cx, GLIDE / 2);
    let halfway = thumb_x(cx);
    assert!(halfway > from + 1. && halfway < to - 1., "{halfway}");
    redraw_after(&host, cx, GLIDE);
    assert!((thumb_x(cx) - to).abs() < 0.5, "it lands on the level");
}

#[gpui::test]
fn reduced_motion_puts_the_knob_on_its_level_at_once(cx: &mut TestAppContext) {
    let (host, cx) = open(cx, 1);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let target = level_point(cx, 3);
    cx.simulate_click(target, Modifiers::default());
    repaint(&host, cx);
    assert!((thumb_x(cx) - f32::from(level_point(cx, 3).x)).abs() < 0.5);
}

fn picks(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<usize> {
    host.read_with(cx, |host, _| host.picks.clone())
}

fn at_level(cx: &mut VisualTestContext, level: usize) -> bool {
    (thumb_x(cx) - f32::from(level_point(cx, level).x)).abs() < 0.5
}

#[gpui::test]
fn a_drag_across_levels_sends_one_pick_when_the_button_is_released(cx: &mut TestAppContext) {
    let (host, cx) = open(cx, 0);
    let start = level_point(cx, 0);
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    repaint(&host, cx);
    for level in 1..=3 {
        let to = level_point(cx, level);
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        repaint(&host, cx);
    }
    assert_eq!(
        picks(&host, cx),
        Vec::<usize>::new(),
        "nothing is sent while the knob is held"
    );
    redraw_after(&host, cx, GLIDE);
    assert!(at_level(cx, 3), "the held knob follows the pointer");
    let end = level_point(cx, 3);
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    repaint(&host, cx);
    assert_eq!(picks(&host, cx), [3]);
}

#[gpui::test]
fn a_clicked_level_moves_the_knob_before_its_owner_confirms_it(cx: &mut TestAppContext) {
    let (host, cx) = open(cx, 1);
    host.update(cx, |host, _| host.confirms = false);
    let target = level_point(cx, 3);
    cx.simulate_click(target, Modifiers::default());
    redraw_after(&host, cx, GLIDE);
    assert_eq!((index(&host, cx), picks(&host, cx)), (1, vec![3]));
    assert!(at_level(cx, 3), "the knob does not wait for its owner");
}

#[gpui::test]
fn a_gliding_knob_draws_paint_only_frames(cx: &mut TestAppContext) {
    let (_host, cx) = open(cx, 1);
    let target = level_point(cx, 3);
    cx.simulate_click(target, Modifiers::default());
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    for _ in 0..10 {
        cx.executor().advance_clock(GLIDE / 10);
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }
    let stats = gpui::frame_stats::take();
    assert!(stats.frames > 0, "the knob glides");
    assert_eq!(
        (stats.layout_frames, stats.refresh_frames),
        (0, 0),
        "a glide step changes no size: {} frames",
        stats.frames
    );
}

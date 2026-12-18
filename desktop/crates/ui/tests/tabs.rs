use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Context, IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement,
    Pixels, Point, Render, SharedString, Styled, TestAppContext, VisualTestContext, Window, div,
    point, px,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::tabs::{TabLook, TabSpec, TabStrip, drop_slot, moved};

#[derive(Debug, PartialEq)]
enum Event {
    Select(SharedString),
    Close(SharedString),
    Pin(SharedString),
    Reorder(Vec<SharedString>),
    Out(SharedString),
}

struct Strip {
    keys: Vec<&'static str>,
    events: Rc<RefCell<Vec<Event>>>,
}

impl Render for Strip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        minicode_ui::locator::begin_frame(cx);
        let look = TabLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
        let tabs = self
            .keys
            .iter()
            .map(|key| {
                TabSpec::new(*key, key.to_uppercase())
                    .tooltip(format!("{} — /synthetic/{key}", key.to_uppercase()))
                    .closable(*key != "c")
            })
            .collect();
        let log = |events: &Rc<RefCell<Vec<Event>>>| events.clone();
        let (select, close, pin, out) = (
            log(&self.events),
            log(&self.events),
            log(&self.events),
            log(&self.events),
        );
        let reorder = log(&self.events);
        let entity = cx.entity();
        div().w(px(900.)).h(px(40.)).child(
            TabStrip::new("tabs", "Open tabs", tabs, Some("a".into()), look)
                .on_select(move |key, _, _| select.borrow_mut().push(Event::Select(key.clone())))
                .on_close(move |key, _, _| close.borrow_mut().push(Event::Close(key.clone())))
                .on_pin(move |key, _, _| pin.borrow_mut().push(Event::Pin(key.clone())))
                .on_drag_out(move |key, _, _, _| out.borrow_mut().push(Event::Out(key.clone())))
                .on_reorder(move |keys, _, _, cx| {
                    reorder.borrow_mut().push(Event::Reorder(keys.clone()));
                    entity.update(cx, |host, cx| {
                        host.keys = keys
                            .iter()
                            .map(|key| match key.as_ref() {
                                "a" => "a",
                                "b" => "b",
                                _ => "c",
                            })
                            .collect();
                        cx.notify();
                    });
                }),
        )
    }
}

fn strip(cx: &mut TestAppContext) -> (Rc<RefCell<Vec<Event>>>, &mut VisualTestContext) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let events = Rc::new(RefCell::new(Vec::new()));
    let log = events.clone();
    let (_, cx) = cx.add_window_view(move |_, _| Strip {
        keys: vec!["a", "b", "c"],
        events: log,
    });
    cx.run_until_parked();
    (events, cx)
}

struct Closing {
    keys: Vec<SharedString>,
}

impl Render for Closing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = TabLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
        let tabs = self
            .keys
            .iter()
            .map(|key| TabSpec::new(key.clone(), key.to_uppercase()))
            .collect();
        let entity = cx.entity();
        div().w(px(900.)).h(px(40.)).child(
            TabStrip::new("tabs", "Open tabs", tabs, None, look).on_close(move |key, _, cx| {
                entity.update(cx, |host, cx| {
                    host.keys.retain(|open| open != key);
                    cx.notify();
                });
            }),
        )
    }
}

fn painted_alpha(
    cx: &mut VisualTestContext,
    within: gpui::Bounds<Pixels>,
    height: Pixels,
    fill: gpui::Hsla,
) -> f32 {
    let fill = fill.to_rgb();
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .filter_map(|quad| {
                let painted = quad.background.as_solid()?.to_rgb();
                let center = point(
                    px((quad.bounds.origin.x.0 + quad.bounds.size.width.0 / 2.) / scale),
                    px((quad.bounds.origin.y.0 + quad.bounds.size.height.0 / 2.) / scale),
                );
                let same_height =
                    (quad.bounds.size.height.0 / scale - f32::from(height)).abs() < 0.01;
                let same_ink = (painted.r - fill.r).abs() < 1e-3
                    && (painted.g - fill.g).abs() < 1e-3
                    && (painted.b - fill.b).abs() < 1e-3;
                (same_height && same_ink && within.contains(&center)).then_some(painted.a)
            })
            .fold(0., f32::max)
    })
}

fn frame_after(cx: &mut VisualTestContext, elapsed: std::time::Duration) {
    cx.executor().advance_clock(elapsed);
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
}

fn center(selector: &'static str, cx: &mut VisualTestContext) -> Point<Pixels> {
    cx.debug_bounds(selector).expect(selector).center()
}

fn drag(from: Point<Pixels>, to: Point<Pixels>, cx: &mut VisualTestContext) {
    let none = Modifiers::none();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.run_until_parked();
    for step in 1..=4 {
        let t = step as f32 / 4.;
        let at = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        cx.simulate_mouse_move(at, MouseButton::Left, none);
        cx.run_until_parked();
    }
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    cx.run_until_parked();
}

mod ui {
    mod tabs {
        use super::super::*;

        #[gpui::test]
        fn a_tooltip_does_not_replace_a_tabs_accessible_name(cx: &mut TestAppContext) {
            let (_events, cx) = strip(cx);
            cx.simulate_a11y_activation();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let controls = cx.update(|window, _| {
                minicode_ui::a11y::Tree::read(window)
                    .expect("tab tree")
                    .controls()
            });
            assert!(
                controls.contains(&minicode_ui::a11y::Control::new("Tab", "A")),
                "{controls:?}"
            );
            assert!(
                !controls
                    .iter()
                    .any(|control| control.role == "Tab" && control.name.contains("/synthetic/")),
                "{controls:?}"
            );
        }

        #[gpui::test]
        fn a_tab_shows_its_tooltip_and_its_close_button_names_the_tab(cx: &mut TestAppContext) {
            let (_events, cx) = strip(cx);
            let shown = |at: Point<Pixels>, cx: &mut VisualTestContext| {
                cx.simulate_mouse_move(point(px(890.), px(35.)), None, Modifiers::none());
                cx.simulate_mouse_move(at, None, Modifiers::none());
                cx.executor()
                    .advance_clock(std::time::Duration::from_secs(2));
                cx.run_until_parked();
                cx.update(|window, _| window.refresh());
                cx.run_until_parked();
                ["tooltip B — /synthetic/b", "tooltip Close B"]
                    .into_iter()
                    .filter(|selector| cx.debug_bounds(selector).is_some())
                    .collect::<Vec<_>>()
            };
            let tab = cx.debug_bounds("tabs-tab-1").expect("tab b");
            assert_eq!(
                shown(point(tab.left() + px(8.), tab.center().y), cx),
                ["tooltip B — /synthetic/b"]
            );
            let close = center("tabs-tab-1-close", cx);
            assert_eq!(shown(close, cx), ["tooltip Close B"]);
        }

        #[gpui::test]
        fn tab_and_close_targets_replay_their_actual_handlers(cx: &mut TestAppContext) {
            use minicode_ui::locator::{self, Find, Target};
            cx.update(locator::start_locating);
            let (events, cx) = strip(cx);
            let selected = cx
                .read(|cx| {
                    locator::find(
                        locator::located(cx),
                        &Find::Label("B".into()),
                        Some(Target::Press),
                    )
                    .cloned()
                })
                .expect("the real B tab");
            cx.update(|window, cx| locator::press(&selected, window, cx));
            let close = cx
                .read(|cx| {
                    locator::find(
                        locator::located(cx),
                        &Find::Label("Close A".into()),
                        Some(Target::Press),
                    )
                    .cloned()
                })
                .expect("the real A close button");
            cx.update(|window, cx| locator::press(&close, window, cx));
            assert_eq!(
                *events.borrow(),
                vec![Event::Select("b".into()), Event::Close("a".into())]
            );
        }

        #[gpui::test]
        fn a_close_button_sits_on_its_tabs_middle_in_a_strip_taller_than_the_tab(
            cx: &mut TestAppContext,
        ) {
            let (_events, cx) = strip(cx);
            let tab = cx.debug_bounds("tabs-tab-0").expect("the tab");
            let close = cx
                .debug_bounds("tabs-tab-0-close")
                .expect("the close button");
            assert!(
                tab.size.height > px(30.),
                "the strip is taller than the tab"
            );
            assert_eq!(close.center().y, tab.center().y);
            assert!(close.right() < tab.right());
        }

        #[gpui::test]
        fn the_first_tab_sits_no_further_from_the_strip_edge_than_from_its_top(
            cx: &mut TestAppContext,
        ) {
            let (_events, cx) = strip(cx);
            let slot = cx.debug_bounds("tabs-tab-0").expect("the tab");
            let face = TabLook::minicode(&derive_theme(&DEFAULT_APPEARANCE)).height;
            let top_inset = (slot.size.height - face) / 2.;
            assert!(
                slot.left() <= top_inset,
                "left inset {:?} above top inset {top_inset:?}",
                slot.left()
            );
        }

        #[gpui::test]
        fn a_click_selects_without_reordering(cx: &mut TestAppContext) {
            let (events, cx) = strip(cx);
            let at = center("tabs-tab-1", cx);
            cx.simulate_click(at, Modifiers::none());
            cx.run_until_parked();
            assert_eq!(*events.borrow(), vec![Event::Select("b".into())]);
        }

        #[gpui::test]
        fn a_drag_past_a_neighbour_reorders_once_on_drop_and_selects_nothing(
            cx: &mut TestAppContext,
        ) {
            let (events, cx) = strip(cx);
            let from = center("tabs-tab-0", cx);
            let to = center("tabs-tab-1", cx);
            drag(from, to, cx);
            assert_eq!(
                *events.borrow(),
                vec![Event::Reorder(vec!["b".into(), "a".into(), "c".into()])]
            );
        }

        #[gpui::test]
        fn a_drag_pulled_below_the_strip_drags_out_instead_of_reordering(cx: &mut TestAppContext) {
            let (events, cx) = strip(cx);
            let from = center("tabs-tab-1", cx);
            drag(from, point(from.x, from.y + px(120.)), cx);
            assert_eq!(*events.borrow(), vec![Event::Out("b".into())]);
        }

        fn slot_left(selector: &'static str, cx: &mut VisualTestContext) -> f32 {
            f32::from(cx.debug_bounds(selector).expect(selector).left())
        }

        fn lifted(selector: &'static str, cx: &mut VisualTestContext) -> bool {
            let fill = TabLook::minicode(&derive_theme(&DEFAULT_APPEARANCE)).hover_fill;
            let tab = cx.debug_bounds(selector).expect(selector);
            cx.update(|window, _| {
                let scale = window.scale_factor();
                window.painted_quads().iter().any(|quad| {
                    let middle = point(
                        px((quad.bounds.origin.x.0 + quad.bounds.size.width.0 / 2.) / scale),
                        px((quad.bounds.origin.y.0 + quad.bounds.size.height.0 / 2.) / scale),
                    );
                    tab.contains(&middle) && quad.background.as_solid() == Some(fill)
                })
            })
        }

        #[gpui::test]
        fn a_dragged_tab_lifts_under_the_pointer_while_its_neighbour_slides_and_both_rest_after_the_drop(
            cx: &mut TestAppContext,
        ) {
            let (events, cx) = strip(cx);
            let (b_rest, c_rest) = (slot_left("tabs-tab-1", cx), slot_left("tabs-tab-2", cx));
            let slot = c_rest - b_rest;
            let from = center("tabs-tab-2", cx);
            let none = Modifiers::none();
            let pull = -(slot * 0.75);
            cx.simulate_mouse_down(from, MouseButton::Left, none);
            cx.run_until_parked();
            for share in [0.5, 1.] {
                cx.simulate_mouse_move(
                    from + point(px(pull * share), px(0.)),
                    MouseButton::Left,
                    none,
                );
                cx.run_until_parked();
            }
            assert!(
                (slot_left("tabs-tab-2", cx) - (c_rest + pull)).abs() < 0.5,
                "the dragged tab sits under the pointer"
            );
            assert!(
                (slot_left("tabs-tab-1", cx) - b_rest).abs() < 0.5,
                "the neighbour jumped"
            );
            let sort = minicode_ui::transition::SORT;
            frame_after(cx, sort.duration / 4);
            let quarter = slot_left("tabs-tab-1", cx) - b_rest;
            let eased = slot * sort.ease.at(0.25);
            assert!(
                quarter > 0.5 && quarter < slot - 0.5 && (quarter - eased).abs() < slot * 0.2,
                "a quarter in, b moved {quarter} of {slot}, the curve says {eased}"
            );
            frame_after(cx, sort.duration);
            assert!((slot_left("tabs-tab-1", cx) - c_rest).abs() < 0.5);
            assert!(
                lifted("tabs-tab-2", cx),
                "the dragged tab takes the hover fill"
            );
            cx.simulate_mouse_up(from + point(px(pull), px(0.)), MouseButton::Left, none);
            cx.run_until_parked();
            assert_eq!(
                *events.borrow(),
                vec![Event::Reorder(vec!["a".into(), "c".into(), "b".into()])]
            );
            assert!(
                (slot_left("tabs-tab-1", cx) - b_rest).abs() < 0.5,
                "c rests in b's slot"
            );
            assert!(
                (slot_left("tabs-tab-2", cx) - c_rest).abs() < 0.5,
                "b rests in c's slot"
            );
        }

        #[gpui::test]
        fn the_close_button_closes_without_selecting(cx: &mut TestAppContext) {
            let (events, cx) = strip(cx);
            let at = center("tabs-tab-1-close", cx);
            cx.simulate_click(at, Modifiers::none());
            cx.run_until_parked();
            assert_eq!(*events.borrow(), vec![Event::Close("b".into())]);
        }

        #[gpui::test]
        fn a_middle_click_closes_only_a_closable_tab(cx: &mut TestAppContext) {
            let (events, cx) = strip(cx);
            for selector in ["tabs-tab-1", "tabs-tab-2"] {
                let at = center(selector, cx);
                cx.simulate_mouse_down(at, MouseButton::Middle, Modifiers::none());
                cx.simulate_mouse_up(at, MouseButton::Middle, Modifiers::none());
                cx.run_until_parked();
            }
            assert_eq!(*events.borrow(), vec![Event::Close("b".into())]);
        }

        #[gpui::test]
        fn a_double_click_pins(cx: &mut TestAppContext) {
            let (events, cx) = strip(cx);
            let at = center("tabs-tab-2", cx);
            cx.simulate_click(at, Modifiers::none());
            cx.simulate_event(MouseDownEvent {
                position: at,
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count: 2,
                first_mouse: false,
            });
            cx.simulate_event(MouseUpEvent {
                position: at,
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count: 2,
            });
            cx.run_until_parked();
            assert_eq!(
                *events.borrow(),
                vec![Event::Select("c".into()), Event::Pin("c".into())]
            );
        }

        fn hover_alpha(cx: &mut VisualTestContext) -> f32 {
            let fill = TabLook::minicode(&derive_theme(&DEFAULT_APPEARANCE))
                .hover_fill
                .to_rgb();
            let tab = cx.debug_bounds("tabs-tab-1").expect("tab b");
            cx.update(|window, _| {
                let scale = window.scale_factor();
                window
                    .painted_quads()
                    .iter()
                    .filter_map(|quad| {
                        let painted = quad.background.as_solid()?.to_rgb();
                        let center = point(
                            px((quad.bounds.origin.x.0 + quad.bounds.size.width.0 / 2.) / scale),
                            px((quad.bounds.origin.y.0 + quad.bounds.size.height.0 / 2.) / scale),
                        );
                        let same_ink = (painted.r - fill.r).abs() < 1e-3
                            && (painted.g - fill.g).abs() < 1e-3
                            && (painted.b - fill.b).abs() < 1e-3;
                        (same_ink && tab.contains(&center)).then_some(painted.a)
                    })
                    .fold(0., f32::max)
            })
        }

        #[gpui::test]
        fn hovering_a_close_button_fades_its_opacity_instead_of_revealing_it_at_once(
            cx: &mut TestAppContext,
        ) {
            let (_, cx) = strip(cx);
            let look = TabLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
            let fill = look.close_hover_fill.to_rgb();
            let close = cx.debug_bounds("tabs-tab-1-close").expect("close button");
            let alpha = |cx: &mut VisualTestContext| {
                cx.update(|window, _| {
                    let scale = window.scale_factor();
                    window
                        .painted_quads()
                        .iter()
                        .filter_map(|quad| {
                            let painted = quad.background.as_solid()?.to_rgb();
                            let same_size = (quad.bounds.size.width.0 / scale
                                - f32::from(look.close_size))
                            .abs()
                                < 0.01
                                && (quad.bounds.size.height.0 / scale - f32::from(look.close_size))
                                    .abs()
                                    < 0.01;
                            let same_ink = (painted.r - fill.r).abs() < 1e-3
                                && (painted.g - fill.g).abs() < 1e-3
                                && (painted.b - fill.b).abs() < 1e-3;
                            (same_size && same_ink).then_some(painted.a)
                        })
                        .fold(0., f32::max)
                })
            };
            cx.simulate_mouse_move(close.center(), None, Modifiers::none());
            cx.run_until_parked();
            assert!(
                alpha(cx) < fill.a * 0.05,
                "the close button appeared at once"
            );
            frame_after(cx, std::time::Duration::from_millis(40));
            let midway = alpha(cx);
            assert!(
                midway > fill.a * 0.05 && midway < fill.a * 0.95,
                "midway opacity {midway} of {}",
                fill.a
            );
            frame_after(cx, minicode_ui::transition::FEEDBACK.duration);
            assert!(
                (alpha(cx) - fill.a).abs() < 1e-3,
                "the close button never fully appeared"
            );
        }

        #[gpui::test]
        fn hovering_a_tab_fades_its_fill_in_over_the_quick_duration(cx: &mut TestAppContext) {
            let (_, cx) = strip(cx);
            let full = TabLook::minicode(&derive_theme(&DEFAULT_APPEARANCE))
                .hover_fill
                .a;
            let at = center("tabs-tab-1", cx);
            cx.simulate_mouse_move(at, None, Modifiers::none());
            cx.run_until_parked();
            assert!(
                hover_alpha(cx) < full * 0.05,
                "the fill jumped to {}",
                hover_alpha(cx)
            );
            frame_after(cx, std::time::Duration::from_millis(40));
            let midway = hover_alpha(cx);
            assert!(
                midway > full * 0.05 && midway < full * 0.95,
                "midway alpha {midway} of {full}"
            );
            frame_after(cx, minicode_ui::transition::FEEDBACK.duration);
            assert!(
                (hover_alpha(cx) - full).abs() < 1e-3,
                "settled at {}",
                hover_alpha(cx)
            );
        }

        #[gpui::test]
        fn under_reduced_motion_a_hovered_tab_fills_at_once(cx: &mut TestAppContext) {
            let (_, cx) = strip(cx);
            cx.update(|_, cx| cx.set_reduce_motion(true));
            let full = TabLook::minicode(&derive_theme(&DEFAULT_APPEARANCE))
                .hover_fill
                .a;
            let at = center("tabs-tab-1", cx);
            cx.simulate_mouse_move(at, None, Modifiers::none());
            cx.run_until_parked();
            assert!(
                (hover_alpha(cx) - full).abs() < 1e-3,
                "filled to {}",
                hover_alpha(cx)
            );
        }

        #[gpui::test]
        fn the_tab_that_slides_under_the_pointer_after_a_close_is_hovered_and_its_close_button_works(
            cx: &mut TestAppContext,
        ) {
            let (host, cx) = cx.add_window_view(|_, _| Closing {
                keys: vec!["a".into(), "b".into(), "c".into()],
            });
            cx.run_until_parked();
            let look = TabLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
            let settle = |cx: &mut VisualTestContext| {
                frame_after(cx, std::time::Duration::ZERO);
                frame_after(cx, minicode_ui::transition::FEEDBACK.duration);
            };
            let shown = |cx: &mut VisualTestContext| {
                let close = cx.debug_bounds("tabs-tab-0-close").expect("first close");
                let tab = cx.debug_bounds("tabs-tab-0").expect("first tab");
                let close = painted_alpha(cx, close, look.close_size, look.close_hover_fill);
                let tab = painted_alpha(cx, tab, look.height, look.hover_fill);
                (close - look.close_hover_fill.a).abs() < 1e-3
                    && (tab - look.hover_fill.a).abs() < 1e-3
            };
            let open = |cx: &mut VisualTestContext| {
                host.read_with(cx, |host, _| {
                    host.keys
                        .iter()
                        .map(|key| key.to_string())
                        .collect::<Vec<_>>()
                })
            };
            let at = center("tabs-tab-0-close", cx);
            cx.simulate_mouse_move(at, None, Modifiers::none());
            settle(cx);
            assert!(
                shown(cx),
                "a hovered close button and its tab show before the close"
            );
            cx.simulate_click(at, Modifiers::none());
            cx.run_until_parked();
            settle(cx);
            assert_eq!(open(cx), ["b", "c"]);
            assert!(
                shown(cx),
                "b slid under the still pointer: it and its close button show hovered without a move"
            );
            cx.simulate_click(at, Modifiers::none());
            cx.run_until_parked();
            assert_eq!(open(cx), ["c"]);
        }

        #[test]
        fn the_drop_slot_is_the_nearest_left_edge_and_moved_keeps_the_rest_in_order() {
            let lefts = [px(0.), px(100.), px(200.)];
            assert_eq!(drop_slot(&lefts, 0, px(40.)), 0);
            assert_eq!(drop_slot(&lefts, 0, px(60.)), 1);
            assert_eq!(drop_slot(&lefts, 2, px(-160.)), 0);
            assert_eq!(moved(&["a", "b", "c"], 2, 0), ["c", "a", "b"]);
            assert_eq!(moved(&["a", "b", "c"], 0, 2), ["b", "c", "a"]);
        }
    }
}

struct Many {
    active: usize,
    buttons: bool,
}

impl Render for Many {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let look = TabLook::minicode_surface(&derive_theme(&DEFAULT_APPEARANCE));
        let tabs = (0..12)
            .map(|index| TabSpec::new(format!("t{index}"), format!("File {index}")))
            .collect();
        let strip = TabStrip::new(
            "files",
            "Open files",
            tabs,
            Some(format!("t{}", self.active).into()),
            look,
        );
        let strip = if self.buttons {
            strip.overflow_buttons()
        } else {
            strip
        };
        div().flex().w(px(600.)).h(px(40.)).child(strip)
    }
}

mod scroll {
    use super::*;

    struct Single;

    impl Render for Single {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().w(px(900.)).h(px(40.)).child(
                TabStrip::new(
                    "single",
                    "Open tabs",
                    vec![TabSpec::new("session", "poteto's agent workflow")],
                    Some("session".into()),
                    TabLook::minicode(&derive_theme(&DEFAULT_APPEARANCE)),
                )
                .overflow_buttons()
                .on_empty_mouse_down(|_, _, _| {}),
            )
        }
    }

    #[gpui::test]
    fn one_title_tab_and_its_empty_drag_space_do_not_overflow(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Single);
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(cx.debug_bounds("single-empty").is_some());
        assert!(cx.debug_bounds("single-scroll-left").is_none());
        assert!(
            cx.debug_bounds("single-scroll-right").is_none(),
            "one tab leaves empty space, not hidden tabs"
        );
    }

    #[gpui::test]
    fn an_overflowing_strip_scrolls_the_active_tab_into_view(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Many {
            active: 0,
            buttons: false,
        });
        cx.run_until_parked();
        let last = cx.debug_bounds("files-tab-11").expect("last tab");
        assert!(last.left() > px(600.), "the strip overflows: {last:?}");
        view.update(cx, |host, cx| {
            host.active = 11;
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let last = cx.debug_bounds("files-tab-11").expect("last tab");
        assert!(
            last.right() <= px(600.) + px(1.) && last.left() >= px(0.),
            "{last:?}"
        );
    }

    fn first_left(cx: &mut VisualTestContext) -> Pixels {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.debug_bounds("files-tab-0").expect("first tab").left()
    }

    #[gpui::test]
    fn overflowing_title_tabs_show_chevrons_that_scroll_and_a_vertical_wheel_scrolls_sideways(
        cx: &mut TestAppContext,
    ) {
        let (_, cx) = cx.add_window_view(|_, _| Many {
            active: 0,
            buttons: true,
        });
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("files-scroll-left").is_none(),
            "nothing is hidden on the left at the start"
        );
        let right = cx
            .debug_bounds("files-scroll-right")
            .expect("the right chevron while tabs overflow");
        let start = first_left(cx);
        cx.simulate_click(right.center(), Modifiers::none());
        cx.run_until_parked();
        let scrolled = first_left(cx);
        assert!(
            start - scrolled >= px(112.) - px(1.),
            "the chevron scrolls by at least 112 px, as React's scrollTabsBy does: {start:?} -> {scrolled:?}"
        );
        let left = cx
            .debug_bounds("files-scroll-left")
            .expect("the left chevron once tabs hide on the left");
        cx.simulate_click(left.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(first_left(cx), start, "the left chevron scrolls back");

        let over = cx.debug_bounds("files-tab-2").expect("a tab").center();
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: over,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-80.))),
            ..Default::default()
        });
        cx.run_until_parked();
        assert!(
            first_left(cx) < start,
            "a vertical-only wheel scrolls the strip sideways"
        );
    }
}

mod keys {
    use super::*;

    fn focused(cx: &mut VisualTestContext) -> Option<String> {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
            .and_then(|tree| tree.focused())
            .map(|control| control.name)
    }

    fn press_enter(cx: &mut VisualTestContext) {
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").expect("Enter"),
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn tab_reaches_each_tab_and_its_close_button_and_enter_activates_them(cx: &mut TestAppContext) {
        let (events, cx) = strip(cx);
        cx.simulate_a11y_activation();
        let mut order = Vec::new();
        for _ in 0..6 {
            cx.update(|window, cx| window.focus_next(cx));
            order.extend(focused(cx));
        }
        assert_eq!(
            order[..5],
            ["A", "Close A", "B", "Close B", "C"],
            "each tab and close button is a keyboard stop, as React's two buttons are"
        );
        for _ in 0..12 {
            if focused(cx).as_deref() == Some("B") {
                break;
            }
            cx.update(|window, cx| window.focus_next(cx));
        }
        assert_eq!(focused(cx).as_deref(), Some("B"));
        press_enter(cx);
        cx.update(|window, cx| window.focus_next(cx));
        assert_eq!(focused(cx).as_deref(), Some("Close B"));
        press_enter(cx);
        assert_eq!(
            *events.borrow(),
            vec![Event::Select("b".into()), Event::Close("b".into())]
        );
    }
}

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, Modifiers, ParentElement, Pixels, Render,
    Styled, TestAppContext, VisualTestContext, Window, div, point, px, size,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::popover::{
    Align, Anchor, AnchorSlot, Dismiss, Edge, Placement, Popover, PopoverOptions, Side, place,
};

fn anchor(left: f32, top: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(left), px(top)), size(px(width), px(height)))
}

const MENU: gpui::Size<Pixels> = gpui::Size {
    width: px(200.),
    height: px(150.),
};

fn viewport(width: f32, height: f32) -> gpui::Size<Pixels> {
    size(px(width), px(height))
}

fn options() -> PopoverOptions {
    PopoverOptions::default()
}

struct Host {
    open: bool,
    slot: AnchorSlot,
    dismissed: Rc<RefCell<Vec<Dismiss>>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dismissed = self.dismissed.clone();
        let entity = cx.entity();
        div()
            .size_full()
            .child(
                div()
                    .absolute()
                    .left(px(100.))
                    .top(px(100.))
                    .w(px(80.))
                    .h(px(20.))
                    .child(self.slot.probe()),
            )
            .when(self.open, |host| {
                host.child(
                    Popover::new("menu", Anchor::Slot(self.slot.clone()))
                        .autofocus()
                        .options(PopoverOptions {
                            width: Some(px(200.)),
                            ..PopoverOptions::default()
                        })
                        .on_dismiss(move |reason, _, cx| {
                            dismissed.borrow_mut().push(reason);
                            entity.update(cx, |host, cx| {
                                host.open = false;
                                cx.notify();
                            });
                        })
                        .child(div().debug_selector(|| "menu-body".into()).h(px(150.))),
                )
            })
    }
}

use gpui::prelude::FluentBuilder;

fn open(cx: &mut TestAppContext) -> (Rc<RefCell<Vec<Dismiss>>>, &mut VisualTestContext) {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        cx.set_reduce_motion(true);
    });
    let dismissed = Rc::new(RefCell::new(Vec::new()));
    let log = dismissed.clone();
    let (_, cx) = cx.add_window_view(move |_, _| Host {
        open: true,
        slot: AnchorSlot::default(),
        dismissed: log,
    });
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    (dismissed, cx)
}

mod ui {
    mod popover {
        use super::super::*;

        #[test]
        fn opens_below_the_anchor_aligned_to_its_leading_edge() {
            assert_eq!(
                place(
                    anchor(100., 100., 80., 20.),
                    MENU,
                    viewport(800., 600.),
                    options()
                ),
                Placement {
                    side: Side::Bottom,
                    left: px(100.),
                    edge: Edge::Top(px(126.)),
                    width: px(200.),
                    max_height: px(466.),
                }
            );
        }

        #[test]
        fn flips_above_when_the_space_below_cannot_hold_it() {
            assert_eq!(
                place(
                    anchor(100., 560., 80., 20.),
                    MENU,
                    viewport(800., 600.),
                    options()
                ),
                Placement {
                    side: Side::Top,
                    left: px(100.),
                    edge: Edge::Bottom(px(46.)),
                    width: px(200.),
                    max_height: px(546.),
                }
            );
        }

        #[test]
        fn pins_a_top_side_popover_by_its_bottom_edge() {
            let placed = place(
                anchor(100., 400., 80., 20.),
                MENU,
                viewport(800., 600.),
                PopoverOptions {
                    side: Side::Top,
                    ..options()
                },
            );
            assert_eq!(placed.edge, Edge::Bottom(px(206.)));
        }

        #[test]
        fn keeps_a_menu_inside_the_trailing_viewport_edge() {
            let placed = place(
                anchor(700., 100., 80., 20.),
                MENU,
                viewport(800., 600.),
                options(),
            );
            assert_eq!(placed.left, px(592.));
        }

        #[test]
        fn aligns_to_the_anchors_center_and_trailing_edge() {
            let center = place(
                anchor(300., 100., 80., 20.),
                MENU,
                viewport(800., 600.),
                PopoverOptions {
                    align: Align::Center,
                    ..options()
                },
            );
            assert_eq!(center.left, px(240.));
            let end = place(
                anchor(400., 100., 80., 20.),
                MENU,
                viewport(800., 600.),
                PopoverOptions {
                    align: Align::End,
                    ..options()
                },
            );
            assert_eq!(end.left, px(280.));
        }

        #[test]
        fn caps_the_height_by_the_requested_maximum() {
            let placed = place(
                anchor(100., 100., 80., 20.),
                MENU,
                viewport(800., 600.),
                PopoverOptions {
                    max_height: Some(px(200.)),
                    ..options()
                },
            );
            assert_eq!(placed.max_height, px(200.));
        }

        #[test]
        fn keeps_the_minimum_height_when_neither_side_has_room() {
            assert_eq!(
                place(
                    anchor(100., 100., 80., 20.),
                    MENU,
                    viewport(800., 200.),
                    PopoverOptions {
                        side: Side::Top,
                        min_height: Some(px(180.)),
                        ..options()
                    },
                ),
                Placement {
                    side: Side::Top,
                    left: px(100.),
                    edge: Edge::Bottom(px(106.)),
                    width: px(200.),
                    max_height: px(180.),
                }
            );
        }

        #[test]
        fn narrows_a_popover_wider_than_the_viewport() {
            let placed = place(
                anchor(0., 100., 80., 20.),
                MENU,
                viewport(180., 600.),
                options(),
            );
            assert_eq!((placed.left, placed.width), (px(8.), px(164.)));
        }

        #[test]
        fn hangs_a_flyout_off_the_anchors_right_edge_overlapping_by_the_gap() {
            assert_eq!(
                place(
                    anchor(100., 100., 200., 24.),
                    size(px(240.), px(300.)),
                    viewport(800., 600.),
                    PopoverOptions {
                        side: Side::Right,
                        gap: px(-4.),
                        ..options()
                    },
                ),
                Placement {
                    side: Side::Right,
                    left: px(296.),
                    edge: Edge::Top(px(100.)),
                    width: px(240.),
                    max_height: px(492.),
                }
            );
        }

        #[test]
        fn flips_a_flyout_to_the_left_when_the_right_runs_out() {
            let placed = place(
                anchor(200., 100., 200., 24.),
                size(px(240.), px(300.)),
                viewport(420., 600.),
                PopoverOptions {
                    side: Side::Right,
                    gap: px(-4.),
                    ..options()
                },
            );
            assert_eq!((placed.side, placed.left), (Side::Left, px(8.)));
        }

        #[test]
        fn clamps_a_flyout_that_would_hang_below_the_viewport() {
            let placed = place(
                anchor(100., 560., 200., 24.),
                size(px(240.), px(300.)),
                viewport(800., 600.),
                PopoverOptions {
                    side: Side::Right,
                    ..options()
                },
            );
            assert_eq!(
                (placed.edge, placed.max_height),
                (Edge::Top(px(292.)), px(300.))
            );
        }

        #[gpui::test]
        fn the_surface_opens_under_its_anchor(cx: &mut TestAppContext) {
            let (_, cx) = open(cx);
            let body = cx.debug_bounds("menu-body").expect("the popover is drawn");
            assert_eq!(
                body.origin,
                point(px(101.), px(127.)),
                "1 px frame inside 100,126"
            );
            assert_eq!(body.size.width, px(198.));
        }

        #[gpui::test]
        fn a_press_inside_keeps_it_and_a_press_outside_dismisses_it(cx: &mut TestAppContext) {
            let (dismissed, cx) = open(cx);
            cx.simulate_click(point(px(150.), px(180.)), Modifiers::none());
            assert!(dismissed.borrow().is_empty());
            cx.simulate_click(point(px(600.), px(500.)), Modifiers::none());
            assert_eq!(*dismissed.borrow(), vec![Dismiss::Outside]);
            assert!(cx.debug_bounds("menu-body").is_none());
        }

        #[gpui::test]
        fn escape_dismisses_it(cx: &mut TestAppContext) {
            let (dismissed, cx) = open(cx);
            cx.simulate_keystrokes("escape");
            assert_eq!(*dismissed.borrow(), vec![Dismiss::Escape]);
        }
    }
}

struct InlineHost {
    open: bool,
    dismissed: Rc<RefCell<Vec<Dismiss>>>,
}

impl Render for InlineHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dismissed = self.dismissed.clone();
        let entity = cx.entity();
        div()
            .w(px(320.))
            .flex()
            .flex_col()
            .child(div().h(px(30.)))
            .when(self.open, |host| {
                host.child(
                    Popover::new("inline-menu", Anchor::Point(point(px(0.), px(0.))))
                        .inline(true)
                        .autofocus()
                        .options(PopoverOptions {
                            width: Some(px(200.)),
                            ..PopoverOptions::default()
                        })
                        .on_dismiss(move |reason, _, cx| {
                            dismissed.borrow_mut().push(reason);
                            entity.update(cx, |host, cx| {
                                host.open = false;
                                cx.notify();
                            });
                        })
                        .child(div().debug_selector(|| "inline-body".into()).h(px(50.))),
                )
            })
    }
}

#[gpui::test]
fn an_inline_popover_fills_its_host_in_flow_and_escape_still_dismisses_it(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        cx.set_reduce_motion(true);
    });
    let dismissed = Rc::new(RefCell::new(Vec::new()));
    let log = dismissed.clone();
    let (_, cx) = cx.add_window_view(move |_, _| InlineHost {
        open: true,
        dismissed: log,
    });
    cx.run_until_parked();
    let body = cx
        .debug_bounds("inline-body")
        .expect("the inline body is drawn");
    assert_eq!(
        body.origin,
        point(px(0.), px(30.)),
        "it sits below what comes before it"
    );
    assert_eq!(
        body.size.width,
        px(320.),
        "a hosted popover takes its host's width"
    );
    cx.simulate_keystrokes("escape");
    assert_eq!(*dismissed.borrow(), [Dismiss::Escape]);
}

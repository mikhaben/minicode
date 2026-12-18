use std::{cell::RefCell, rc::Rc, time::Duration};

use gpui::{
    Context, IntoElement, Modifiers, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, div, point, prelude::FluentBuilder, px,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::{
    menu::{self, ActionMenu, MenuItem},
    popover::{Align, Anchor, Dismiss},
};

#[derive(Debug, PartialEq)]
enum Event {
    Picked(&'static str),
    Closed(Dismiss),
}

struct Host {
    open: bool,
    edge: bool,
    events: Rc<RefCell<Vec<Event>>>,
}

fn leaf(label: &'static str, events: &Rc<RefCell<Vec<Event>>>) -> MenuItem {
    let events = events.clone();
    MenuItem::new(label, move |_, _| {
        events.borrow_mut().push(Event::Picked(label))
    })
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let events = self.events.clone();
        let host = cx.entity();
        let viewport = window.viewport_size();
        let anchor = if self.edge {
            point(viewport.width - px(12.), viewport.height - px(20.))
        } else {
            point(px(80.), px(40.))
        };
        div().size_full().when(self.open, |body| {
            body.child(
                ActionMenu::new(
                    "nested",
                    Anchor::Point(anchor),
                    "Actions",
                    move |reason, _, cx| {
                        events.borrow_mut().push(Event::Closed(reason));
                        host.update(cx, |host, cx| {
                            host.open = false;
                            cx.notify();
                        });
                    },
                )
                .align(if self.edge { Align::End } else { Align::Start })
                .width(px(180.))
                .entry(MenuItem::submenu(
                    "Editors",
                    vec![
                        leaf("Unavailable editor", &self.events).disabled(true),
                        leaf("Zed", &self.events),
                        MenuItem::submenu("More", vec![leaf("Other editor", &self.events)]),
                    ],
                ))
                .entry(leaf("Archive", &self.events))
                .entry(
                    MenuItem::submenu("Unavailable", vec![leaf("Never", &self.events)])
                        .disabled(true),
                ),
            )
        })
    }
}

fn open(edge: bool, cx: &mut TestAppContext) -> (Rc<RefCell<Vec<Event>>>, &mut VisualTestContext) {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        cx.set_reduce_motion(true);
        menu::bind_keys(cx);
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let log = events.clone();
    let (_, cx) = cx.add_window_view(|_, _| Host {
        open: true,
        edge,
        events: log,
    });
    cx.run_until_parked();
    (events, cx)
}

fn hover(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("drawn {selector}"));
    cx.simulate_mouse_move(bounds.center(), None, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn hovering_opens_the_child_and_a_child_click_is_not_an_outside_click(cx: &mut TestAppContext) {
    let (events, cx) = open(false, cx);
    hover("nested-item-0", cx);
    assert!(cx.debug_bounds("nested-items").is_some());
    assert!(cx.debug_bounds("nested-submenu-0-items").is_some());
    let disabled = cx
        .debug_bounds("nested-submenu-0-item-0")
        .expect("disabled child");
    cx.simulate_click(disabled.center(), Modifiers::none());
    let child = cx
        .debug_bounds("nested-submenu-0-item-1")
        .expect("enabled child");
    cx.simulate_click(child.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(*events.borrow(), [Event::Picked("Zed")]);
    assert!(cx.debug_bounds("nested-items").is_some());
    hover("nested-item-2", cx);
    assert!(cx.debug_bounds("nested-submenu-2-items").is_none());
}

#[gpui::test]
fn right_enters_the_child_left_returns_and_disabled_choices_are_skipped(cx: &mut TestAppContext) {
    let (events, cx) = open(false, cx);
    cx.simulate_keystrokes("right enter");
    assert_eq!(*events.borrow(), [Event::Picked("Zed")]);
    cx.simulate_keystrokes("left down right");
    assert_eq!(
        *events.borrow(),
        [Event::Picked("Zed")],
        "right never picks a leaf"
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(
        *events.borrow(),
        [Event::Picked("Zed"), Event::Picked("Archive")]
    );
}

#[gpui::test]
fn left_and_escape_close_one_level_and_restore_the_parent_keyboard_selection(
    cx: &mut TestAppContext,
) {
    let (events, cx) = open(false, cx);
    cx.simulate_keystrokes("right down right enter");
    assert_eq!(*events.borrow(), [Event::Picked("Other editor")]);
    assert!(
        cx.debug_bounds("nested-submenu-0-submenu-2-items")
            .is_some()
    );
    cx.simulate_keystrokes("left");
    assert!(
        cx.debug_bounds("nested-submenu-0-submenu-2-items")
            .is_none()
    );
    assert!(cx.debug_bounds("nested-submenu-0-items").is_some());
    cx.simulate_keystrokes("up enter escape");
    assert_eq!(
        *events.borrow(),
        [Event::Picked("Other editor"), Event::Picked("Zed")]
    );
    assert!(cx.debug_bounds("nested-submenu-0-items").is_none());
    assert!(cx.debug_bounds("nested-items").is_some());
    cx.simulate_keystrokes("escape");
    assert_eq!(
        events.borrow().last(),
        Some(&Event::Closed(Dismiss::Escape))
    );
    assert!(cx.debug_bounds("nested-items").is_none());
}

#[gpui::test]
fn the_pointer_can_cross_the_gap_but_abandoning_both_menus_closes_after_the_react_grace(
    cx: &mut TestAppContext,
) {
    let (_, cx) = open(false, cx);
    hover("nested-item-0", cx);
    let parent = cx.debug_bounds("nested-items").expect("parent");
    let child = cx.debug_bounds("nested-submenu-0-items").expect("child");
    assert!(child.left() > parent.right(), "{parent:?} {child:?}");
    cx.simulate_mouse_move(
        point((parent.right() + child.left()) / 2., parent.top() + px(10.)),
        None,
        Modifiers::none(),
    );
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(99));
    cx.run_until_parked();
    assert!(cx.debug_bounds("nested-submenu-0-items").is_some());
    hover("nested-submenu-0-item-1", cx);
    cx.executor().advance_clock(Duration::from_millis(101));
    cx.run_until_parked();
    assert!(cx.debug_bounds("nested-submenu-0-items").is_some());
    cx.simulate_mouse_move(point(px(20.), px(20.)), None, Modifiers::none());
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(101));
    cx.run_until_parked();
    assert!(cx.debug_bounds("nested-submenu-0-items").is_none());
    assert!(cx.debug_bounds("nested-items").is_some());
}

#[gpui::test]
fn a_child_flips_left_at_the_right_edge_and_stays_above_the_bottom_edge(cx: &mut TestAppContext) {
    let (events, cx) = open(true, cx);
    hover("nested-item-0", cx);
    let parent = cx.debug_bounds("nested-items").expect("parent");
    let child = cx
        .debug_bounds("nested-submenu-0-items")
        .expect("flipped child");
    let viewport = cx.update(|window, _| window.viewport_size());
    assert!(child.right() < parent.left(), "{parent:?} {child:?}");
    assert!(
        child.left() >= px(8.) && child.bottom() <= viewport.height - px(8.),
        "{child:?} {viewport:?}"
    );
    let pick = cx
        .debug_bounds("nested-submenu-0-item-1")
        .expect("flipped selection");
    cx.simulate_click(pick.center(), Modifiers::none());
    assert_eq!(*events.borrow(), [Event::Picked("Zed")]);
    cx.simulate_click(point(px(10.), px(10.)), Modifiers::none());
    assert_eq!(
        events.borrow().last(),
        Some(&Event::Closed(Dismiss::Outside))
    );
}

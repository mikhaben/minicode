use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, Modifiers, ParentElement, Pixels, Point,
    Render, ScrollDelta, ScrollWheelEvent, Styled, TestAppContext, VisualTestContext, Window, div,
    point, prelude::FluentBuilder, px, size,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::menu::{self, ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Align, Anchor, AnchorSlot, Dismiss, Side};

#[derive(Debug, PartialEq)]
enum Event {
    Selected(&'static str),
    Closed(Dismiss),
}

struct Host {
    open: bool,
    align: Align,
    slot: AnchorSlot,
    choices: bool,
    events: Rc<RefCell<Vec<Event>>>,
}

fn item(name: &'static str, events: &Rc<RefCell<Vec<Event>>>) -> MenuItem {
    let events = events.clone();
    MenuItem::new(name, move |_, _| {
        events.borrow_mut().push(Event::Selected(name))
    })
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let events = self.events.clone();
        let entity = cx.entity();
        div()
            .size_full()
            .child(
                div()
                    .absolute()
                    .left(px(300.))
                    .top(px(20.))
                    .w(px(80.))
                    .h(px(20.))
                    .child(self.slot.probe()),
            )
            .when(self.open, |host| {
                host.child(
                    ActionMenu::new(
                        "actions",
                        Anchor::Slot(self.slot.clone()),
                        "Session actions",
                        move |reason, _, cx| {
                            events.borrow_mut().push(Event::Closed(reason));
                            entity.update(cx, |host, cx| {
                                host.open = false;
                                cx.notify();
                            });
                        },
                    )
                    .align(self.align)
                    .header(div().debug_selector(|| "actions-header".into()).h(px(24.)))
                    .entry(MenuEntry::Heading("Session".into()))
                    .entry(item("Rename", &self.events).disabled(true))
                    .entry(item("Pin", &self.events).hint("Keeps it at the top"))
                    .entry(MenuEntry::Separator)
                    .entry(item("Archive", &self.events).danger(true))
                    .entry(item("New session", &self.events).shortcut("\u{2318}N"))
                    .entry(
                        item("Merge", &self.events)
                            .disabled(true)
                            .hint("Needs a clean worktree"),
                    )
                    .when(self.choices, |menu| {
                        menu.entry(MenuEntry::Separator)
                            .entry(item("All machines", &self.events).selected(true))
                            .entry(
                                item("Studio", &self.events)
                                    .badge("This Mac")
                                    .selected(false),
                            )
                            .entry(item(LONG_LABEL, &self.events).selected(true))
                    }),
                )
            })
    }
}

fn open(cx: &mut TestAppContext) -> (Rc<RefCell<Vec<Event>>>, &mut VisualTestContext) {
    open_aligned(Align::End, cx)
}

fn open_aligned(
    align: Align,
    cx: &mut TestAppContext,
) -> (Rc<RefCell<Vec<Event>>>, &mut VisualTestContext) {
    open_with(align, false, cx)
}

fn open_with(
    align: Align,
    choices: bool,
    cx: &mut TestAppContext,
) -> (Rc<RefCell<Vec<Event>>>, &mut VisualTestContext) {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        cx.set_reduce_motion(true);
        menu::bind_keys(cx);
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let log = events.clone();
    let (_, cx) = cx.add_window_view(move |_, _| Host {
        open: true,
        align,
        slot: AnchorSlot::default(),
        choices,
        events: log,
    });
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    (events, cx)
}

#[gpui::test]
fn leaving_a_row_for_non_row_content_does_not_leave_an_active_fill(cx: &mut TestAppContext) {
    let (_, cx) = open(cx);
    let row = cx.debug_bounds("actions-item-2").expect("Pin row");
    let header = cx.debug_bounds("actions-header").expect("non-row header");
    cx.simulate_mouse_move(row.center(), None, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_move(header.center(), None, Modifiers::none());
    cx.run_until_parked();
    let filled = cx.update(|window, cx| {
        let theme = minicode_ui::theme(cx);
        let scale = window.scale_factor();
        window.painted_quads().iter().any(|quad| {
            [theme.fill_selected, theme.fill_subtle, theme.fill_control]
                .into_iter()
                .any(|fill| quad.background.as_solid() == Some(fill))
                && (quad.bounds.origin.y.0 / scale - f32::from(row.top())).abs() < 0.5
                && (quad.bounds.size.height.0 / scale - f32::from(row.size.height)).abs() < 0.5
        })
    });
    assert!(
        !filled,
        "a mouse hover cannot become a persistent keyboard-active row"
    );
}

struct GapRow {
    open: bool,
    slot: AnchorSlot,
}

impl Render for GapRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .debug_selector(|| "trigger".into())
                    .w(px(80.))
                    .h(px(28.))
                    .child(self.slot.probe()),
            )
            .when(self.open, |row| {
                row.child(
                    ActionMenu::new(
                        "mute",
                        Anchor::Slot(self.slot.clone()),
                        "Mute notifications",
                        move |_, _, cx| {
                            entity.update(cx, |row, cx| {
                                row.open = false;
                                cx.notify();
                            })
                        },
                    )
                    .entry(MenuItem::new("For 1 hour", |_, _| {})),
                )
            })
            .child(
                div()
                    .debug_selector(|| "after".into())
                    .w(px(40.))
                    .h(px(28.)),
            )
    }
}

const SMALL_WINDOW: f32 = 320.;
const LONG_LABEL: &str = "minicode-frontend-minibot-integration-desktop-preview-checkout";
const LONG_MENU: usize = 30;
const LAST_ITEM: &str = "edge-item-29";

struct Edge {
    anchor: EdgeAnchor,
    slot: AnchorSlot,
}

#[derive(Clone, Copy)]
enum EdgeAnchor {
    Trigger { left: f32, top: f32 },
    Pointer(Point<Pixels>),
}

impl Render for Edge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (anchor, trigger) = match self.anchor {
            EdgeAnchor::Trigger { left, top } => (
                Anchor::Slot(self.slot.clone()),
                Some(
                    div()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(40.))
                        .h(px(20.))
                        .child(self.slot.probe()),
                ),
            ),
            EdgeAnchor::Pointer(at) => (Anchor::Point(at), None),
        };
        let pointer = matches!(self.anchor, EdgeAnchor::Pointer(_));
        div().size_full().children(trigger).child(
            ActionMenu::new("edge", anchor, "Project actions", |_, _, _| {})
                .when(pointer, |menu| {
                    menu.side(Side::Right, px(0.)).align(Align::Start)
                })
                .entries((0..LONG_MENU).map(|index| {
                    MenuEntry::Item(MenuItem::new(format!("Choice {index}"), |_, _| {}))
                })),
        )
    }
}

fn open_at_edge(anchor: EdgeAnchor, cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        cx.set_reduce_motion(true);
        menu::bind_keys(cx);
    });
    let (_, cx) = cx.add_window_view(move |_, _| Edge {
        anchor,
        slot: AnchorSlot::default(),
    });
    cx.simulate_resize(size(px(SMALL_WINDOW), px(SMALL_WINDOW)));
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
    }
    cx.run_until_parked();
    cx
}

fn surface(cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.debug_bounds("edge-items")
        .expect("the menu's items are drawn")
}

fn assert_inside_window(menu: Bounds<Pixels>) {
    let window = px(SMALL_WINDOW);
    assert!(
        menu.top() >= px(0.)
            && menu.left() >= px(0.)
            && menu.bottom() <= window
            && menu.right() <= window,
        "{menu:?} leaves the {SMALL_WINDOW} pt window"
    );
}

fn scrolls_to_its_last_item(cx: &mut VisualTestContext) {
    let menu = surface(cx);
    assert!(
        cx.debug_bounds(LAST_ITEM).is_none(),
        "the virtual list does not lay out its off-screen last item"
    );
    for _ in 0..20 {
        cx.simulate_event(ScrollWheelEvent {
            position: menu.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-200.))),
            ..Default::default()
        });
        cx.run_until_parked();
    }
    let shown = cx
        .debug_bounds(LAST_ITEM)
        .expect("the last item is laid out");
    assert!(
        shown.bottom() <= menu.bottom() && shown.top() >= menu.top(),
        "{shown:?} scrolled into {menu:?}"
    );
}

mod ui {
    mod menu_fit {
        use super::super::*;

        #[gpui::test]
        fn a_long_menu_off_a_trigger_near_the_bottom_right_flips_above_it_and_scrolls(
            cx: &mut TestAppContext,
        ) {
            let cx = open_at_edge(
                EdgeAnchor::Trigger {
                    left: SMALL_WINDOW - 50.,
                    top: SMALL_WINDOW - 40.,
                },
                cx,
            );
            let menu = surface(cx);
            assert_inside_window(menu);
            assert!(
                menu.bottom() <= px(SMALL_WINDOW - 40.),
                "the menu sits above its trigger: {menu:?}"
            );
            scrolls_to_its_last_item(cx);
        }

        #[gpui::test]
        fn a_long_context_menu_near_the_bottom_right_stays_right_of_the_pointer_shifted_up(
            cx: &mut TestAppContext,
        ) {
            let at = point(px(40.), px(SMALL_WINDOW - 30.));
            let cx = open_at_edge(EdgeAnchor::Pointer(at), cx);
            let menu = surface(cx);
            assert_inside_window(menu);
            assert!(menu.left() >= at.x, "right of the pointer: {menu:?}");
            assert!(menu.top() < at.y, "shifted up from the pointer: {menu:?}");
            scrolls_to_its_last_item(cx);
        }

        #[gpui::test]
        fn a_context_menu_near_the_right_edge_flips_left_of_the_pointer(cx: &mut TestAppContext) {
            let at = point(px(SMALL_WINDOW - 20.), px(20.));
            let cx = open_at_edge(EdgeAnchor::Pointer(at), cx);
            let menu = surface(cx);
            assert_inside_window(menu);
            assert!(menu.right() <= at.x, "left of the pointer: {menu:?}");
        }
    }

    mod menu {
        use super::super::*;

        #[gpui::test]
        fn enter_selects_the_first_enabled_item(cx: &mut TestAppContext) {
            let (events, cx) = open(cx);
            cx.simulate_keystrokes("enter");
            assert_eq!(*events.borrow(), vec![Event::Selected("Pin")]);
        }

        #[gpui::test]
        fn no_row_is_active_on_open_and_arrows_begin_at_the_first_enabled_item(
            cx: &mut TestAppContext,
        ) {
            let (events, cx) = open(cx);
            cx.simulate_keystrokes("down enter");
            cx.simulate_keystrokes("down enter");
            cx.simulate_keystrokes("up enter");
            cx.simulate_keystrokes("end enter home enter");
            assert_eq!(
                *events.borrow(),
                vec![
                    Event::Selected("Pin"),
                    Event::Selected("Archive"),
                    Event::Selected("Pin"),
                    Event::Selected("New session"),
                    Event::Selected("Pin"),
                ]
            );
        }

        #[gpui::test]
        fn a_click_selects_an_item_but_not_a_disabled_one(cx: &mut TestAppContext) {
            let (events, cx) = open(cx);
            let rename = cx.debug_bounds("actions-item-1");
            let archive = cx.debug_bounds("actions-item-4");
            let (Some(rename), Some(archive)) = (rename, archive) else {
                panic!("items are drawn with debug selectors");
            };
            cx.simulate_click(rename.center(), Modifiers::none());
            cx.simulate_click(archive.center(), Modifiers::none());
            assert_eq!(*events.borrow(), vec![Event::Selected("Archive")]);
        }

        #[gpui::test]
        fn escape_closes_the_menu(cx: &mut TestAppContext) {
            let (events, cx) = open(cx);
            cx.simulate_keystrokes("escape");
            assert_eq!(*events.borrow(), vec![Event::Closed(Dismiss::Escape)]);
        }

        #[gpui::test]
        fn the_header_sits_above_the_items(cx: &mut TestAppContext) {
            let (_, cx) = open(cx);
            let header = cx.debug_bounds("actions-header").expect("header bounds");
            let first = cx.debug_bounds("actions-item-1").expect("item bounds");
            assert!(header.bottom() <= first.top(), "{header:?} {first:?}");
        }

        #[gpui::test]
        fn a_start_aligned_menu_opens_from_the_anchors_left_edge(cx: &mut TestAppContext) {
            let (_, cx) = open_aligned(Align::Start, cx);
            let start = cx.debug_bounds("actions-item-2").expect("item bounds");
            assert!(start.left() >= px(300.), "{start:?}");
        }

        #[gpui::test]
        fn an_end_aligned_menu_ends_at_the_anchors_right_edge(cx: &mut TestAppContext) {
            let (_, cx) = open_aligned(Align::End, cx);
            let end = cx.debug_bounds("actions-item-2").expect("item bounds");
            assert!(end.right() <= px(380.) && end.left() < px(300.), "{end:?}");
        }

        #[gpui::test]
        fn a_shortcut_sits_on_its_labels_line_at_the_rows_end(cx: &mut TestAppContext) {
            let (_, cx) = open(cx);
            let archive = cx.debug_bounds("actions-item-4").expect("archive row");
            let row = cx.debug_bounds("actions-item-5").expect("new session row");
            let shortcut = cx
                .debug_bounds("actions-item-5-shortcut")
                .expect("the shortcut is drawn");
            assert!(
                (f32::from(row.size.height) - f32::from(archive.size.height)).abs() <= 0.5,
                "one line tall: {row:?} beside {archive:?}"
            );
            assert!(
                shortcut.top() >= row.top() && shortcut.bottom() <= row.bottom(),
                "{shortcut:?} in {row:?}"
            );
            assert!(
                shortcut.left() > row.center().x
                    && (row.right() - shortcut.right() - px(8.)).abs() <= px(1.),
                "ends at the row padding when no row in its section is a choice: {shortcut:?} in {row:?}"
            );
        }

        #[gpui::test]
        fn a_disabled_item_shows_its_reason_and_never_hovers(cx: &mut TestAppContext) {
            let (events, cx) = open(cx);
            let theme = derive_theme(&DEFAULT_APPEARANCE);
            let merge = cx.debug_bounds("actions-item-6").expect("merge row");
            let archive = cx.debug_bounds("actions-item-4").expect("archive row");
            assert!(
                merge.size.height > archive.size.height,
                "the reason adds a line"
            );
            let fills_row = |cx: &mut VisualTestContext, row: gpui::Bounds<gpui::Pixels>| {
                cx.update(|window, _| {
                    let scale = window.scale_factor();
                    window.painted_quads().iter().any(|quad| {
                        quad.background.as_solid() == Some(theme.fill_subtle)
                            && (quad.bounds.origin.y.0 / scale - f32::from(row.top())).abs() < 0.5
                            && (quad.bounds.size.height.0 / scale - f32::from(row.size.height))
                                .abs()
                                < 0.5
                    })
                })
            };
            cx.simulate_mouse_move(archive.center(), None, Modifiers::none());
            cx.run_until_parked();
            assert!(fills_row(cx, archive), "an enabled item hovers fill-subtle");
            cx.simulate_mouse_move(merge.center(), None, Modifiers::none());
            cx.run_until_parked();
            assert!(!fills_row(cx, merge), "a disabled item does not hover");
            cx.simulate_click(merge.center(), Modifiers::none());
            assert!(events.borrow().is_empty());
        }

        #[gpui::test]
        fn opening_a_menu_in_a_gapped_row_moves_nothing_beside_it(cx: &mut TestAppContext) {
            cx.update(|cx| {
                cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
                cx.set_reduce_motion(true);
                menu::bind_keys(cx);
            });
            let (row, cx) = cx.add_window_view(|_, _| GapRow {
                open: false,
                slot: AnchorSlot::default(),
            });
            cx.run_until_parked();
            let closed = cx.debug_bounds("after").expect("after");
            row.update(cx, |row, cx| {
                row.open = true;
                cx.notify();
            });
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            assert!(cx.debug_bounds("mute-item-0").is_some(), "the menu opened");
            assert_eq!(cx.debug_bounds("after").expect("after"), closed);
        }

        #[gpui::test]
        fn a_choice_shows_a_tick_when_selected_and_a_badge_after_its_label(
            cx: &mut TestAppContext,
        ) {
            let (_, cx) = open_with(Align::End, true, cx);
            let all = cx.debug_bounds("actions-item-8").expect("item bounds");
            let all_tick = cx
                .debug_bounds("actions-item-8-tick")
                .expect("a selected choice has a tick");
            let studio_tick = cx
                .debug_bounds("actions-item-9-tick")
                .expect("an unselected choice keeps the tick's room");
            assert!(cx.debug_bounds("actions-item-8-check").is_some());
            assert!(cx.debug_bounds("actions-item-9-check").is_none());
            assert!(
                cx.debug_bounds("actions-item-2-tick").is_none(),
                "a section without choices reserves no trailing check column"
            );
            assert_eq!(all_tick.left(), studio_tick.left(), "ticks line up");
            assert!(
                all_tick.right() <= all.right() && all_tick.left() > all.center().x,
                "the tick ends the row: {all_tick:?} in {all:?}"
            );
            let badge = cx
                .debug_bounds("actions-item-9-badge")
                .expect("the badge is drawn");
            assert!(
                badge.left() > all.left() && badge.right() < studio_tick.left(),
                "the badge sits between the label and the tick: {badge:?}"
            );
            assert_eq!(badge.size.height, px(18.));
        }

        #[gpui::test]
        fn a_long_label_ends_with_an_ellipsis_before_the_tick_inside_the_menu(
            cx: &mut TestAppContext,
        ) {
            let (_, cx) = open_with(Align::End, true, cx);
            let menu = cx.debug_bounds("actions-items").expect("the menu is drawn");
            let row = cx.debug_bounds("actions-item-10").expect("the long row");
            let label = cx
                .debug_bounds("actions-item-10-label")
                .expect("the long label");
            let tick = cx
                .debug_bounds("actions-item-10-tick")
                .expect("the long row's tick");
            assert!(
                label.right() <= tick.left(),
                "the label ends before the tick: {label:?} {tick:?}"
            );
            for part in [row, label, tick] {
                assert!(
                    part.left() >= menu.left() && part.right() <= menu.right(),
                    "{part:?} stays inside the menu {menu:?}"
                );
            }
            let short = cx
                .debug_bounds("actions-item-8-tick")
                .expect("a short row's tick");
            assert_eq!(tick.left(), short.left(), "the tick keeps its column");
        }
    }
}

struct StatusRows {
    slot: AnchorSlot,
    events: Rc<RefCell<Vec<Event>>>,
}

fn red_mark() -> gpui::AnyElement {
    div().size(px(8.)).bg(gpui::red()).into_any_element()
}

impl Render for StatusRows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(
                div()
                    .absolute()
                    .left(px(300.))
                    .top(px(20.))
                    .w(px(80.))
                    .h(px(20.))
                    .child(self.slot.probe()),
            )
            .child(
                ActionMenu::new(
                    "status",
                    Anchor::Slot(self.slot.clone()),
                    "Account actions",
                    |_, _, _| {},
                )
                .entry(
                    item("Activating Pi", &self.events)
                        .leading(|_| red_mark())
                        .progress(),
                )
                .entry(
                    item("Rename", &self.events)
                        .leading(|_| red_mark())
                        .disabled(true),
                )
                .entry(item("Forget", &self.events).leading(|_| red_mark())),
            )
    }
}

fn red_mark_alpha(cx: &mut VisualTestContext, selector: &'static str) -> f32 {
    let row = cx.debug_bounds(selector).expect("the row is drawn");
    cx.update(|window, _| {
        let scale = window.scale_factor();
        let red = gpui::red();
        window
            .painted_quads()
            .iter()
            .filter_map(|quad| {
                let fill = quad.background.as_solid()?;
                let at = point(
                    px(quad.bounds.origin.x.0 / scale + 1.),
                    px(quad.bounds.origin.y.0 / scale + 1.),
                );
                (row.contains(&at) && fill.h == red.h && fill.s == red.s && fill.l == red.l)
                    .then_some(fill.a)
            })
            .next()
            .expect("the row's red mark is painted")
    })
}

#[gpui::test]
fn a_progress_row_is_drawn_undimmed_but_neither_clicks_nor_arrows_select_it(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        cx.set_reduce_motion(true);
        menu::bind_keys(cx);
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let log = events.clone();
    let (_, cx) = cx.add_window_view(move |_, _| StatusRows {
        slot: AnchorSlot::default(),
        events: log,
    });
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        red_mark_alpha(cx, "status-item-1") < 1.,
        "a disabled row is dimmed"
    );
    assert_eq!(
        red_mark_alpha(cx, "status-item-0"),
        1.,
        "a progress row reads as status, not as an unavailable option"
    );
    let progress = cx.debug_bounds("status-item-0").expect("progress row");
    cx.simulate_click(progress.center(), Modifiers::none());
    assert!(events.borrow().is_empty(), "{:?}", events.borrow());
    cx.simulate_keystrokes("down enter");
    assert_eq!(*events.borrow(), vec![Event::Selected("Forget")]);
}

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Bounds, Context, Hsla, InteractiveElement, IntoElement, KeyUpEvent, Keystroke, Modifiers,
    MouseButton, ParentElement, Pixels, Render, Styled, TestAppContext, VisualTestContext, Window,
    div, point, px,
};
use minicode_theme::{DEFAULT_APPEARANCE, Theme, derive_theme};
use minicode_ui::{Button, HugeIcon, IconButton};

struct Row {
    clicks: Rc<Cell<u32>>,
    disabled: bool,
}

impl Render for Row {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let clicks = self.clicks.clone();
        div()
            .flex()
            .items_start()
            .gap(px(8.))
            .child(
                div().debug_selector(|| "primary".into()).child(
                    Button::primary("send", "Send")
                        .disabled(self.disabled)
                        .on_click(move |_, _, _| clicks.set(clicks.get() + 1)),
                ),
            )
            .child(
                div()
                    .debug_selector(|| "icon".into())
                    .child(IconButton::new("close", HugeIcon::X, px(14.), "Close")),
            )
            .child(
                div()
                    .debug_selector(|| "outline".into())
                    .child(Button::outline("settings", "Open System Settings")),
            )
            .child(
                div().debug_selector(|| "small-icon".into()).child(
                    IconButton::new("more", HugeIcon::X, px(14.), "More")
                        .size(minicode_ui::IconButtonSize::Medium),
                ),
            )
    }
}

fn open(disabled: bool, cx: &mut TestAppContext) -> (Rc<Cell<u32>>, Theme, &mut VisualTestContext) {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    cx.update(|cx| cx.set_global(theme));
    let clicks = Rc::new(Cell::new(0));
    let row_clicks = clicks.clone();
    let (_, cx) = cx.add_window_view(move |_, _| Row {
        clicks: row_clicks,
        disabled,
    });
    cx.run_until_parked();
    (clicks, theme, cx)
}

fn fills(cx: &mut VisualTestContext) -> Vec<gpui::Hsla> {
    cx.update(|window, _| {
        window
            .painted_quads()
            .iter()
            .filter_map(|quad| quad.background.as_solid())
            .collect()
    })
}

fn fill_bounds(cx: &mut VisualTestContext, fill: Hsla) -> Vec<Bounds<Pixels>> {
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .filter(|quad| {
                quad.background.as_solid().is_some_and(|painted| {
                    painted.h == fill.h && painted.s == fill.s && painted.l == fill.l
                })
            })
            .map(|quad| {
                Bounds::new(
                    point(
                        px(quad.bounds.origin.x.0 / scale),
                        px(quad.bounds.origin.y.0 / scale),
                    ),
                    gpui::size(
                        px(quad.bounds.size.width.0 / scale),
                        px(quad.bounds.size.height.0 / scale),
                    ),
                )
            })
            .collect()
    })
}

fn press_enter(cx: &mut VisualTestContext) {
    let enter = Keystroke::parse("enter").expect("enter parses");
    cx.simulate_keystrokes("enter");
    cx.simulate_event(KeyUpEvent { keystroke: enter });
    cx.run_until_parked();
}

fn ring_count(theme: &Theme, cx: &mut VisualTestContext) -> usize {
    cx.update(|window, _| {
        window
            .painted_quads()
            .iter()
            .filter(|quad| quad.border_color == theme.accent && quad.border_widths.top.0 > 0.)
            .map(|quad| quad.bounds)
            .fold(Vec::new(), |mut rings, bounds| {
                if !rings.contains(&bounds) {
                    rings.push(bounds);
                }
                rings
            })
            .len()
    })
}

mod ui {
    mod button {
        use super::super::*;

        #[gpui::test]
        fn a_primary_button_is_28_px_accent_and_turns_accent_hover_under_the_pointer(
            cx: &mut TestAppContext,
        ) {
            let (clicks, theme, cx) = open(false, cx);
            let bounds = cx.debug_bounds("primary").expect("primary bounds");
            assert_eq!(bounds.size.height, px(28.));
            cx.simulate_mouse_move(bounds.center(), None, Modifiers::none());
            cx.simulate_mouse_move(point(px(200.), px(60.)), None, Modifiers::none());
            cx.run_until_parked();
            assert!(
                fills(cx).contains(&theme.accent),
                "{:?} not in {:?}",
                theme.accent,
                fills(cx)
            );
            cx.simulate_mouse_move(bounds.center(), None, Modifiers::none());
            cx.run_until_parked();
            assert!(fills(cx).contains(&theme.accent_hover));
            cx.simulate_click(bounds.center(), Modifiers::none());
            assert_eq!(clicks.get(), 1);
            let icon = cx.debug_bounds("icon").expect("icon bounds");
            let small = cx.debug_bounds("small-icon").expect("small icon bounds");
            assert_eq!((small.size.width, small.size.height), (px(24.), px(24.)));
            assert_eq!((icon.size.width, icon.size.height), (px(26.), px(26.)));
        }

        #[gpui::test]
        fn an_outline_button_is_a_26_px_bordered_transparent_button_that_fills_on_hover(
            cx: &mut TestAppContext,
        ) {
            let (_, theme, cx) = open(false, cx);
            let bounds = cx.debug_bounds("outline").expect("outline bounds");
            assert_eq!(bounds.size.height, px(26.));
            let bordered = |cx: &mut VisualTestContext| {
                cx.update(|window, _| {
                    let height = px(26.).scale(window.scale_factor());
                    window
                        .painted_quads()
                        .iter()
                        .filter(|quad| {
                            quad.border_color == theme.stroke_control
                                && quad.border_widths.top.0 > 0.
                                && quad.bounds.size.height == height
                        })
                        .map(|quad| quad.background.as_solid())
                        .collect::<Vec<_>>()
                })
            };
            let at_rest = bordered(cx);
            assert!(!at_rest.is_empty(), "a bordered box");
            assert!(
                at_rest
                    .iter()
                    .all(|fill| fill.is_none_or(|fill| fill.a == 0.)),
                "transparent at rest: {at_rest:?}"
            );
            assert!(!fills(cx).contains(&theme.fill_control));
            cx.simulate_mouse_move(bounds.center(), None, Modifiers::none());
            cx.run_until_parked();
            assert!(fills(cx).contains(&theme.fill_control));
        }

        #[gpui::test]
        fn a_disabled_button_ignores_clicks_and_never_hovers(cx: &mut TestAppContext) {
            let (clicks, theme, cx) = open(true, cx);
            let bounds = cx.debug_bounds("primary").expect("primary bounds");
            cx.simulate_mouse_move(bounds.center(), None, Modifiers::none());
            cx.simulate_click(bounds.center() + point(px(0.), px(0.)), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(clicks.get(), 0);
            assert!(!fills(cx).contains(&theme.accent_hover));
        }

        #[gpui::test]
        fn keyboard_focus_rings_the_button_and_enter_clicks_it(cx: &mut TestAppContext) {
            let (clicks, theme, cx) = open(false, cx);
            assert_eq!(ring_count(&theme, cx), 0);
            cx.update(|window, cx| window.focus_next(cx));
            press_enter(cx);
            assert_eq!(clicks.get(), 1);
            assert_eq!(
                ring_count(&theme, cx),
                1,
                "a keyboard-focused button shows its ring"
            );
            let bounds = cx.debug_bounds("primary").expect("primary bounds");
            cx.simulate_click(bounds.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(clicks.get(), 2);
            assert_eq!(ring_count(&theme, cx), 0, "a pointer press hides the ring");
        }

        #[gpui::test]
        fn a_pressed_button_shrinks_its_fill_to_97_percent_about_its_centre_until_release(
            cx: &mut TestAppContext,
        ) {
            let (_, theme, cx) = open(false, cx);
            let bounds = cx.debug_bounds("primary").expect("primary bounds");
            cx.simulate_mouse_move(bounds.center(), None, Modifiers::none());
            cx.run_until_parked();
            assert_eq!(fill_bounds(cx, theme.accent_hover), [bounds]);
            cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
            let [pressed] = fill_bounds(cx, theme.accent_hover)[..] else {
                panic!(
                    "one pressed fill, got {:?}",
                    fill_bounds(cx, theme.accent_hover)
                );
            };
            let device_pixel = cx.update(|window, _| 1. / window.scale_factor());
            for (actual, expected) in [
                (pressed.size.width, bounds.size.width * 0.97),
                (pressed.size.height, bounds.size.height * 0.97),
                (pressed.center().x, bounds.center().x),
                (pressed.center().y, bounds.center().y),
            ] {
                assert!(
                    (f32::from(actual) - f32::from(expected)).abs() <= device_pixel,
                    "{pressed:?} is not {bounds:?} scaled to 0.97"
                );
            }
            cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
            assert_eq!(fill_bounds(cx, theme.accent_hover), [bounds]);
        }

        #[gpui::test]
        fn a_disabled_button_keeps_its_fill_whole_under_a_press(cx: &mut TestAppContext) {
            let (_, theme, cx) = open(true, cx);
            let bounds = cx.debug_bounds("primary").expect("primary bounds");
            cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
            let within: Vec<_> = fill_bounds(cx, theme.accent)
                .into_iter()
                .filter(|fill| bounds.contains(&fill.center()))
                .collect();
            assert_eq!(within, [bounds]);
        }

        #[gpui::test]
        fn a_disabled_focusable_icon_button_stays_inert_non_pressable_and_unhovered(
            cx: &mut TestAppContext,
        ) {
            struct NavPair {
                back_clicks: Rc<Cell<u32>>,
                forward_clicks: Rc<Cell<u32>>,
            }
            impl Render for NavPair {
                fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                    let back_clicks = self.back_clicks.clone();
                    let forward_clicks = self.forward_clicks.clone();
                    div()
                        .flex()
                        .items_start()
                        .gap(px(4.))
                        .child(
                            div().debug_selector(|| "nav-back".into()).child(
                                IconButton::new("nav-back-btn", HugeIcon::X, px(14.), "Back")
                                    .disabled(false)
                                    .disabled_focusable(true)
                                    .on_click(move |_, _, _| {
                                        back_clicks.set(back_clicks.get() + 1)
                                    }),
                            ),
                        )
                        .child(
                            div().debug_selector(|| "nav-forward".into()).child(
                                IconButton::new("nav-forward-btn", HugeIcon::X, px(14.), "Forward")
                                    .disabled(true)
                                    .disabled_focusable(true)
                                    .on_click(move |_, _, _| {
                                        forward_clicks.set(forward_clicks.get() + 1)
                                    }),
                            ),
                        )
                }
            }
            let theme = derive_theme(&DEFAULT_APPEARANCE);
            cx.update(|cx| {
                cx.set_global(theme);
                minicode_ui::locator::start_locating(cx);
            });
            let back_clicks = Rc::new(Cell::new(0));
            let forward_clicks = Rc::new(Cell::new(0));
            let (_, cx) = cx.add_window_view({
                let back_clicks = back_clicks.clone();
                let forward_clicks = forward_clicks.clone();
                move |_, _| NavPair {
                    back_clicks,
                    forward_clicks,
                }
            });
            let located = cx.update(minicode_ui::locator::fresh_frame);
            let back = located
                .iter()
                .find(|entry| entry.id.as_deref() == Some("nav-back-btn"))
                .expect("enabled icon button");
            let forward = located
                .iter()
                .find(|entry| entry.id.as_deref() == Some("nav-forward-btn"))
                .expect("disabled icon button");
            assert_eq!(back.target, minicode_ui::locator::Target::Press);
            assert_eq!(
                forward.target,
                minicode_ui::locator::Target::Surface,
                "disabled icon button is not a pressable locator target"
            );
            let forward_bounds = cx.debug_bounds("nav-forward").expect("forward bounds");
            cx.simulate_mouse_move(forward_bounds.center(), None, Modifiers::none());
            cx.simulate_click(forward_bounds.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(forward_clicks.get(), 0);
            assert!(
                !fills(cx).contains(&theme.fill_control),
                "disabled icon button does not paint hover fill"
            );
            let back_bounds = cx.debug_bounds("nav-back").expect("back bounds");
            cx.simulate_click(back_bounds.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(back_clicks.get(), 1);
        }
    }
}

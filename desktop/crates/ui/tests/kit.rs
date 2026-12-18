use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Bounds, Context, Entity, Hsla, InteractiveElement, IntoElement, KeyUpEvent, Keystroke,
    Modifiers, ParentElement, Pixels, Render, SharedString, Styled, TestAppContext,
    VisualTestContext, Window, div, point, px,
};
use minicode_theme::{DEFAULT_APPEARANCE, Theme, derive_theme};
use minicode_ui::controls::{
    CustomSwatch, Facts, ListDensity, SettingsGroup, SettingsListRow, SettingsLook, SettingsRow,
    SwatchLook, Swatches, Toggle, ToggleLook,
};
use minicode_ui::{Badge, BadgeTone, Button, ButtonSize, HugeIcon, IconButton, IconButtonSize};

struct Kit {
    clicks: Rc<Cell<u32>>,
    on: bool,
}

fn boxed(selector: &'static str, child: impl IntoElement) -> impl IntoElement {
    div().debug_selector(move || selector.into()).child(child)
}

impl Render for Kit {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        let clicks = self.clicks.clone();
        let icon_clicks = self.clicks.clone();
        let loading_clicks = self.clicks.clone();
        let entity = cx.entity();
        let swatches = (0..7)
            .map(|index| {
                (
                    theme.accent.opacity(0.5 + index as f32 * 0.05),
                    SharedString::from(format!("Colour {index}")),
                )
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.))
            .p(px(8.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(boxed(
                        "secondary",
                        Button::secondary("secondary", "Restart")
                            .icon(HugeIcon::RotateCw)
                            .on_click(move |_, _, _| clicks.set(clicks.get() + 1)),
                    ))
                    .child(boxed("ghost", Button::ghost("ghost", "Cancel")))
                    .child(boxed(
                        "quiet",
                        Button::quiet("quiet", "Restore defaults").size(ButtonSize::Compact),
                    ))
                    .child(boxed(
                        "danger",
                        Button::secondary("danger", "Delete").danger(true),
                    ))
                    .child(boxed(
                        "compact",
                        Button::primary("compact", "Save").size(ButtonSize::Compact),
                    ))
                    .child(boxed(
                        "loading",
                        Button::primary("loading", "Start").loading(true).on_click(
                            move |_, _, _| loading_clicks.set(loading_clicks.get() + 100),
                        ),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(boxed(
                        "icon",
                        IconButton::new("copy", HugeIcon::Copy, px(14.), "Copy path")
                            .on_click(move |_, _, _| icon_clicks.set(icon_clicks.get() + 10)),
                    ))
                    .child(boxed(
                        "icon-disabled",
                        IconButton::new("edit", HugeIcon::Pencil, px(14.), "Edit")
                            .size(IconButtonSize::Large)
                            .disabled(true),
                    )),
            )
            .child(Badge::new("badge", "Running").tone(BadgeTone::Ok).dot(true))
            .child(
                Toggle::new("toggle", "Sounds", self.on, ToggleLook::minicode(&theme)).on_change(
                    move |on, _, cx| {
                        entity.update(cx, |kit, cx| {
                            kit.on = on;
                            cx.notify();
                        })
                    },
                ),
            )
            .child(
                div().w(px(320.)).child(boxed(
                    "facts",
                    Facts::new()
                        .row("System", Some("macOS 26"))
                        .row("Port", None::<&str>)
                        .row("Backend build", Some("abc123")),
                )),
            )
            .child(
                div().w(px(320.)).child(boxed(
                    "group",
                    SettingsGroup::new(SettingsLook::minicode(&theme))
                        .row(SettingsRow::new("Sounds"))
                        .list_row(
                            SettingsListRow::new()
                                .density(ListDensity::Table)
                                .child("App: Search"),
                        )
                        .empty("No matching bindings"),
                )),
            )
            .child(div().w(px(192.)).child(boxed(
                "swatches",
                Swatches::new("accent", swatches, Some(0), SwatchLook::minicode(&theme)).custom(
                    CustomSwatch {
                        colour: None,
                        open: false,
                        on_toggle: Rc::new(|_, _| {}),
                    },
                ),
            )))
    }
}

fn open(
    reduce_motion: bool,
    cx: &mut TestAppContext,
) -> (Rc<Cell<u32>>, Theme, Entity<Kit>, &mut VisualTestContext) {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_global(theme);
        cx.set_reduce_motion(reduce_motion);
    });
    let clicks = Rc::new(Cell::new(0));
    let kit_clicks = clicks.clone();
    let (kit, cx) = cx.add_window_view(move |_, _| Kit {
        clicks: kit_clicks,
        on: false,
    });
    cx.run_until_parked();
    (clicks, theme, kit, cx)
}

fn scaled(bounds: Bounds<gpui::ScaledPixels>, scale: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(px(bounds.origin.x.0 / scale), px(bounds.origin.y.0 / scale)),
        gpui::size(
            px(bounds.size.width.0 / scale),
            px(bounds.size.height.0 / scale),
        ),
    )
}

fn covers(cx: &mut VisualTestContext, fill: Hsla, target: Bounds<Pixels>) -> bool {
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window.painted_quads().iter().any(|quad| {
            quad.background.as_solid() == Some(fill) && scaled(quad.bounds, scale) == target
        })
    })
}

fn covers_dimmed(cx: &mut VisualTestContext, fill: Hsla, target: Bounds<Pixels>) -> bool {
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window.painted_quads().iter().any(|quad| {
            quad.background.as_solid().is_some_and(|painted| {
                (painted.h, painted.s, painted.l) == (fill.h, fill.s, fill.l) && painted.a < fill.a
            }) && scaled(quad.bounds, scale) == target
        })
    })
}

fn bordered(cx: &mut VisualTestContext, border: Hsla, target: Bounds<Pixels>) -> bool {
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window.painted_quads().iter().any(|quad| {
            quad.border_color == border
                && quad.border_widths.top.0 > 0.
                && scaled(quad.bounds, scale) == target
        })
    })
}

fn top_dividers(cx: &mut VisualTestContext, colour: Hsla, within: Bounds<Pixels>) -> usize {
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .filter(|quad| {
                quad.border_color == colour
                    && quad.border_widths.top.0 > 0.
                    && quad.border_widths.bottom.0 == 0.
                    && within.contains(&scaled(quad.bounds, scale).center())
            })
            .map(|quad| scaled(quad.bounds, scale))
            .fold(Vec::new(), |mut dividers, bounds| {
                if !dividers.contains(&bounds) {
                    dividers.push(bounds);
                }
                dividers
            })
            .len()
    })
}

fn hover(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    let bounds = cx.debug_bounds(selector).expect(selector);
    cx.simulate_mouse_move(bounds.center(), None, Modifiers::none());
    cx.run_until_parked();
    bounds
}

fn leave(cx: &mut VisualTestContext) {
    cx.simulate_mouse_move(point(px(900.), px(700.)), None, Modifiers::none());
    cx.run_until_parked();
}

mod ui {
    mod kit {
        use super::super::*;

        #[gpui::test]
        fn button_variants_have_react_heights(cx: &mut TestAppContext) {
            let (_, _, _, cx) = open(true, cx);
            for (selector, height) in [
                ("secondary", 28.),
                ("ghost", 28.),
                ("danger", 28.),
                ("quiet", 26.),
                ("compact", 26.),
                ("loading", 28.),
                ("icon", 26.),
                ("icon-disabled", 28.),
                ("badge", 18.),
            ] {
                let bounds = cx.debug_bounds(selector).expect(selector);
                assert_eq!(bounds.size.height, px(height), "{selector}");
            }
        }

        #[gpui::test]
        fn each_button_variant_fills_with_react_colours_at_rest_and_under_the_pointer(
            cx: &mut TestAppContext,
        ) {
            let (_, theme, _, cx) = open(true, cx);
            for (selector, rest, hovered) in [
                ("secondary", Some(theme.fill_control), theme.fill_strong),
                ("ghost", None, theme.fill_hover),
                ("quiet", None, theme.fill_control),
                ("danger", Some(theme.failed_soft), theme.failed_soft_hover),
                ("compact", Some(theme.accent), theme.accent_hover),
                ("icon", None, theme.fill_control),
            ] {
                leave(cx);
                let bounds = cx.debug_bounds(selector).expect(selector);
                if let Some(rest) = rest {
                    assert!(covers(cx, rest, bounds), "{selector} rests on {rest:?}");
                }
                assert!(
                    !covers(cx, hovered, bounds),
                    "{selector} is not hovered yet"
                );
                hover(cx, selector);
                assert!(covers(cx, hovered, bounds), "{selector} hovers {hovered:?}");
            }
        }

        #[gpui::test]
        fn disabled_and_loading_buttons_never_hover_and_ignore_clicks(cx: &mut TestAppContext) {
            let (clicks, theme, _, cx) = open(true, cx);
            let loading = hover(cx, "loading");
            assert!(covers_dimmed(cx, theme.accent, loading), "dimmed to 40 %");
            assert!(!covers_dimmed(cx, theme.accent_hover, loading));
            assert!(!covers(cx, theme.accent_hover, loading));
            cx.simulate_click(loading.center(), Modifiers::none());
            let disabled = hover(cx, "icon-disabled");
            assert!(!covers(cx, theme.fill_control, disabled));
            cx.simulate_click(disabled.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(clicks.get(), 0);
        }

        #[gpui::test]
        fn tab_reaches_a_secondary_and_an_icon_button_and_enter_with_its_key_up_clicks_each(
            cx: &mut TestAppContext,
        ) {
            let (clicks, _, _, cx) = open(true, cx);
            let enter = Keystroke::parse("enter").expect("enter parses");
            cx.update(|window, cx| window.focus_next(cx));
            cx.simulate_keystrokes("enter");
            cx.simulate_event(KeyUpEvent {
                keystroke: enter.clone(),
            });
            cx.run_until_parked();
            assert_eq!(clicks.get(), 1, "the secondary button clicked");
            for _ in 0..5 {
                cx.update(|window, cx| window.focus_next(cx));
            }
            cx.simulate_keystrokes("enter");
            cx.simulate_event(KeyUpEvent { keystroke: enter });
            cx.run_until_parked();
            assert_eq!(clicks.get(), 11, "the icon button clicked once");
        }

        #[gpui::test]
        fn a_badge_fills_with_its_tone(cx: &mut TestAppContext) {
            let (_, theme, _, cx) = open(true, cx);
            let badge = cx.debug_bounds("badge").expect("badge");
            assert!(covers(cx, BadgeTone::Ok.fill(&theme), badge));
        }

        #[gpui::test]
        fn facts_leave_out_a_missing_value_and_divide_only_between_rows(cx: &mut TestAppContext) {
            let (_, theme, _, cx) = open(true, cx);
            let facts = cx.debug_bounds("facts").expect("facts");
            assert!(bordered(cx, theme.stroke_control, facts));
            assert_eq!(top_dividers(cx, theme.stroke_separator, facts), 1);
        }

        #[gpui::test]
        fn a_settings_group_divides_its_three_kinds_of_row_only_between_them(
            cx: &mut TestAppContext,
        ) {
            let (_, theme, _, cx) = open(true, cx);
            let group = cx.debug_bounds("group").expect("group");
            assert_eq!(top_dividers(cx, theme.stroke_separator, group), 2);
        }

        #[gpui::test]
        fn minicode_swatches_and_the_custom_button_share_one_row(cx: &mut TestAppContext) {
            let (_, _, _, cx) = open(true, cx);
            let first = cx.debug_bounds("accent-swatch-0").expect("first swatch");
            let last = cx.debug_bounds("accent-swatch-6").expect("last swatch");
            let custom = cx.debug_bounds("accent-custom").expect("custom swatch");
            assert_eq!(first.center().y, last.center().y);
            assert_eq!(first.center().y, custom.center().y);
            let row = cx.debug_bounds("swatches").expect("swatches");
            assert!(custom.right() <= row.right(), "{custom:?} in {row:?}");
        }
    }
}

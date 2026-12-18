use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Context, InteractiveElement, IntoElement, Modifiers, ParentElement, Render, SharedString,
    Styled, TestAppContext, VisualTestContext, Window, div, px,
};
use minicode_theme::{DEFAULT_APPEARANCE, MiniMode, derive_theme, minibot_tokens};
use minicode_ui::controls::{
    Segmented, SegmentedLook, Select, SelectLook, SettingsGroup, SettingsLook, SettingsNav,
    SettingsNavGroup, SettingsNavItem, SettingsPage, SettingsRow, Slider, SliderLook, SwatchLook,
    Swatches, Toggle, ToggleLook, step_value,
};
use minicode_ui::type_scale::TypeScaled;

struct Toggles {
    on: bool,
    disabled: bool,
    pending: bool,
    changes: Rc<RefCell<Vec<bool>>>,
}

impl Render for Toggles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let changes = self.changes.clone();
        let entity = cx.entity();
        let look = ToggleLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
        div().size_full().child(
            Toggle::new("switch", "Sounds", self.on, look)
                .disabled(self.disabled)
                .pending(self.pending)
                .on_change(move |on, _, cx| {
                    changes.borrow_mut().push(on);
                    entity.update(cx, |host, cx| {
                        host.on = on;
                        cx.notify();
                    });
                }),
        )
    }
}

fn toggles(
    disabled: bool,
    pending: bool,
    cx: &mut TestAppContext,
) -> (Rc<RefCell<Vec<bool>>>, &mut VisualTestContext) {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let log = changes.clone();
    let (_, cx) = cx.add_window_view(move |_, _| Toggles {
        on: false,
        disabled,
        pending,
        changes: log,
    });
    cx.run_until_parked();
    (changes, cx)
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

struct Picker {
    value: &'static str,
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let look = SelectLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
        let options: Vec<(&'static str, SharedString)> = vec![
            ("system", "System".into()),
            ("light", "Light".into()),
            ("dark", "Dark".into()),
        ];
        div().size_full().p(px(40.)).child(
            Select::new("theme", "Theme", options, self.value, look).on_change(
                move |value: &&'static str, _, cx| {
                    let value = *value;
                    entity.update(cx, |host, cx| {
                        host.value = value;
                        cx.notify();
                    });
                },
            ),
        )
    }
}

struct Minibot;

struct ManyOptions;

impl Render for ManyOptions {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut look = SelectLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
        look.list_max_height = px(160.);
        div().size_full().p(px(40.)).child(Select::new(
            "many",
            "Folders",
            (0..10_000)
                .map(|index| (index, format!("Folder {index}").into()))
                .collect(),
            0,
            look,
        ))
    }
}

#[gpui::test]
fn a_select_virtualizes_growing_options_and_reveals_the_keyboard_end(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let (_, cx) = cx.add_window_view(|_, _| ManyOptions);
    cx.run_until_parked();
    click("many-trigger", cx);
    assert!(cx.debug_bounds("many-option-0").is_some());
    assert!(
        cx.debug_bounds("many-option-9999").is_none(),
        "off-screen options are not built"
    );
    cx.simulate_keystrokes("end");
    cx.run_until_parked();
    let row = cx
        .debug_bounds("many-option-9999")
        .expect("last option revealed");
    let list = cx.debug_bounds("many-options").expect("list");
    assert!(row.top() >= list.top() && row.bottom() <= list.bottom());
}

#[test]
fn minicode_settings_use_tailwind_xs_headings_and_react_icon_opacity_without_changing_minibot() {
    let look = SettingsLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
    assert_eq!(look.nav_heading_size, minicode_ui::type_scale::XS);
    assert_eq!(look.nav_icon_opacity, 0.7);
    let mini = SettingsLook::minibot(&minibot_tokens(MiniMode::Night));
    assert_eq!(mini.nav_heading_size, minicode_ui::type_scale::PX_12);
    assert_eq!(mini.nav_icon_opacity, 1.);
}

#[gpui::test]
fn settings_row_borders_contribute_one_point_without_rounding_the_label_line(
    cx: &mut TestAppContext,
) {
    struct Rows;
    impl Render for Rows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let look = SettingsLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
            div().root_type().w(px(500.)).child(
                SettingsGroup::new(look)
                    .row(
                        SettingsRow::new("First").control(
                            div()
                                .debug_selector(|| "first-row-control".into())
                                .h(px(19.5)),
                        ),
                    )
                    .row(
                        SettingsRow::new("Second").control(
                            div()
                                .debug_selector(|| "second-row-control".into())
                                .h(px(19.5)),
                        ),
                    ),
            )
        }
    }
    let (_, cx) = cx.add_window_view(|_, _| Rows);
    cx.run_until_parked();
    let first = cx.debug_bounds("first-row-control").expect("first row");
    let second = cx.debug_bounds("second-row-control").expect("second row");
    assert_eq!(second.top() - first.top(), px(48.5));
}

impl Render for Minibot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let tokens = minibot_tokens(MiniMode::Night);
        let look = SettingsLook::minibot(&tokens);
        let nav = SettingsNav::new(
            "nav",
            vec![SettingsNavGroup {
                heading: None,
                items: vec![SettingsNavItem {
                    id: "general".into(),
                    label: "General".into(),
                    icon: None,
                    lead: None,
                    trailing: None,
                }],
            }],
            "general",
            look,
        );
        let group = SettingsGroup::new(look)
            .title("Mini")
            .row(SettingsRow::new("Sounds").control(Toggle::new(
                "sounds",
                "Sounds",
                true,
                ToggleLook::minibot(&tokens),
            )))
            .row(SettingsRow::new("Theme").control(Select::new(
                "theme",
                "Theme",
                vec![(0, "Night".into())],
                0,
                SelectLook::minibot(&tokens),
            )))
            .row(SettingsRow::new("Mode").control(Segmented::new(
                "mode",
                "Mode",
                vec![(0, "A".into()), (1, "B".into())],
                1,
                SegmentedLook::minibot(&tokens),
            )))
            .row(SettingsRow::new("Size").control(Slider::new(
                "size",
                "Size",
                0.0..=1.0,
                0.1,
                0.5,
                SliderLook::minibot(&tokens),
            )))
            .row(SettingsRow::new("Colour").control(Swatches::new(
                "colour",
                vec![(tokens.accent, "Accent".into())],
                Some(0),
                SwatchLook::minibot(&tokens),
            )));
        div()
            .size_full()
            .child(nav)
            .child(SettingsPage::new("Settings", look).child(group))
    }
}

mod ui {
    mod controls {
        use super::super::*;

        #[gpui::test]
        fn a_click_flips_the_toggle_exactly_once(cx: &mut TestAppContext) {
            let (changes, cx) = toggles(false, false, cx);
            click("switch", cx);
            assert_eq!(*changes.borrow(), vec![true]);
            click("switch", cx);
            assert_eq!(*changes.borrow(), vec![true, false]);
        }

        #[gpui::test]
        fn a_disabled_toggle_ignores_a_click(cx: &mut TestAppContext) {
            let (changes, cx) = toggles(true, false, cx);
            click("switch", cx);
            assert!(changes.borrow().is_empty());
        }

        #[gpui::test]
        fn a_pending_toggle_ignores_a_click_without_the_disabled_dimming(cx: &mut TestAppContext) {
            let (changes, cx) = toggles(false, true, cx);
            click("switch", cx);
            assert!(changes.borrow().is_empty());
            let track = ToggleLook::minicode(&derive_theme(&DEFAULT_APPEARANCE)).track_off;
            let undimmed = cx.update(|window, _| {
                window
                    .painted_quads()
                    .iter()
                    .any(|quad| quad.background.as_solid() == Some(track))
            });
            assert!(
                undimmed,
                "the track keeps its full ink while a change saves"
            );
        }

        #[gpui::test]
        fn select_picks_with_arrows_and_enter_and_escape_keeps_the_value(cx: &mut TestAppContext) {
            cx.update(|cx| {
                cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
                cx.set_reduce_motion(true);
            });
            let (view, cx) = cx.add_window_view(|_, _| Picker { value: "system" });
            cx.run_until_parked();
            click("theme-trigger", cx);
            assert!(
                cx.debug_bounds("theme-option-1").is_some(),
                "the list opened"
            );
            cx.simulate_keystrokes("down enter");
            cx.run_until_parked();
            assert_eq!(view.read_with(cx, |host, _| host.value), "light");
            assert!(
                cx.debug_bounds("theme-option-1").is_none(),
                "a pick closes the list"
            );

            click("theme-trigger", cx);
            cx.simulate_keystrokes("down escape");
            cx.run_until_parked();
            assert_eq!(view.read_with(cx, |host, _| host.value), "light");
            assert!(
                cx.debug_bounds("theme-option-1").is_none(),
                "escape closes the list"
            );
        }

        #[test]
        fn a_slider_step_snaps_then_clamps_to_its_range() {
            assert_eq!(step_value(0.95, &(0.0..=1.0), 0.1, 1), 1.0);
            assert_eq!(step_value(0.05, &(0.0..=1.0), 0.1, -1), 0.0);
            assert!((step_value(0.3, &(0.0..=1.0), 0.1, 1) - 0.4).abs() < 1e-6);
        }

        #[gpui::test]
        fn minibot_looks_draw_every_control_without_the_minicode_theme(cx: &mut TestAppContext) {
            let (_, cx) = cx.add_window_view(|_, _| Minibot);
            cx.run_until_parked();
            assert!(cx.debug_bounds("mode-option-1").is_some());
            click("theme-trigger", cx);
            assert!(cx.debug_bounds("theme-option-0").is_some());
            assert!(cx.debug_bounds("colour-swatch-0").is_some());
            assert!(cx.debug_bounds("nav-general").is_some());
        }
    }
}

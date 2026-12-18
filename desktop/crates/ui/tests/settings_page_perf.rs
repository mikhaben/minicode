#![cfg(target_os = "macos")]

use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, AnyWindowHandle, AppContext, Context, HeadlessAppContext, IntoElement,
    ParentElement, Render, Styled, Window, div, prelude::*, px, size,
};
use gpui_apple::{AppleTextSystem, metal_renderer::MetalHeadlessRenderer};
use minicode_theme::{DEFAULT_APPEARANCE, Theme, derive_theme};
use minicode_ui::controls::{
    Segmented, SegmentedLook, Select, SelectLook, SettingsGroup, SettingsLook, SettingsPage,
    SettingsRow, Slider, SliderLook, SwatchLook, Swatches, Toggle, ToggleLook,
};
use minicode_ui::icon::IconAssets;
use serde_json::json;

const FRAMES: usize = 60;
const ROWS: usize = 24;
const DESCRIPTION: &str = "When you send, the new prompt sits at the top of the transcript and the reply grows into the space below.";

#[derive(Clone, Copy, Debug)]
enum Control {
    Toggle,
    Segmented,
    Slider,
    Select,
    Swatches,
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Nest {
    None,
    FlexScrollArea,
    AbsoluteScrollArea,
}

#[derive(Clone, Copy, Debug)]
struct Page {
    control: Control,
    nest: Nest,
    descriptions: bool,
}

fn theme() -> Theme {
    derive_theme(&DEFAULT_APPEARANCE)
}

fn control(kind: Control, index: usize, theme: &Theme) -> AnyElement {
    let id = format!("control-{index}");
    match kind {
        Control::Toggle => Toggle::new(
            id,
            "Toggle",
            index.is_multiple_of(2),
            ToggleLook::minicode(theme),
        )
        .into_any_element(),
        Control::Segmented => Segmented::new(
            id,
            "Segmented",
            vec![
                ("a", "System".into()),
                ("b", "12-hour".into()),
                ("c", "24-hour".into()),
            ],
            "a",
            SegmentedLook::minicode(theme),
        )
        .into_any_element(),
        Control::Slider => Slider::new(
            id,
            "Slider",
            0. ..=100.,
            1.,
            40.,
            SliderLook::minicode(theme),
        )
        .into_any_element(),
        Control::Select => Select::new(
            id,
            "Select",
            (0..6)
                .map(|n| (n, format!("{}%", 90 + n * 10).into()))
                .collect(),
            1,
            SelectLook::minicode(theme),
        )
        .into_any_element(),
        Control::Swatches => Swatches::new(
            id,
            (0..8)
                .map(|n| (theme.accent, format!("Colour {n}").into()))
                .collect(),
            Some(1),
            SwatchLook::minicode(theme),
        )
        .into_any_element(),
        Control::Text => div().child("Value").into_any_element(),
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = theme();
        let look = SettingsLook::minicode(&theme);
        let groups =
            (0..ROWS / 6).map(|group| {
                SettingsGroup::new(look)
                    .title(format!("Group {group}"))
                    .rows((0..6).map(|row| {
                        let index = group * 6 + row;
                        let setting = SettingsRow::new(format!("Setting {index}"))
                            .control(control(self.control, index, &theme));
                        if self.descriptions {
                            setting.description(DESCRIPTION)
                        } else {
                            setting
                        }
                    }))
            });
        let page = SettingsPage::new("Appearance", look)
            .description("Color, translucency, layout, display and chat backgrounds.")
            .child(div().flex().flex_col().pt_8().gap(px(32.)).children(groups));
        let nest = self.nest;
        if nest == Nest::None {
            return div().size_full().child(page).into_any_element();
        }
        div()
            .flex()
            .size_full()
            .child(div().w(px(200.)).flex_none().flex().flex_col())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(div().h(px(40.)).flex_none())
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .when(nest == Nest::AbsoluteScrollArea, |area| area.relative())
                            .child(
                                div()
                                    .id("scroll")
                                    .map(|scroll| {
                                        if nest == Nest::AbsoluteScrollArea {
                                            scroll.absolute().inset_0()
                                        } else {
                                            scroll.flex_1().min_w_0()
                                        }
                                    })
                                    .overflow_y_scroll()
                                    .child(
                                        div()
                                            .w_full()
                                            .max_w(px(1024.))
                                            .mx_auto()
                                            .px(px(32.))
                                            .pt(px(32.))
                                            .pb(px(64.))
                                            .child(page),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }
}

fn draw_ms(page: Page) -> f64 {
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(AppleTextSystem::new()),
        Arc::new(IconAssets),
        || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
    );
    cx.allow_parking();
    cx.update(|cx| cx.set_global(theme()));
    let window: AnyWindowHandle = cx
        .open_window(size(px(1280.), px(800.)), |_, cx| cx.new(|_| page))
        .expect("headless settings page")
        .into();
    let mut draws = Vec::new();
    for frame in 0..FRAMES + 10 {
        let drawn = cx
            .update_window(window, |_, window, cx| {
                window.refresh();
                let started = Instant::now();
                window.draw(cx).clear(cx);
                started.elapsed()
            })
            .expect("the page is open");
        if frame >= 10 {
            draws.push(drawn.as_secs_f64() * 1000.);
        }
    }
    draws.sort_by(f64::total_cmp);
    draws[0]
}

#[test]
#[ignore = "optimized off-screen settings page draw; run explicitly with --release --ignored --nocapture"]
fn settings_page_draw_cost() {
    for control in [
        Control::Text,
        Control::Toggle,
        Control::Segmented,
        Control::Slider,
        Control::Select,
        Control::Swatches,
    ] {
        for (nest, descriptions) in [
            (Nest::None, false),
            (Nest::None, true),
            (Nest::FlexScrollArea, true),
            (Nest::AbsoluteScrollArea, true),
        ] {
            let page = Page {
                control,
                nest,
                descriptions,
            };
            eprintln!(
                "{}",
                json!({"control": format!("{control:?}"), "nest": format!("{nest:?}"),
                    "descriptions": descriptions, "rows": ROWS, "draw_ms": draw_ms(page)})
            );
        }
    }
}

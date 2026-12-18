#![cfg(target_os = "macos")]

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, AppContext, Context, FontWeight, HeadlessAppContext, IntoElement,
    ParentElement, Render, Styled, Window, div, px, relative, size,
};
use gpui_apple::{AppleTextSystem, metal_renderer::MetalHeadlessRenderer};
use image::RgbaImage;
use minicode_theme::{Appearance, DEFAULT_APPEARANCE, Rgb, Theme, derive_theme};
use minicode_ui::icon::IconAssets;
use minicode_ui::title_morph::{LASTS, Morphing, SWEEP, morph};
use minicode_ui::type_scale::{PX_13, TypeScaled};

const WIDTH: f32 = 220.;
const ROW: f32 = 34.;
const PAD_X: f32 = 10.;

fn theme() -> Theme {
    derive_theme(&Appearance {
        accent: Some(Rgb {
            r: 0x8b,
            g: 0x5c,
            b: 0xf6,
        }),
        ..DEFAULT_APPEARANCE
    })
}

struct Frames(Vec<Duration>);

impl Render for Frames {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = theme();
        div()
            .size_full()
            .bg(theme.bg)
            .children(self.0.iter().map(|elapsed| {
                div().h(px(ROW)).px(px(PAD_X)).flex().items_center().child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_step(PX_13)
                        .line_height(relative(1.375))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(morph(
                            Morphing {
                                from: "New session".into(),
                                to: "Fix the login redirect after OAuth expires".into(),
                                elapsed: *elapsed,
                            },
                            theme.accent,
                        )),
                )
            }))
    }
}

fn draw(moments: Vec<Duration>) -> RgbaImage {
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(AppleTextSystem::new()),
        Arc::new(IconAssets),
        || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
    );
    cx.allow_parking();
    cx.update(|cx| cx.set_global(theme()));
    let rows = moments.len() as f32;
    let window: AnyWindowHandle = cx
        .open_window(size(px(WIDTH), px(ROW * rows)), move |_, cx| {
            cx.new(|_| Frames(moments))
        })
        .expect("the title window opens")
        .into();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    })
    .expect("the title window is open");
    cx.run_until_parked();
    cx.capture_screenshot(window).expect("title image")
}

fn accent_pixels(image: &RgbaImage) -> usize {
    let accent = theme().accent.to_rgb();
    let channel = |value: f32| (value * 255.) as i32;
    let target = [channel(accent.r), channel(accent.g), channel(accent.b)];
    image
        .pixels()
        .filter(|pixel| {
            (0..3)
                .map(|index| (i32::from(pixel.0[index]) - target[index]).abs())
                .max()
                .unwrap_or(i32::MAX)
                < 40
        })
        .count()
}

#[test]
fn mid_sweep_paints_accent_sparkles_and_glow_that_are_gone_once_the_morph_ends() {
    let middle = draw(vec![SWEEP / 2]);
    let ending = draw(vec![LASTS - Duration::from_millis(1)]);
    assert!(
        accent_pixels(&middle) > 20,
        "the sweep's edge glows and sparkles in the accent colour"
    );
    assert_eq!(
        accent_pixels(&ending),
        0,
        "the last frame before the title draws still carries no accent"
    );
}

#[test]
#[ignore = "frame strip of a title sweeping in with sparkles; TITLE_MORPH_CAPTURE_OUT saves it"]
fn capture_a_title_morph_frame_strip() {
    let moments = (0..=12)
        .map(|step| LASTS.mul_f32(step as f32 / 12.))
        .collect::<Vec<_>>();
    let image = draw(moments);
    let out = std::path::PathBuf::from(
        std::env::var_os("TITLE_MORPH_CAPTURE_OUT")
            .expect("TITLE_MORPH_CAPTURE_OUT names a folder"),
    );
    std::fs::create_dir_all(&out).expect("the capture folder");
    image
        .save(out.join("title-morph-strip.png"))
        .expect("the strip saves");
}

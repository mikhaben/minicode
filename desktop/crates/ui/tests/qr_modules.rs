#![cfg(target_os = "macos")]

use std::sync::Arc;

use gpui::{
    AppContext, Context, HeadlessAppContext, IntoElement, ParentElement, Render, Styled, Window,
    div, px, size,
};
use gpui_apple::{AppleTextSystem, metal_renderer::MetalHeadlessRenderer};
use minicode_protocol::auth::PairingQr;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::icon::IconAssets;
use minicode_ui::qr::{QrCode, QrLook};

const QR: u32 = 21;
const QUIET: f32 = 4.;
const MODULES: f32 = 29.;
const PLACES: [(f32, f32, f32); 4] = [
    (8., 8., 212.),
    (240.37, 8.25, 196.),
    (8.61, 240.5, 212.),
    (240.25, 240.78, 196.),
];
const SHIFTS: usize = 24;

fn solid() -> PairingQr {
    PairingQr {
        size: QR as u16,
        modules: "1".repeat((QR * QR) as usize),
    }
}

struct Codes {
    shift: f32,
}

fn shift(index: usize) -> f32 {
    index as f32 * 0.137
}

impl Render for Codes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        div()
            .size_full()
            .relative()
            .bg(theme.bg)
            .children(PLACES.map(|(left, top, side)| {
                let look = QrLook {
                    side: px(side),
                    ..QrLook::minicode(&theme)
                };
                div()
                    .absolute()
                    .left(px(left + self.shift))
                    .top(px(top + self.shift))
                    .child(QrCode::new(&solid(), look))
            }))
    }
}

#[test]
fn neighbouring_qr_modules_touch_at_90_percent() {
    assert_no_seams(0.9);
}

#[test]
fn neighbouring_qr_modules_touch_at_100_percent() {
    assert_no_seams(1.0);
}

#[test]
fn neighbouring_qr_modules_touch_at_110_percent() {
    assert_no_seams(1.1);
}

#[test]
fn neighbouring_qr_modules_touch_at_120_percent() {
    assert_no_seams(1.2);
}

#[test]
fn neighbouring_qr_modules_touch_at_130_percent() {
    assert_no_seams(1.3);
}

#[test]
fn neighbouring_qr_modules_touch_at_150_percent() {
    assert_no_seams(1.5);
}

fn assert_no_seams(zoom: f32) {
    let seams = seams_at(zoom);
    assert!(
        seams.is_empty(),
        "paper pixels inside a solid QR at zoom {zoom} (shift, x, y): {seams:?}"
    );
}

fn seams_at(zoom: f32) -> Vec<(f32, u32, u32)> {
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(AppleTextSystem::new()),
        Arc::new(IconAssets),
        || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
    );
    cx.allow_parking();
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
    });
    let codes = cx
        .open_window(size(px(740.), px(740.)), |_, cx| {
            cx.new(|_| Codes { shift: 0. })
        })
        .expect("headless QR codes");
    let window = codes.into();
    cx.update_window(window, |_, window, cx| window.set_content_zoom(zoom, cx))
        .expect("zoom the QR codes");
    let mut seams = Vec::new();
    for index in 0..SHIFTS {
        codes
            .update(&mut cx, |codes, _, cx| {
                codes.shift = shift(index);
                cx.notify();
            })
            .expect("shift the QR codes");
        seams.extend(
            frame_seams(&mut cx, window, zoom, index)
                .into_iter()
                .map(|(x, y)| (shift(index), x, y)),
        );
    }
    seams
}

fn frame_seams(
    cx: &mut HeadlessAppContext,
    window: gpui::AnyWindowHandle,
    zoom: f32,
    index: usize,
) -> Vec<(u32, u32)> {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    })
    .expect("draw QR codes");
    cx.run_until_parked();
    let scale = cx
        .update_window(window, |_, window, _| window.scale_factor())
        .expect("QR scale");
    let image = cx.capture_screenshot(window).expect("QR image");
    if let Some(dir) = std::env::var_os("QR_MODULES_OUT").filter(|_| index == 0) {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("capture folder");
        image
            .save(dir.join(format!("qr-{}-{index}.png", (zoom * 100.).round())))
            .expect("save the QR capture");
    }
    let mut seams = Vec::new();
    for (left, top, side) in PLACES {
        let (left, top) = (left + shift(index), top + shift(index));
        let unit = px(side) / MODULES;
        let from = |start: f32| (f32::from(px(start) + unit * QUIET) * scale).ceil() as u32 + 1;
        let to = |start: f32| {
            (f32::from(px(start) + unit * (MODULES - QUIET)) * scale).floor() as u32 - 1
        };
        for y in from(top)..to(top) {
            for x in from(left)..to(left) {
                let pixel = image.get_pixel(x, y).0;
                if pixel[..3]
                    .iter()
                    .map(|&channel| u32::from(channel))
                    .sum::<u32>()
                    > 3 * 128
                {
                    seams.push((x, y));
                }
            }
        }
    }
    seams.dedup_by_key(|seam| seam.1);
    seams
}

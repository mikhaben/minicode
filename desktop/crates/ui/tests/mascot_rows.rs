#![cfg(target_os = "macos")]

use std::sync::Arc;

use gpui::{
    AppContext, Context, HeadlessAppContext, IntoElement, ParentElement, Render, Styled, Window,
    div, px, size,
};
use gpui_apple::{AppleTextSystem, metal_renderer::MetalHeadlessRenderer};
use minicode_app_client::rules::appearance::project_mascot;
use minicode_theme::{DEFAULT_APPEARANCE, PROJECT_COLORS, derive_theme};
use minicode_ui::{MascotGlyph, icon::IconAssets};

const SIDE: f32 = 12.;
const COLUMNS: usize = 16;
const PLACES: usize = 256;
const STEP_X: f32 = 28.;
const STEP_Y: f32 = 26.;

fn place(index: usize) -> (f32, f32) {
    let column = index % COLUMNS;
    let row = index / COLUMNS;
    let fraction = (index % 64) as f32 / 64.;
    (
        8. + column as f32 * STEP_X,
        8. + row as f32 * STEP_Y + fraction,
    )
}

struct Column;

impl Render for Column {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mushroom = project_mascot("Dump", None);
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        div()
            .size_full()
            .relative()
            .bg(theme.bg)
            .children((0..PLACES).map(|index| {
                let (left, top) = place(index);
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .child(MascotGlyph::new(mushroom, px(SIDE), PROJECT_COLORS[0]))
            }))
    }
}

const ZOOMS: [f32; 6] = [1.0, 1.1, 1.2, 1.3, 0.9, 1.5];

#[test]
fn a_mascot_paints_every_row_without_a_seam_at_any_position_and_ui_scale() {
    assert_eq!(project_mascot("Dump", None).name, "mushroom");
    assert_eq!(project_mascot("Kami", None).name, "mushroom");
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
    let window = cx
        .open_window(size(px(720.), px(660.)), |_, cx| cx.new(|_| Column))
        .expect("headless mascots")
        .into();
    let seams = ZOOMS
        .into_iter()
        .flat_map(|zoom| {
            seams_at(&mut cx, window, zoom)
                .into_iter()
                .map(move |seam| (zoom, seam))
        })
        .collect::<Vec<_>>();
    assert!(
        seams.is_empty(),
        "every mushroom row touches the next; seams (UI scale, (glyph top, seam y)): {seams:?}"
    );
}

fn seams_at(
    cx: &mut HeadlessAppContext,
    window: gpui::AnyWindowHandle,
    zoom: f32,
) -> Vec<(f32, f32)> {
    cx.update_window(window, |_, window, cx| window.set_content_zoom(zoom, cx))
        .expect("zoom the mascots");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    })
    .expect("draw mascots");
    cx.run_until_parked();
    let scale = cx
        .update_window(window, |_, window, _| window.scale_factor())
        .expect("mascot scale");
    let image = cx.capture_screenshot(window).expect("mascot image");
    if let Some(dir) = std::env::var_os("MASCOT_ROWS_OUT") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("capture folder");
        image
            .save(dir.join(format!("mascots-{}.png", (zoom * 100.).round())))
            .expect("save the mascot capture");
    }
    let unit = SIDE / 8.;
    let background = image.get_pixel(1, 1).0;
    let mut seams = Vec::new();
    for index in 0..PLACES {
        let (left, top) = place(index);
        let x = ((left + unit * 3.5) * scale) as u32;
        let painted = |y: u32| {
            let pixel = image.get_pixel(x, y).0;
            pixel
                .iter()
                .zip(background)
                .take(3)
                .any(|(channel, empty)| channel.abs_diff(empty) > 40)
        };
        let from = ((top - 1.) * scale) as u32;
        let to = ((top + SIDE + 1.) * scale) as u32;
        let filled = (from..to).filter(|&y| painted(y)).collect::<Vec<_>>();
        let (Some(&first), Some(&last)) = (filled.first(), filled.last()) else {
            panic!("the mascot at {left},{top} is painted");
        };
        if let Some(gap) = (first..=last).find(|&y| !painted(y)) {
            seams.push((top, gap as f32 / scale));
        }
    }
    seams
}

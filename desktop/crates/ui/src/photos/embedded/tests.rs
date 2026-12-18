use std::io::Cursor;
use std::time::Duration;

use gpui::{
    AppContext, Context, InteractiveElement, ParentElement, Render, TestAppContext,
    VisualTestContext,
};
use image::codecs::gif::GifEncoder;
use image::{Delay, Frame, Rgba, RgbaImage};
use minicode_app_client::rules::blobs::encode_base64;

use super::*;

const SCREENSHOT_BYTES: usize = 2560 * 1600 * 4;
const IMAGE_BYTES: usize = 4 * 1024 * 1024;

fn picture(shade: u8) -> Decoded {
    let pixels = RgbaImage::from_pixel(1024, 1024, Rgba([shade, 0, 0, 255]));
    Decoded::new(
        Arc::new(RenderImage::new([Frame::new(pixels)])),
        1024.,
        1024.,
    )
}

fn holding(count: u64, viewer: EntityId) -> EmbeddedImages {
    let mut images = EmbeddedImages::default();
    for key in 0..count {
        images.use_by(viewer, key).full = Some(picture(key as u8));
    }
    images
}

fn full(images: &EmbeddedImages) -> Vec<u64> {
    let mut full: Vec<_> = images
        .entries
        .iter()
        .filter_map(|(key, entry)| entry.full.is_some().then_some(*key))
        .collect();
    full.sort_unstable();
    full
}

#[test]
fn the_budget_holds_four_full_screen_screenshots() {
    assert_eq!(EMBEDDED_IMAGE_BYTES, 64 * 1024 * 1024);
    assert_eq!(EMBEDDED_IMAGE_BYTES / SCREENSHOT_BYTES, 4);
}

#[gpui::test]
fn over_the_budget_the_oldest_unseen_images_shrink_first(cx: &mut TestAppContext) {
    let viewer = cx.new(|_| ()).entity_id();
    let fits = (EMBEDDED_IMAGE_BYTES / IMAGE_BYTES) as u64;
    let mut images = holding(fits + 2, viewer);
    images.use_by(viewer, 1);
    let seen = images.viewers.get_mut(&viewer).expect("a viewer");
    seen.drawn = HashSet::from([0]);
    assert_eq!(images.bytes(), EMBEDDED_IMAGE_BYTES + 2 * IMAGE_BYTES);
    let released = images.trim(EMBEDDED_IMAGE_BYTES);
    assert_eq!(released.len(), 3);
    let expected: Vec<u64> = [0, 1].into_iter().chain(5..fits + 2).collect();
    assert_eq!(full(&images), expected);
    assert!(
        images.bytes() <= EMBEDDED_IMAGE_BYTES,
        "{} bytes are over the {EMBEDDED_IMAGE_BYTES} byte budget",
        images.bytes()
    );
    assert!(
        (2..5).all(|key| images.entries[&key].still.is_some()),
        "a shrunk image keeps a small copy to show while it decodes again"
    );
}

#[gpui::test]
fn images_on_screen_stay_full_over_the_budget(cx: &mut TestAppContext) {
    let viewer = cx.new(|_| ()).entity_id();
    let count = (EMBEDDED_IMAGE_BYTES / IMAGE_BYTES) as u64 + 3;
    let mut images = holding(count, viewer);
    assert!(images.trim(EMBEDDED_IMAGE_BYTES).is_empty());
    assert_eq!(full(&images).len() as u64, count);
}

#[gpui::test]
fn small_copies_also_leave_oldest_first_once_they_fill_the_budget(cx: &mut TestAppContext) {
    let viewer = cx.new(|_| ()).entity_id();
    let mut images = holding(4, viewer);
    images.viewers.clear();
    let small = 192 * 192 * 4;
    images.trim(3 * small);
    assert_eq!(images.bytes(), 3 * small);
    assert!(!images.entries.contains_key(&0));
}

struct Page {
    source: SharedString,
    open: bool,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        begin_embedded_images(cx.entity_id(), cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_start()
            .children(self.open.then(|| {
                div()
                    .debug_selector(|| "picture".into())
                    .child(embedded_image(self.source.clone()))
            }))
    }
}

fn animated(width: u32, height: u32) -> SharedString {
    let mut bytes = Vec::new();
    let frames = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]].map(|color| {
        Frame::from_parts(
            RgbaImage::from_pixel(width, height, Rgba(color)),
            0,
            0,
            Delay::from_numer_denom_ms(20, 1),
        )
    });
    GifEncoder::new(&mut bytes)
        .encode_frames(frames)
        .expect("an animated gif");
    format!("data:image/gif;base64,{}", encode_base64(&bytes)).into()
}

fn shown(cx: &mut VisualTestContext) -> (usize, usize, Option<Decoded>) {
    cx.update(|_, cx| {
        let images = cx.default_global::<EmbeddedImages>();
        let entry = images.entries.values().next().expect("one image");
        (
            entry.full.iter().map(|full| full.image.frame_count()).sum(),
            images.bytes(),
            entry.full.clone(),
        )
    })
}

#[gpui::test]
fn a_closed_page_keeps_a_small_copy_and_reopens_at_the_same_size(cx: &mut TestAppContext) {
    let source = animated(600, 400);
    let (page, cx) = cx.add_window_view(|_, _| Page { source, open: true });
    cx.run_until_parked();
    let opened = cx.debug_bounds("picture").expect("the picture");
    assert_eq!(opened.size, gpui::size(px(600.), px(400.)));
    let (frames, bytes, first) = shown(cx);
    assert_eq!(
        (frames, bytes),
        (1, 600 * 400 * 4),
        "the page draws the first frame of three, so it keeps one"
    );
    let viewer = page.entity_id();
    page.update(cx, |page, cx| {
        page.open = false;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|_, cx| release_embedded_images(viewer, cx));
    assert_eq!(shown(cx).1, 288 * 192 * 4);

    page.update(cx, |page, cx| {
        page.open = true;
        cx.notify();
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    assert_eq!(shown(cx).0, 0, "the picture is still decoding");
    assert_eq!(
        cx.debug_bounds("picture").expect("the small copy").size,
        opened.size,
        "the reopened page does not move while the picture decodes"
    );
    cx.executor().advance_clock(Duration::from_millis(50));
    cx.run_until_parked();
    let (_, _, again) = shown(cx);
    assert_eq!(
        again.expect("decoded again").image.as_bytes(0),
        first.expect("decoded once").image.as_bytes(0)
    );
}

#[gpui::test]
fn two_pages_share_a_picture_until_both_let_it_go(cx: &mut TestAppContext) {
    let source = animated(600, 400);
    let shared = source.clone();
    let (first, _) = cx.add_window_view(|_, _| Page { source, open: true });
    let (second, cx) = cx.add_window_view(|_, _| Page {
        source: shared,
        open: true,
    });
    cx.run_until_parked();
    let (first, second) = (first.entity_id(), second.entity_id());
    cx.update(|_, cx| release_embedded_images(first, cx));
    assert_eq!(shown(cx).0, 1, "the second page still shows it");
    cx.update(|_, cx| release_embedded_images(second, cx));
    assert_eq!(shown(cx).0, 0);
}

#[test]
fn a_still_picture_decodes_to_the_pixels_it_was_encoded_from() {
    let pixels = RgbaImage::from_fn(40, 30, |x, y| Rgba([x as u8, y as u8, 7, 255]));
    let mut bytes = Vec::new();
    pixels
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .expect("png");
    let source = format!("data:image/png;base64,{}", encode_base64(&bytes));
    let svg = SvgRenderer::new(Arc::new(crate::icon::IconAssets));
    let decoded = decoded_embedded(&source, svg).expect("a png");
    let bgra: Vec<u8> = pixels
        .pixels()
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
        .collect();
    assert_eq!(decoded.image.as_bytes(0), Some(bgra.as_slice()));
    assert_eq!((decoded.width, decoded.height), (40., 30.));
}

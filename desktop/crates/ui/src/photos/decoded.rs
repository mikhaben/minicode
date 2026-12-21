use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use gpui::{App, Global, ImageId, RenderImage, Subscription, SvgRenderer, Window, WindowId};
use minicode_app_client::rules::blobs::Blob;

use super::decoded_image;

pub(crate) const THUMBNAIL_SHORT_EDGE: u32 = 192;
const MAX_FRAME_RETRIES: u8 = 3;

#[derive(Clone, Debug)]
pub struct Decoded {
    pub image: Arc<RenderImage>,
    pub width: f32,
    pub height: f32,
    thumbnail: Option<Arc<RenderImage>>,
    still: Option<Arc<RenderImage>>,
    pub(super) thumbnail_only: bool,
    pub(super) encoded_source: Option<Arc<Blob>>,
}

impl Decoded {
    pub fn new(image: Arc<RenderImage>, width: f32, height: f32) -> Self {
        Self {
            image,
            width,
            height,
            thumbnail: None,
            still: None,
            thumbnail_only: false,
            encoded_source: None,
        }
    }

    pub fn with_thumbnail(image: Arc<RenderImage>, width: f32, height: f32) -> Self {
        let thumbnail = shrunk(&image);
        Self {
            thumbnail,
            ..Self::new(image, width, height)
        }
    }

    fn into_thumbnail(mut self, source: Option<Blob>) -> Self {
        if let Some(thumbnail) = self.thumbnail.take() {
            self.image = thumbnail;
            self.thumbnail_only = true;
            self.encoded_source = source.map(Arc::new);
        }
        self
    }

    pub fn park(&mut self) -> Option<Arc<RenderImage>> {
        self.encoded_source.as_ref()?;
        let small = self.thumbnail.take().or_else(|| self.still.take())?;
        self.still = None;
        self.thumbnail_only = true;
        Some(std::mem::replace(&mut self.image, small))
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn bytes(&self) -> usize {
        [
            Some(&self.image),
            self.thumbnail.as_ref(),
            self.still.as_ref(),
        ]
        .into_iter()
        .flatten()
        .map(|image| render_bytes(image))
        .sum()
    }

    pub fn is_thumbnail_only(&self) -> bool {
        self.thumbnail_only
    }

    pub fn encoded_source(&self) -> Option<&Arc<Blob>> {
        self.encoded_source.as_ref()
    }

    pub fn thumbnail(&self) -> Arc<RenderImage> {
        self.thumbnail.clone().unwrap_or_else(|| self.image.clone())
    }

    pub fn release_from_atlas(self, cx: &mut App) {
        release_unused_image(self.image, cx);
        if let Some(thumbnail) = self.thumbnail {
            release_unused_image(thumbnail, cx);
        }
    }
}

struct WatchedImage {
    weak: Weak<RenderImage>,
    id: ImageId,
    frame_count: usize,
    pending_windows: HashMap<WindowId, u8>,
}

struct PendingImageReleases {
    watched: HashMap<ImageId, WatchedImage>,
    armed: HashSet<WindowId>,
    _window_closed: Subscription,
}

impl Global for PendingImageReleases {}

fn atlas_tombstone(id: ImageId, frame_count: usize) -> Arc<RenderImage> {
    let frames: Vec<image::Frame> = (0..frame_count)
        .map(|_| image::Frame::new(image::RgbaImage::new(1, 1)))
        .collect();
    let mut image = RenderImage::new(frames);
    image.id = id;
    Arc::new(image)
}

fn window_needs_frame(state: &PendingImageReleases, window_id: WindowId) -> bool {
    state
        .watched
        .values()
        .any(|entry| entry.pending_windows.contains_key(&window_id))
}

fn take_dead_watched(state: &mut PendingImageReleases) -> Vec<(ImageId, usize)> {
    let dead: Vec<ImageId> = state
        .watched
        .iter()
        .filter_map(|(&id, entry)| (entry.weak.strong_count() == 0).then_some(id))
        .collect();
    let mut reclaim = Vec::with_capacity(dead.len());
    for id in dead {
        if let Some(entry) = state.watched.remove(&id) {
            reclaim.push((entry.id, entry.frame_count));
        }
    }
    reclaim
}

fn drop_reclaimed(
    reclaim: Vec<(ImageId, usize)>,
    mut current_window: Option<&mut Window>,
    cx: &mut App,
) {
    for (id, frame_count) in reclaim {
        if frame_count > 0 {
            cx.drop_image(
                atlas_tombstone(id, frame_count),
                current_window.as_deref_mut(),
            );
        }
    }
}

fn ensure_pending_releases(cx: &mut App) -> &mut PendingImageReleases {
    if !cx.has_global::<PendingImageReleases>() {
        let subscription = cx.on_window_closed(|cx, closed_id| {
            if !cx.has_global::<PendingImageReleases>() {
                return;
            }
            let state = cx.global_mut::<PendingImageReleases>();
            state.armed.remove(&closed_id);
            for entry in state.watched.values_mut() {
                entry.pending_windows.remove(&closed_id);
            }
            cx.defer(sweep_after_window_close);
        });
        cx.set_global(PendingImageReleases {
            watched: HashMap::new(),
            armed: HashSet::new(),
            _window_closed: subscription,
        });
    }
    cx.global_mut::<PendingImageReleases>()
}

fn sweep_after_window_close(cx: &mut App) {
    if !cx.has_global::<PendingImageReleases>() {
        return;
    }
    let no_windows = cx.windows().is_empty();
    let reclaim = {
        let state = cx.global_mut::<PendingImageReleases>();
        let reclaim = take_dead_watched(state);
        if no_windows {
            state.watched.clear();
            state.armed.clear();
        }
        reclaim
    };
    drop_reclaimed(reclaim, None, cx);
    if !no_windows {
        arm_windows(cx);
    }
}

fn arm_windows(cx: &mut App) {
    if !cx.has_global::<PendingImageReleases>() {
        return;
    }
    let to_arm: Vec<_> = {
        let state = cx.global::<PendingImageReleases>();
        cx.windows()
            .into_iter()
            .filter(|handle| {
                let id = handle.window_id();
                !state.armed.contains(&id) && window_needs_frame(state, id)
            })
            .collect()
    };
    for handle in to_arm {
        let window_id = handle.window_id();
        cx.global_mut::<PendingImageReleases>()
            .armed
            .insert(window_id);
        let scheduled = handle
            .update(cx, |_, window, _| {
                window.on_next_frame(move |window, cx| sweep_on_frame(window_id, window, cx));
            })
            .is_ok();
        if !scheduled {
            cx.global_mut::<PendingImageReleases>()
                .armed
                .remove(&window_id);
        }
    }
}

fn sweep_on_frame(window_id: WindowId, window: &mut Window, cx: &mut App) {
    if !cx.has_global::<PendingImageReleases>() {
        return;
    }
    let (reclaim, rearm_self) = {
        let state = cx.global_mut::<PendingImageReleases>();
        state.armed.remove(&window_id);
        let reclaim = take_dead_watched(state);
        for entry in state.watched.values_mut() {
            if let Some(left) = entry.pending_windows.get_mut(&window_id) {
                *left = left.saturating_sub(1);
                if *left == 0 {
                    entry.pending_windows.remove(&window_id);
                }
            }
        }
        let rearm_self = window_needs_frame(state, window_id);
        (reclaim, rearm_self)
    };
    drop_reclaimed(reclaim, Some(window), cx);
    if rearm_self {
        cx.global_mut::<PendingImageReleases>()
            .armed
            .insert(window_id);
        window.on_next_frame(move |window, cx| sweep_on_frame(window_id, window, cx));
    }
}

pub fn release_unused_image(image: Arc<RenderImage>, cx: &mut App) {
    cx.defer(move |cx| {
        let id = image.id;
        let frame_count = image.frame_count();
        let weak = Arc::downgrade(&image);
        drop(image);
        if frame_count == 0 {
            return;
        }
        if weak.strong_count() == 0 {
            let other_dead = if cx.has_global::<PendingImageReleases>() {
                let state = cx.global_mut::<PendingImageReleases>();
                state.watched.remove(&id);
                take_dead_watched(state)
            } else {
                Vec::new()
            };
            cx.drop_image(atlas_tombstone(id, frame_count), None);
            drop_reclaimed(other_dead, None, cx);
            return;
        }
        let pending_windows: HashMap<WindowId, u8> = cx
            .windows()
            .into_iter()
            .map(|handle| (handle.window_id(), MAX_FRAME_RETRIES))
            .collect();
        if pending_windows.is_empty() {
            return;
        }
        let reclaim = {
            let state = ensure_pending_releases(cx);
            state.watched.insert(
                id,
                WatchedImage {
                    weak,
                    id,
                    frame_count,
                    pending_windows,
                },
            );
            take_dead_watched(state)
        };
        drop_reclaimed(reclaim, None, cx);
        arm_windows(cx);
    });
}

pub fn rgba_to_render_image(mut pixels: image::RgbaImage) -> Arc<RenderImage> {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new([image::Frame::new(pixels)]))
}

pub fn decoded_thumbnail(blob: Blob, svg: SvgRenderer) -> Result<Decoded, String> {
    Ok(decoded_image(blob, svg)?.into_thumbnail(None))
}

pub fn decoded_thumbnail_with_source(blob: Blob, svg: SvgRenderer) -> Result<Decoded, String> {
    Ok(decoded_image(blob.clone(), svg)?.into_thumbnail(Some(blob)))
}

pub fn decoded_image_with_source(source: Arc<Blob>, svg: SvgRenderer) -> Result<Decoded, String> {
    let mut decoded = decoded_image((*source).clone(), svg)?;
    if decoded.thumbnail.is_none() && (decoded.image.frame_count() > 1 || outsized(&decoded.image))
    {
        decoded.still = still(&decoded.image);
    }
    if decoded.thumbnail.is_some() || decoded.still.is_some() {
        decoded.encoded_source = Some(source);
    }
    Ok(decoded)
}

pub(super) fn render_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .filter_map(|frame| image.as_bytes(frame))
        .map(<[u8]>::len)
        .sum()
}

fn frame_size(image: &RenderImage) -> (u32, u32) {
    let size = image.size(0);
    (size.width.0.max(0) as u32, size.height.0.max(0) as u32)
}

fn outsized(image: &RenderImage) -> bool {
    let (width, height) = frame_size(image);
    width.min(height) > THUMBNAIL_SHORT_EDGE * 2
}

pub(crate) fn shrunk(image: &RenderImage) -> Option<Arc<RenderImage>> {
    (image.frame_count() == 1 && outsized(image))
        .then(|| still(image))
        .flatten()
}

pub(super) fn still(image: &RenderImage) -> Option<Arc<RenderImage>> {
    let (width, height) = frame_size(image);
    let pixels = image::RgbaImage::from_raw(width, height, image.as_bytes(0)?.to_vec())?;
    if !outsized(image) {
        return Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])));
    }
    let short = width.min(height);
    let scale = THUMBNAIL_SHORT_EDGE as f64 / short as f64;
    let scaled = |edge: u32| ((edge as f64 * scale).round() as u32).max(1);
    let small = image::imageops::thumbnail(&pixels, scaled(width), scaled(height));
    Some(Arc::new(RenderImage::new([image::Frame::new(small)])))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::io::Cursor;
    use std::rc::Rc;

    use gpui::{
        Context, InteractiveElement, IntoElement, ParentElement, Render,
        StatefulInteractiveElement, TestAppContext, Window, div,
    };
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Frame, ImageFormat, Rgba, RgbaImage};
    use minicode_app_client::rules::blobs::Blob;

    use super::*;
    use crate::photos::{decoded_img, decoded_thumbnail, rgba_to_render_image};

    fn encode_png(width: u32, height: u32) -> Vec<u8> {
        let img = RgbaImage::from_pixel(width, height, Rgba([10, 20, 30, 255]));
        let mut bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("encode png");
        bytes
    }

    fn encode_animated_gif() -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            let f1 = Frame::from_parts(
                RgbaImage::from_pixel(600, 400, Rgba([255, 0, 0, 255])),
                0,
                0,
                Delay::from_numer_denom_ms(100, 1),
            );
            let f2 = Frame::from_parts(
                RgbaImage::from_pixel(600, 400, Rgba([0, 255, 0, 255])),
                0,
                0,
                Delay::from_numer_denom_ms(100, 1),
            );
            encoder.encode_frames([f1, f2]).expect("encode gif");
        }
        bytes
    }

    #[gpui::test]
    fn decoded_thumbnail_shrinks_large_static_raster_and_preserves_small_svg_and_gif(
        cx: &mut TestAppContext,
    ) {
        let svg = cx.update(|cx| cx.svg_renderer());
        let big_bytes = encode_png(1200, 800);
        let big = decoded_thumbnail(
            Blob {
                name: "big.png".into(),
                mime_type: "image/png".into(),
                size: big_bytes.len() as u64,
                bytes: big_bytes,
            },
            svg.clone(),
        )
        .expect("large png thumbnail");
        assert!(big.is_thumbnail_only());
        assert_eq!((big.width, big.height), (1200., 800.));
        assert_eq!(big.image.size(0).width.0, 288);
        assert_eq!(big.image.size(0).height.0, 192);

        let small_bytes = encode_png(200, 150);
        let small = decoded_thumbnail(
            Blob {
                name: "small.png".into(),
                mime_type: "image/png".into(),
                size: small_bytes.len() as u64,
                bytes: small_bytes,
            },
            svg.clone(),
        )
        .expect("small png");
        assert!(!small.is_thumbnail_only());
        assert_eq!(small.image.size(0).width.0, 200);
        assert_eq!(small.image.size(0).height.0, 150);

        let svg_bytes =
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="400"><rect width="800" height="400" fill="red"/></svg>"#
                .to_vec();
        let vector = decoded_thumbnail(
            Blob {
                name: "diagram.svg".into(),
                mime_type: "image/svg+xml".into(),
                size: svg_bytes.len() as u64,
                bytes: svg_bytes,
            },
            svg.clone(),
        )
        .expect("svg");
        assert!(!vector.is_thumbnail_only());

        let gif_bytes = encode_animated_gif();
        let animated = decoded_thumbnail(
            Blob {
                name: "anim.gif".into(),
                mime_type: "image/gif".into(),
                size: gif_bytes.len() as u64,
                bytes: gif_bytes,
            },
            svg,
        )
        .expect("animated gif");
        assert!(!animated.is_thumbnail_only());
        assert_eq!(animated.image.frame_count(), 2);
    }

    #[test]
    fn rgba_to_render_image_swaps_channels_to_bgra() {
        let pixels = RgbaImage::from_pixel(2, 2, Rgba([10, 20, 30, 255]));
        let image = rgba_to_render_image(pixels);
        let bytes = image.as_bytes(0).expect("bgra bytes");
        assert_eq!(&bytes[..4], &[30, 20, 10, 255]);
    }

    struct SharedImageHost {
        first: Option<Arc<RenderImage>>,
        second: Option<Arc<RenderImage>>,
    }

    impl Render for SharedImageHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .children(self.first.clone().map(decoded_img))
                .children(self.second.clone().map(decoded_img))
        }
    }

    #[gpui::test]
    fn release_unused_image_keeps_shared_owner_and_drops_when_last_owner_releases(
        cx: &mut TestAppContext,
    ) {
        let shared = rgba_to_render_image(RgbaImage::from_pixel(16, 16, Rgba([1, 2, 3, 255])));
        let probe = shared.clone();
        let (host, visual) = cx.add_window_view(|_, _| SharedImageHost {
            first: Some(shared.clone()),
            second: Some(shared),
        });
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
        assert!(visual.update(|window, _| window.has_image_atlas_entry(&probe)));

        host.update(visual, |host, cx| {
            if let Some(image) = host.first.take() {
                release_unused_image(image, cx);
            }
            cx.notify();
        });
        for _ in 0..4 {
            visual.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.refresh();
            });
            visual.run_until_parked();
        }
        assert!(
            visual.update(|window, _| window.has_image_atlas_entry(&probe)),
            "a still-live second owner must retain its atlas entry"
        );

        let last = host.update(visual, |host, cx| {
            let taken = host.second.take().expect("second owner");
            cx.notify();
            taken
        });
        let weak = Arc::downgrade(&last);
        drop(probe);
        visual.update(|_, cx| release_unused_image(last, cx));
        for _ in 0..4 {
            visual.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.refresh();
            });
            visual.run_until_parked();
        }
        assert!(
            weak.upgrade().is_none(),
            "releasing the final owner drops the image cleanly"
        );
    }

    fn atlas_probe(id: gpui::ImageId) -> RenderImage {
        let mut probe = RenderImage::new([Frame::new(RgbaImage::from_pixel(
            1,
            1,
            Rgba([0, 0, 0, 255]),
        ))]);
        probe.id = id;
        probe
    }

    struct ClickCapturingImageHost {
        first: Option<Arc<RenderImage>>,
        second: Option<Arc<RenderImage>>,
    }

    impl Render for ClickCapturingImageHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let mut root = div();
            if let Some(first) = self.first.clone() {
                let captured = first.clone();
                root = root.child(
                    div()
                        .id("first-card")
                        .on_click(move |_, _, _| {
                            let _ = captured.id;
                        })
                        .child(decoded_img(first)),
                );
            }
            if let Some(second) = self.second.clone() {
                let captured = second.clone();
                root = root.child(
                    div()
                        .id("second-card")
                        .on_click(move |_, _, _| {
                            let _ = captured.id;
                        })
                        .child(decoded_img(second)),
                );
            }
            root
        }
    }

    struct StalledWindow {
        draws: Rc<Cell<usize>>,
    }

    impl Render for StalledWindow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.draws.set(self.draws.get() + 1);
            div()
        }
    }

    #[gpui::test]
    fn release_unused_image_reclaims_when_unrelated_window_never_draws_and_on_secondary_close(
        cx: &mut TestAppContext,
    ) {
        let shared = rgba_to_render_image(RgbaImage::from_pixel(32, 32, Rgba([10, 20, 30, 255])));
        let probe = atlas_probe(shared.id);
        let weak = Arc::downgrade(&shared);
        let owner = cx.add_window(|_, _| ClickCapturingImageHost {
            first: Some(shared.clone()),
            second: Some(shared),
        });
        let secondary_draws = Rc::new(Cell::new(0));
        let stalled = cx.add_window(|_, _| StalledWindow {
            draws: secondary_draws.clone(),
        });

        owner
            .update(cx, |_, window, _| window.refresh())
            .expect("initial owner draw");
        cx.run_until_parked();
        let initial_secondary_draws = secondary_draws.get();
        assert!(
            owner
                .update(cx, |_, window, _| window.has_image_atlas_entry(&probe))
                .expect("atlas check")
        );

        let advance_owner_only = |cx: &mut TestAppContext| {
            for _ in 0..4 {
                owner
                    .update(cx, |_, window, cx| {
                        window.simulate_next_frame(cx);
                        window.refresh();
                    })
                    .expect("owner frame");
                cx.run_until_parked();
            }
        };

        owner
            .update(cx, |host, _, cx| {
                if let Some(image) = host.first.take() {
                    release_unused_image(image, cx);
                }
                cx.notify();
            })
            .expect("release first owner");
        advance_owner_only(cx);
        assert_eq!(secondary_draws.get(), initial_secondary_draws);
        assert!(
            weak.upgrade().is_some(),
            "active second owner must stay alive"
        );
        assert!(
            owner
                .update(cx, |_, window, _| window.has_image_atlas_entry(&probe))
                .expect("atlas check"),
            "active second owner must keep its atlas entry"
        );

        owner
            .update(cx, |host, _, cx| {
                if let Some(image) = host.second.take() {
                    release_unused_image(image, cx);
                }
                cx.notify();
            })
            .expect("release final owner");
        advance_owner_only(cx);
        assert_eq!(
            secondary_draws.get(),
            initial_secondary_draws,
            "secondary window never drew"
        );
        assert!(
            weak.upgrade().is_none(),
            "final release must drop RenderImage even when an unrelated window never draws"
        );
        assert!(
            !owner
                .update(cx, |_, window, _| window.has_image_atlas_entry(&probe))
                .expect("atlas check"),
            "owning window atlas entry must be reclaimed even when an unrelated window never draws"
        );

        let second_img =
            rgba_to_render_image(RgbaImage::from_pixel(32, 32, Rgba([40, 50, 60, 255])));
        let probe2 = atlas_probe(second_img.id);
        let weak2 = Arc::downgrade(&second_img);
        owner
            .update(cx, |host, window, cx| {
                host.first = Some(second_img);
                cx.notify();
                window.refresh();
            })
            .expect("render second image");
        cx.run_until_parked();
        assert!(
            owner
                .update(cx, |_, window, _| window.has_image_atlas_entry(&probe2))
                .expect("second atlas check")
        );

        owner
            .update(cx, |host, _, cx| {
                if let Some(image) = host.first.take() {
                    release_unused_image(image, cx);
                }
                cx.notify();
            })
            .expect("release second image");
        cx.run_until_parked();
        stalled
            .update(cx, |_, window, _| window.remove_window())
            .expect("close stalled window");
        cx.run_until_parked();
        advance_owner_only(cx);
        assert!(
            weak2.upgrade().is_none(),
            "closing a stalled secondary window must not strand pending RenderImage release"
        );
        assert!(
            !owner
                .update(cx, |_, window, _| window.has_image_atlas_entry(&probe2))
                .expect("second atlas released"),
            "closing a stalled secondary window must not strand atlas reclamation"
        );
    }

    #[gpui::test]
    fn release_unused_image_reclaims_after_other_window_exhausts_retries_and_owner_draws_later(
        cx: &mut TestAppContext,
    ) {
        let initial = rgba_to_render_image(RgbaImage::from_pixel(32, 32, Rgba([11, 22, 33, 255])));
        let probe_initial = atlas_probe(initial.id);
        let weak_initial = Arc::downgrade(&initial);
        let stale_gallery = Some(crate::viewer::Gallery::new(
            Rc::from([crate::viewer::ViewerItem::image(
                Decoded::new(initial.clone(), 32., 32.),
                "queued.png".into(),
            )]),
            0,
        ));

        let owner = cx.add_window(|_, _| ClickCapturingImageHost {
            first: Some(initial),
            second: None,
        });
        let other_draws = Rc::new(Cell::new(0));
        let other = cx.add_window(|_, _| StalledWindow {
            draws: other_draws.clone(),
        });

        owner
            .update(cx, |_, window, _| window.refresh())
            .expect("initial owner draw");
        cx.run_until_parked();
        assert!(
            owner
                .update(cx, |_, window, _| window
                    .has_image_atlas_entry(&probe_initial))
                .expect("initial atlas present")
        );

        let drive_window =
            |handle: gpui::AnyWindowHandle, cx: &mut TestAppContext, frames: usize| -> Vec<usize> {
                let mut counts = Vec::with_capacity(frames);
                for _ in 0..frames {
                    let count = handle
                        .update(cx, |_, window, cx| {
                            let ran = window.simulate_next_frame(cx);
                            window.refresh();
                            ran
                        })
                        .expect("drive window");
                    cx.run_until_parked();
                    counts.push(count);
                }
                counts
            };

        owner
            .update(cx, |host, _, cx| {
                if let Some(image) = host.first.take() {
                    release_unused_image(image, cx);
                }
            })
            .expect("release while covered");
        cx.run_until_parked();

        let other_counts = drive_window(other.into(), cx, 6);
        assert_eq!(
            other_counts[4..],
            [0, 0],
            "other window must stop scheduling callbacks after its retry budget: {other_counts:?}"
        );
        assert!(
            weak_initial.upgrade().is_some(),
            "stale gallery capture still holds the image before owner wakes"
        );
        assert!(
            owner
                .update(cx, |_, window, _| window
                    .has_image_atlas_entry(&probe_initial))
                .expect("atlas still present while capture lives")
        );

        drop(stale_gallery);
        owner
            .update(cx, |_, _, cx| cx.notify())
            .expect("wake covered owner");
        let owner_counts = drive_window(owner.into(), cx, 4);
        assert_eq!(
            owner_counts[3], 0,
            "owner window must stop scheduling callbacks once reclaimed: {owner_counts:?}"
        );
        assert!(
            weak_initial.upgrade().is_none(),
            "weak image ref must expire after stale capture drops and owner redraws"
        );
        assert!(
            !owner
                .update(cx, |_, window, _| window
                    .has_image_atlas_entry(&probe_initial))
                .expect("atlas check after delayed owner draw"),
            "atlas tile must be reclaimed after another window exhausted its retry budget"
        );

        let old_img = rgba_to_render_image(RgbaImage::from_pixel(24, 24, Rgba([44, 55, 66, 255])));
        let probe_old = atlas_probe(old_img.id);
        let weak_old = Arc::downgrade(&old_img);
        owner
            .update(cx, |host, window, cx| {
                host.first = Some(old_img);
                cx.notify();
                window.refresh();
            })
            .expect("render old image");
        cx.run_until_parked();
        assert!(
            owner
                .update(cx, |_, window, _| window.has_image_atlas_entry(&probe_old))
                .expect("old atlas present")
        );

        let new_img = rgba_to_render_image(RgbaImage::from_pixel(24, 24, Rgba([77, 88, 99, 255])));
        let probe_new = atlas_probe(new_img.id);
        let weak_new = Arc::downgrade(&new_img);
        owner
            .update(cx, |host, _, cx| {
                if let Some(previous) = host.first.replace(new_img) {
                    release_unused_image(previous, cx);
                }
            })
            .expect("replace while covered");
        cx.run_until_parked();

        let other_counts = drive_window(other.into(), cx, 6);
        assert_eq!(
            other_counts[4..],
            [0, 0],
            "other window must not infinitely redraw during covered replacement: {other_counts:?}"
        );
        owner
            .update(cx, |_, _, cx| cx.notify())
            .expect("wake owner after replacement");
        drive_window(owner.into(), cx, 3);
        assert!(
            weak_old.upgrade().is_none(),
            "replaced image must expire after delayed owner draw"
        );
        assert!(
            !owner
                .update(cx, |_, window, _| window.has_image_atlas_entry(&probe_old))
                .expect("old atlas reclaimed"),
            "replaced image atlas tile must be removed after delayed owner draw"
        );
        assert!(
            weak_new.upgrade().is_some(),
            "replacement image must stay alive"
        );
        assert!(
            owner
                .update(cx, |_, window, _| window.has_image_atlas_entry(&probe_new))
                .expect("new atlas present"),
            "replacement image must stay in atlas"
        );

        let shared =
            rgba_to_render_image(RgbaImage::from_pixel(20, 20, Rgba([101, 102, 103, 255])));
        let probe_shared = atlas_probe(shared.id);
        let weak_shared = Arc::downgrade(&shared);
        owner
            .update(cx, |host, window, cx| {
                if let Some(previous) = host.first.replace(shared.clone()) {
                    release_unused_image(previous, cx);
                }
                host.second = Some(shared);
                cx.notify();
                window.refresh();
            })
            .expect("render shared image");
        cx.run_until_parked();
        assert!(
            owner
                .update(cx, |_, window, _| window
                    .has_image_atlas_entry(&probe_shared))
                .expect("shared atlas present")
        );

        owner
            .update(cx, |host, _, cx| {
                if let Some(first) = host.first.take() {
                    release_unused_image(first, cx);
                }
                cx.notify();
            })
            .expect("release first shared owner");
        cx.run_until_parked();
        let owner_shared_counts = drive_window(owner.into(), cx, 5);
        let other_shared_counts = drive_window(other.into(), cx, 5);
        assert_eq!(
            owner_shared_counts[4], 0,
            "owner must stop scheduling callbacks for live shared owner: {owner_shared_counts:?}"
        );
        assert_eq!(
            other_shared_counts[4], 0,
            "other window must stop scheduling callbacks for live shared owner: {other_shared_counts:?}"
        );
        assert!(
            weak_shared.upgrade().is_some(),
            "live second shared owner must keep RenderImage alive"
        );
        assert!(
            owner
                .update(cx, |_, window, _| window
                    .has_image_atlas_entry(&probe_shared))
                .expect("shared atlas preserved"),
            "live second shared owner must keep atlas entry"
        );

        owner
            .update(cx, |host, _, cx| {
                if let Some(last) = host.second.take() {
                    release_unused_image(last, cx);
                }
                cx.notify();
            })
            .expect("release final shared owner");
        cx.run_until_parked();
        drive_window(owner.into(), cx, 3);
        assert!(
            weak_shared.upgrade().is_none(),
            "releasing the final shared owner drops RenderImage without other window drawing"
        );
        assert!(
            !owner
                .update(cx, |_, window, _| window
                    .has_image_atlas_entry(&probe_shared))
                .expect("shared atlas reclaimed"),
            "releasing the final shared owner reclaims atlas tile"
        );

        let closing_img =
            rgba_to_render_image(RgbaImage::from_pixel(20, 20, Rgba([200, 100, 50, 255])));
        let weak_closing = Arc::downgrade(&closing_img);
        owner
            .update(cx, |host, window, cx| {
                host.first = Some(closing_img);
                cx.notify();
                window.refresh();
            })
            .expect("render closing image");
        cx.run_until_parked();
        owner
            .update(cx, |host, _, cx| {
                if let Some(image) = host.first.take() {
                    release_unused_image(image, cx);
                }
            })
            .expect("release before owner close");
        cx.run_until_parked();
        drive_window(other.into(), cx, 6);
        owner
            .update(cx, |_, window, _| window.remove_window())
            .expect("close covered owner window");
        cx.run_until_parked();
        assert!(
            weak_closing.upgrade().is_none(),
            "closing a covered owner window after another window exhausted retries drops the image"
        );
    }
}

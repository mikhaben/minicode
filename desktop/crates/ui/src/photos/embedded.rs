use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use gpui::{
    App, AppContext as _, EntityId, Global, Img, IntoElement, RenderImage, RenderOnce,
    SharedString, Styled, SvgRenderer, Task, Window, div, px,
};
use image::{AnimationDecoder, ImageFormat};
use minicode_app_client::rules::blobs::Blob;

use super::decoded::{render_bytes, still};
use super::{Decoded, decoded_image, decoded_img, release_unused_image};

pub const EMBEDDED_IMAGE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct Entry {
    full: Option<Decoded>,
    still: Option<Decoded>,
    failed: bool,
    load: Option<Task<()>>,
    used: u64,
}

impl Entry {
    fn bytes(&self) -> usize {
        [&self.full, &self.still]
            .into_iter()
            .flatten()
            .map(|image| render_bytes(&image.image))
            .sum()
    }
}

#[derive(Default)]
struct Viewer {
    held: HashSet<u64>,
    drawn: HashSet<u64>,
}

#[derive(Default)]
struct EmbeddedImages {
    entries: HashMap<u64, Entry>,
    viewers: HashMap<EntityId, Viewer>,
    uses: u64,
}

impl Global for EmbeddedImages {}

impl EmbeddedImages {
    fn bytes(&self) -> usize {
        self.entries.values().map(Entry::bytes).sum()
    }

    fn held(&self, key: u64) -> bool {
        self.viewers
            .values()
            .any(|viewer| viewer.held.contains(&key))
    }

    fn use_by(&mut self, viewer: EntityId, key: u64) -> &mut Entry {
        let seen = self.viewers.entry(viewer).or_default();
        seen.held.insert(key);
        seen.drawn.insert(key);
        self.uses += 1;
        let entry = self.entries.entry(key).or_default();
        entry.used = self.uses;
        entry
    }

    fn rest(&mut self, key: u64) -> Option<Arc<RenderImage>> {
        let entry = self.entries.get_mut(&key)?;
        let full = entry.full.take()?;
        if entry.still.is_none() {
            entry.still =
                still(&full.image).map(|image| Decoded::new(image, full.width, full.height));
        }
        Some(full.image)
    }

    fn trim(&mut self, budget: usize) -> Vec<Arc<RenderImage>> {
        let mut released = Vec::new();
        let mut kept = self.bytes();
        if kept <= budget {
            return released;
        }
        let drawn: HashSet<u64> = self
            .viewers
            .values()
            .flat_map(|viewer| viewer.drawn.iter().copied())
            .collect();
        let mut unseen: Vec<(u64, u64)> = self
            .entries
            .iter()
            .filter(|(key, entry)| !drawn.contains(key) && entry.load.is_none())
            .map(|(key, entry)| (entry.used, *key))
            .collect();
        unseen.sort_unstable();
        for (_, key) in &unseen {
            if kept <= budget {
                return released;
            }
            let before = self.entries[key].bytes();
            released.extend(self.rest(*key));
            kept = kept - before + self.entries[key].bytes();
        }
        for (_, key) in unseen {
            if kept <= budget {
                break;
            }
            let entry = self.entries.remove(&key).expect("an unseen image");
            kept -= entry.bytes();
            released.extend(entry.still.map(|still| still.image));
        }
        released
    }
}

fn release(released: Vec<Arc<RenderImage>>, cx: &mut App) {
    for image in released {
        release_unused_image(image, cx);
    }
}

fn trim_to_budget(cx: &mut App) {
    let released = cx
        .default_global::<EmbeddedImages>()
        .trim(EMBEDDED_IMAGE_BYTES);
    release(released, cx);
}

pub fn begin_embedded_images(viewer: EntityId, cx: &mut App) {
    let Some(seen) = cx
        .default_global::<EmbeddedImages>()
        .viewers
        .get_mut(&viewer)
    else {
        return;
    };
    seen.drawn.clear();
    cx.defer(trim_to_budget);
}

pub fn release_embedded_images(viewer: EntityId, cx: &mut App) {
    let images = cx.default_global::<EmbeddedImages>();
    let Some(seen) = images.viewers.remove(&viewer) else {
        return;
    };
    let released = seen
        .held
        .into_iter()
        .filter(|key| !images.held(*key))
        .collect::<Vec<_>>()
        .into_iter()
        .filter_map(|key| images.rest(key))
        .collect();
    release(released, cx);
    trim_to_budget(cx);
}

#[cfg(any(test, feature = "testing"))]
pub fn embedded_image_bytes(cx: &mut App) -> usize {
    cx.default_global::<EmbeddedImages>().bytes()
}

fn key(source: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    hasher.finish()
}

fn first_frame(format: ImageFormat, bytes: &[u8]) -> Option<image::Frame> {
    let bytes = std::io::Cursor::new(bytes);
    let mut frame = match format {
        ImageFormat::Gif => image::codecs::gif::GifDecoder::new(bytes)
            .ok()?
            .into_frames()
            .find_map(Result::ok)?,
        ImageFormat::WebP => {
            let mut decoder = image::codecs::webp::WebPDecoder::new(bytes).ok()?;
            if !decoder.has_animation() {
                return None;
            }
            decoder
                .set_background_color(image::Rgba([0, 0, 0, 0]))
                .ok()?;
            decoder.into_frames().find_map(Result::ok)?
        }
        _ => return None,
    };
    for pixel in frame.buffer_mut().as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(frame)
}

fn decoded_embedded(source: &str, svg: SvgRenderer) -> Result<Decoded, String> {
    let data = data_url::DataUrl::process(source).map_err(|error| error.to_string())?;
    let mime = data.mime_type();
    let declared = format!("{}/{}", mime.type_, mime.subtype);
    if gpui::ImageFormat::from_mime_type(&declared).is_none() {
        return Err(format!("{declared} is not an image this app can show"));
    }
    let (bytes, _) = data.decode_to_vec().map_err(|error| error.to_string())?;
    let format = image::guess_format(&bytes);
    if let Some(frame) = format
        .as_ref()
        .ok()
        .and_then(|format| first_frame(*format, &bytes))
    {
        let (width, height) = frame.buffer().dimensions();
        return Ok(Decoded::new(
            Arc::new(RenderImage::new([frame])),
            width as f32,
            height as f32,
        ));
    }
    let decoded = decoded_image(
        Blob {
            name: "Image".into(),
            mime_type: format
                .map_or("image/svg+xml", |format| format.to_mime_type())
                .into(),
            size: bytes.len() as u64,
            bytes,
        },
        svg,
    )?;
    Ok(Decoded::new(decoded.image, decoded.width, decoded.height))
}

fn finish(key: u64, loaded: Result<Decoded, String>, cx: &mut App) {
    let images = cx.default_global::<EmbeddedImages>();
    let Some(entry) = images.entries.get_mut(&key) else {
        return;
    };
    entry.load = None;
    match loaded {
        Ok(full) => entry.full = Some(full),
        Err(_) => entry.failed = true,
    }
    let viewers: Vec<EntityId> = images
        .viewers
        .iter()
        .filter(|(_, viewer)| viewer.held.contains(&key))
        .map(|(id, _)| *id)
        .collect();
    if viewers.is_empty() {
        let released = images.rest(key).into_iter().collect();
        release(released, cx);
    }
    trim_to_budget(cx);
    for viewer in viewers {
        cx.notify(viewer);
    }
}

#[derive(IntoElement)]
pub struct EmbeddedImage(SharedString);

pub fn embedded_image(source: SharedString) -> EmbeddedImage {
    EmbeddedImage(source)
}

pub fn sized_img(decoded: &Decoded) -> Img {
    decoded_img(decoded.image.clone())
        .w(px(decoded.width))
        .h(px(decoded.height))
        .aspect_ratio(decoded.width / decoded.height)
}

impl RenderOnce for EmbeddedImage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = key(&self.0);
        let svg = cx.svg_renderer();
        let viewer = window.current_view();
        let entry = cx.default_global::<EmbeddedImages>().use_by(viewer, key);
        let shown = entry.full.as_ref().or(entry.still.as_ref()).map(sized_img);
        if entry.full.is_none() && entry.load.is_none() && !entry.failed {
            let source = self.0;
            let load = cx.spawn(async move |cx| {
                let loaded = cx
                    .background_spawn(async move { decoded_embedded(&source, svg) })
                    .await;
                cx.update(|cx| finish(key, loaded, cx));
            });
            let images = cx.default_global::<EmbeddedImages>();
            images.use_by(viewer, key).load = Some(load);
        }
        match shown {
            Some(image) => image.max_w_full().into_any_element(),
            None => div().into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests;

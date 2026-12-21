use std::sync::Arc;

use gpui::{RenderImage, SvgRenderer};
use minicode_app_client::rules::blobs::Blob;

use super::{Decoded, decoded_image_with_source};

pub fn decoded_preview_with_source(
    source: Arc<Blob>,
    svg: SvgRenderer,
    (max_width, max_height): (u32, u32),
) -> Result<Decoded, String> {
    let decoded = decoded_image_with_source(source.clone(), svg)?;
    let Some(preview) = fitted(&decoded.image, max_width, max_height) else {
        return Ok(decoded);
    };
    let mut shown = Decoded::new(preview, decoded.width, decoded.height);
    shown.thumbnail_only = true;
    shown.encoded_source = Some(source);
    Ok(shown)
}

fn fitted(image: &RenderImage, max_width: u32, max_height: u32) -> Option<Arc<RenderImage>> {
    if image.frame_count() != 1 {
        return None;
    }
    let size = image.size(0);
    let (width, height) = (size.width.0.max(1) as u32, size.height.0.max(1) as u32);
    let scale = (max_width as f64 / width as f64).min(max_height as f64 / height as f64);
    if scale >= 1. {
        return None;
    }
    let pixels =
        image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(width, height, image.as_bytes(0)?)?;
    let edge = |edge: u32| ((edge as f64 * scale).round() as u32).max(1);
    let small = image::imageops::thumbnail(&pixels, edge(width), edge(height));
    Some(Arc::new(RenderImage::new([image::Frame::new(small)])))
}

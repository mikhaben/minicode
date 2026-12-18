use std::io::Cursor;

use image::imageops::{self, FilterType};
use image::{ImageFormat, ImageReader, Limits, RgbaImage};
use minicode_connection::minicode_protocol::sessions::ProjectLogoType;

pub const SOURCE_LIMIT: u64 = 20 * 1024 * 1024;
pub const SIDE: u32 = 256;
pub const HINT: &str = "Square PNG or SVG, 256 × 256 or larger";
const LARGEST_SIDE: u32 = 16_384;
const WIDEST_CROP: f32 = 2.5;
const ACCEPTED: &str = "Choose a PNG, JPG, WebP, GIF or SVG image.";

pub fn prepare(name: &str, bytes: Vec<u8>) -> Result<(ProjectLogoType, Vec<u8>), String> {
    let format = match image::guess_format(&bytes) {
        Ok(
            format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP),
        ) => format,
        _ if is_svg(&bytes) => return svg(name, bytes),
        _ => return Err(format!("{name} is {}. {ACCEPTED}", refused_kind(&bytes))),
    };
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(LARGEST_SIDE);
    limits.max_image_height = Some(LARGEST_SIDE);
    reader.limits(limits);
    let decoded = reader
        .decode()
        .map_err(|error| format!("{name} could not be read as an image ({error}). {ACCEPTED}"))?;
    let shaped = square(trim(decoded.to_rgba8()).ok_or_else(|| {
        format!("{name} is fully transparent, so it would show nothing. Choose another image.")
    })?);
    let mut png = Vec::new();
    shaped
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|error| format!("Cannot prepare {name} as a logo: {error}"))?;
    Ok((ProjectLogoType::Png, png))
}

fn svg(name: &str, bytes: Vec<u8>) -> Result<(ProjectLogoType, Vec<u8>), String> {
    let limit = super::logos::LOGO_LIMIT;
    if bytes.len() as u64 > limit {
        return Err(format!(
            "{name} is {}; an SVG logo can be up to {}. Choose a simpler SVG or a PNG.",
            megabytes(bytes.len() as u64),
            megabytes(limit)
        ));
    }
    Ok((ProjectLogoType::Svg, bytes))
}

pub fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024. * 1024.))
}

fn is_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    (text.starts_with("<svg") || text.starts_with("<?xml") || text.starts_with("<!--"))
        && text.contains("<svg")
}

fn refused_kind(bytes: &[u8]) -> &'static str {
    let brand = bytes.get(4..12).filter(|head| head.starts_with(b"ftyp"));
    match brand.map(|head| &head[4..8]) {
        Some(b"heic" | b"heix" | b"hevc" | b"mif1" | b"msf1") => {
            "a HEIC photo, which this picker cannot read; export it as JPG or PNG first"
        }
        Some(b"avif" | b"avis") => "an AVIF image, which this picker cannot read",
        Some(_) => "a video",
        None if bytes.starts_with(b"%PDF") => "a PDF",
        None if bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) => "a video",
        None if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"AVI ") => "a video",
        None => "not an image this picker reads",
    }
}

fn trim(image: RgbaImage) -> Option<RgbaImage> {
    let seen = |x: u32, y: u32| image.get_pixel(x, y)[3] > 0;
    let (width, height) = image.dimensions();
    let rows: Vec<u32> = (0..height)
        .filter(|&y| (0..width).any(|x| seen(x, y)))
        .collect();
    let columns: Vec<u32> = (0..width)
        .filter(|&x| (0..height).any(|y| seen(x, y)))
        .collect();
    let (top, bottom) = (*rows.first()?, *rows.last()?);
    let (left, right) = (*columns.first()?, *columns.last()?);
    Some(imageops::crop_imm(&image, left, top, right - left + 1, bottom - top + 1).to_image())
}

fn square(image: RgbaImage) -> RgbaImage {
    let (width, height) = image.dimensions();
    let (long, short) = (width.max(height), width.min(height));
    let opaque = image.pixels().all(|pixel| pixel[3] == u8::MAX);
    if opaque && long as f32 / short as f32 <= WIDEST_CROP {
        let cropped = imageops::crop_imm(
            &image,
            (width - short) / 2,
            (height - short) / 2,
            short,
            short,
        )
        .to_image();
        return shrink(cropped, short.min(SIDE), short.min(SIDE));
    }
    let scale = (SIDE as f32 / long as f32).min(1.);
    let (fit_w, fit_h) = (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    );
    let fitted = shrink(image, fit_w, fit_h);
    let side = fit_w.max(fit_h);
    let mut canvas = RgbaImage::new(side, side);
    imageops::overlay(
        &mut canvas,
        &fitted,
        i64::from((side - fit_w) / 2),
        i64::from((side - fit_h) / 2),
    );
    canvas
}

fn shrink(image: RgbaImage, width: u32, height: u32) -> RgbaImage {
    if image.dimensions() == (width, height) {
        image
    } else {
        imageops::resize(&image, width, height, FilterType::Lanczos3)
    }
}

#[cfg(test)]
#[path = "logo_image_tests.rs"]
mod tests;

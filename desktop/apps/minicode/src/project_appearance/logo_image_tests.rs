use super::*;
use image::{DynamicImage, Rgba};

const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);
const GREEN: Rgba<u8> = Rgba([0, 255, 0, 255]);
const BLUE: Rgba<u8> = Rgba([0, 0, 255, 255]);
const CLEAR: Rgba<u8> = Rgba([0, 0, 0, 0]);

fn bands(width: u32, height: u32, tall: bool) -> RgbaImage {
    RgbaImage::from_fn(width, height, |x, y| {
        let (at, of) = if tall { (y, height) } else { (x, width) };
        match at * 4 / of {
            0 => RED,
            3 => BLUE,
            _ => GREEN,
        }
    })
}

fn encoded(image: RgbaImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Vec::new();
    let image = match format {
        ImageFormat::Jpeg => DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(image).to_rgb8()),
        _ => DynamicImage::ImageRgba8(image),
    };
    image
        .write_to(&mut Cursor::new(&mut bytes), format)
        .expect("synthetic image");
    bytes
}

fn prepared(image: RgbaImage, format: ImageFormat) -> RgbaImage {
    let (kind, png) = prepare("logo", encoded(image, format)).expect("prepared logo");
    assert_eq!(kind, ProjectLogoType::Png);
    image::load_from_memory_with_format(&png, ImageFormat::Png)
        .expect("a PNG")
        .to_rgba8()
}

fn near(pixel: &Rgba<u8>, want: Rgba<u8>) -> bool {
    pixel
        .0
        .iter()
        .zip(want.0)
        .all(|(have, want)| have.abs_diff(want) < 40)
}

#[test]
fn a_portrait_photo_is_cropped_top_and_bottom_into_a_256_square() {
    let logo = prepared(bands(600, 1300, true), ImageFormat::Jpeg);
    assert_eq!(logo.dimensions(), (SIDE, SIDE));
    for y in [2, SIDE / 2, SIDE - 3] {
        assert!(
            near(logo.get_pixel(SIDE / 2, y), GREEN),
            "row {y} keeps the middle"
        );
    }
}

#[test]
fn a_landscape_photo_is_cropped_at_both_sides() {
    let logo = prepared(bands(1200, 500, false), ImageFormat::Png);
    assert_eq!(logo.dimensions(), (SIDE, SIDE));
    for x in [2, SIDE - 3] {
        assert!(
            near(logo.get_pixel(x, SIDE / 2), GREEN),
            "column {x} keeps the middle"
        );
    }
}

#[test]
fn a_transparent_logo_is_trimmed_and_fitted_whole_on_a_clear_square() {
    let mut wide = RgbaImage::from_pixel(900, 500, CLEAR);
    for x in 100..800 {
        for y in 200..300 {
            wide.put_pixel(x, y, if x < 150 { RED } else { BLUE });
        }
    }
    let logo = prepared(wide, ImageFormat::Png);
    assert_eq!(logo.dimensions(), (SIDE, SIDE));
    assert!(
        near(logo.get_pixel(1, SIDE / 2), RED),
        "the left end of the mark survives"
    );
    assert_eq!(logo.get_pixel(SIDE / 2, 2)[3], 0, "the padding stays clear");
}

#[test]
fn a_very_wide_opaque_wordmark_is_fitted_not_cut() {
    let logo = prepared(bands(1500, 300, false), ImageFormat::Png);
    assert_eq!(logo.dimensions(), (SIDE, SIDE));
    assert!(
        near(logo.get_pixel(1, SIDE / 2), RED),
        "the first letter survives"
    );
    assert!(
        near(logo.get_pixel(SIDE - 2, SIDE / 2), BLUE),
        "the last letter survives"
    );
    assert_eq!(logo.get_pixel(SIDE / 2, 2)[3], 0);
}

#[test]
fn a_small_icon_keeps_its_own_size_instead_of_being_blown_up() {
    let logo = prepared(RgbaImage::from_pixel(48, 48, GREEN), ImageFormat::Png);
    assert_eq!(logo.dimensions(), (48, 48));
}

#[test]
fn a_gif_and_a_webp_become_png_logos() {
    for format in [ImageFormat::Gif, ImageFormat::WebP] {
        let logo = prepared(RgbaImage::from_pixel(300, 300, GREEN), format);
        assert_eq!(logo.dimensions(), (SIDE, SIDE), "{format:?}");
    }
}

#[test]
fn an_svg_stays_a_vector() {
    let svg = br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg"/>"#.to_vec();
    assert_eq!(
        prepare("logo.svg", svg.clone()),
        Ok((ProjectLogoType::Svg, svg))
    );
}

#[test]
fn files_that_are_not_images_are_named_in_the_refusal() {
    let mp4 = [b"\0\0\0\x18ftypmp42".as_slice(), &[0; 16]].concat();
    let heic = [b"\0\0\0\x18ftypheic".as_slice(), &[0; 16]].concat();
    for (bytes, said) in [
        (b"%PDF-1.7".to_vec(), "clip.pdf is a PDF."),
        (mp4, "clip.pdf is a video."),
        (heic, "clip.pdf is a HEIC photo"),
        (
            b"plain text".to_vec(),
            "clip.pdf is not an image this picker reads.",
        ),
    ] {
        let error = prepare("clip.pdf", bytes).expect_err("refused");
        assert!(error.starts_with(said), "{error}");
    }
}

#[test]
fn a_fully_transparent_image_is_refused_rather_than_shown_empty() {
    let error = prepare(
        "blank.png",
        encoded(RgbaImage::from_pixel(64, 64, CLEAR), ImageFormat::Png),
    )
    .expect_err("nothing to show");
    assert!(error.contains("fully transparent"), "{error}");
}

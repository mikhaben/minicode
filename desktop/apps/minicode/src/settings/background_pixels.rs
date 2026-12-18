use image::{ImageReader, RgbaImage, imageops};
use std::io::Cursor;
use std::path::Path;

pub use minicode_app_client::rules::appearance_prefs::NewThreadBackgroundEffect as Effect;

pub fn read_image(path: &Path) -> Result<RgbaImage, String> {
    let length = std::fs::metadata(path)
        .map_err(|error| error.to_string())?
        .len();
    if length > 25 * 1024 * 1024 {
        return Err(format!(
            "Background is {length} bytes; the limit is 26214400 bytes. Choose a smaller image."
        ));
    }
    let bytes = std::fs::read(path)
        .map_err(|error| format!("Cannot read background {}: {error}", path.display()))?;
    if bytes.len() > 25 * 1024 * 1024 {
        return Err(format!(
            "Background is {} bytes; the limit is 26214400 bytes. Choose a smaller image.",
            bytes.len()
        ));
    }
    let image = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| error.to_string())?
        .decode()
        .map_err(|error| format!("Choose a PNG, JPG, GIF, or WebP image: {error}"))?;
    Ok(if image.width() > 2048 || image.height() > 2048 {
        image.thumbnail(2048, 2048)
    } else {
        image
    }
    .into_rgba8())
}

pub fn import_image(source: &Path, directory: &Path) -> Result<String, String> {
    let image = read_image(source)?;
    std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let path = directory.join(format!("chat-background-{}.png", uuid::Uuid::new_v4()));
    image
        .save(&path)
        .map_err(|error| format!("Cannot save background: {error}"))?;
    Ok(path.to_string_lossy().into_owned())
}

pub fn remove_managed_image(path: &str, directory: &Path) -> Result<(), String> {
    if path.is_empty() {
        return Ok(());
    }
    let path = Path::new(path);
    if path.parent() != Some(directory) {
        return Ok(());
    }
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "Cannot remove background {}: {error}",
            path.display()
        )),
    }
}

pub fn background_fade(y: f32, empty: bool, haze: bool) -> f32 {
    let stops: &[(f32, f32)] = match (empty, haze) {
        (true, true) => &[
            (0., 1.),
            (0.19, 1.),
            (0.30, 0.94),
            (0.42, 0.72),
            (0.54, 0.42),
            (0.66, 0.16),
            (0.78, 0.04),
            (0.90, 0.),
        ],
        (false, true) => &[(0., 1.), (0.18, 1.), (0.76, 0.)],
        (true, false) => &[
            (0., 1.),
            (0.19, 1.),
            (0.30, 0.79),
            (0.42, 0.50),
            (0.54, 0.20),
            (0.64, 0.05),
            (0.72, 0.),
        ],
        (false, false) => &[
            (0., 1.),
            (0.18, 1.),
            (0.32, 0.61),
            (0.47, 0.32),
            (0.62, 0.11),
            (0.72, 0.),
        ],
    };
    for pair in stops.windows(2) {
        if y <= pair[1].0 {
            let t = ((y - pair[0].0) / (pair[1].0 - pair[0].0)).clamp(0., 1.);
            return pair[0].1 + (pair[1].1 - pair[0].1) * t;
        }
    }
    0.
}

pub fn background_texture(source: RgbaImage, effect: Effect) -> RgbaImage {
    if matches!(effect, Effect::None | Effect::GradientBlur) {
        source
    } else {
        effect_pixels(&source, effect, true, false, 1., [0; 3])
    }
}

pub fn software_background_texture(
    source: &RgbaImage,
    effect: Effect,
    empty: bool,
    preview: bool,
) -> RgbaImage {
    if effect == Effect::GradientBlur {
        effect_pixels(source, effect, empty, preview, 1., default_background())
    } else {
        background_texture(source.clone(), effect)
    }
}

pub fn render_background(
    source: &RgbaImage,
    effect: Effect,
    width: u32,
    height: u32,
    empty: bool,
) -> RgbaImage {
    render_background_scaled(
        source,
        effect,
        (width, height),
        empty,
        false,
        1.,
        default_background(),
    )
}

fn default_background() -> [u8; 3] {
    let color = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE)
        .bg
        .to_rgb();
    [color.r, color.g, color.b].map(|channel| (channel * 255.).round() as u8)
}

pub fn render_background_scaled(
    source: &RgbaImage,
    effect: Effect,
    size: (u32, u32),
    empty: bool,
    preview: bool,
    scale: f32,
    background: [u8; 3],
) -> RgbaImage {
    let textured = if matches!(
        effect,
        Effect::Dither | Effect::Ascii | Effect::Halftone | Effect::Scanlines
    ) {
        effect_pixels(source, effect, empty, preview, scale, background)
    } else {
        source.clone()
    };
    let covered = cover_image(&textured, size.0, size.1);
    let mut output = if effect == Effect::GradientBlur {
        effect_pixels(&covered, effect, empty, preview, scale, background)
    } else {
        covered
    };
    let height = output.height();
    if preview && effect != Effect::GradientBlur {
        return output;
    }
    for (_, y, pixel) in output.enumerate_pixels_mut() {
        pixel[3] = (pixel[3] as f32
            * background_fade(
                y as f32 / height as f32,
                empty,
                effect == Effect::GradientBlur,
            ))
        .round() as u8;
    }
    output
}
fn cover_image(source: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    let scale = (2048. / width.max(height).max(1) as f64).min(1.);
    let width = (width as f64 * scale).round().max(1.) as u32;
    let height = (height as f64 * scale).round().max(1.) as u32;
    let aspect = width as f64 / height as f64;
    let crop_width = source
        .width()
        .min((source.height() as f64 * aspect).round().max(1.) as u32);
    let crop_height = source
        .height()
        .min((source.width() as f64 / aspect).round().max(1.) as u32);
    let cropped = imageops::crop_imm(
        source,
        (source.width() - crop_width) / 2,
        (source.height() - crop_height) / 2,
        crop_width,
        crop_height,
    )
    .to_image();
    imageops::resize(&cropped, width, height, imageops::FilterType::Triangle)
}
fn effect_pixels(
    source: &RgbaImage,
    effect: Effect,
    empty: bool,
    preview: bool,
    scale: f32,
    background: [u8; 3],
) -> RgbaImage {
    let (width, height) = source.dimensions();
    let mut output = source.clone();
    let soft = (effect == Effect::GradientBlur).then(|| {
        imageops::blur(
            source,
            if preview {
                2.
            } else if empty {
                7.
            } else {
                5.
            } * scale,
        )
    });
    let strong = (effect == Effect::GradientBlur).then(|| {
        imageops::blur(
            source,
            if preview {
                5.
            } else if empty {
                18.
            } else {
                12.
            } * scale,
        )
    });
    const BAYER: [[f32; 4]; 4] = [
        [0., 8., 2., 10.],
        [12., 4., 14., 6.],
        [3., 11., 1., 9.],
        [15., 7., 13., 5.],
    ];
    const GLYPHS: [[u8; 7]; 10] = [
        [0, 0, 0, 0, 0, 0, 0],
        [0, 0, 0, 0, 0, 4, 0],
        [0, 4, 0, 0, 4, 0, 0],
        [0, 0, 0, 14, 0, 0, 0],
        [0, 0, 14, 0, 14, 0, 0],
        [0, 4, 4, 31, 4, 4, 0],
        [0, 21, 14, 31, 14, 21, 0],
        [10, 10, 31, 10, 31, 10, 10],
        [17, 2, 4, 4, 8, 16, 17],
        [14, 17, 23, 21, 23, 16, 14],
    ];
    let sample = |x: u32, y: u32| source.get_pixel(x.min(width - 1), y.min(height - 1));
    let luma = |p: &image::Rgba<u8>| {
        (p[0] as f32 * 0.2126 + p[1] as f32 * 0.7152 + p[2] as f32 * 0.0722).round()
    };
    for (x, y, pixel) in output.enumerate_pixels_mut() {
        let at = y as f32 / height as f32;
        match effect {
            Effect::None => {}
            Effect::Dither => {
                let p = sample(x / 2 * 2 + 1, y / 2 * 2 + 1);
                let peak = p[0].max(p[1]).max(p[2]) as f32;
                let gain = if peak / 255.
                    > (BAYER[(y / 2 % 4) as usize][(x / 2 % 4) as usize] + 0.5) / 16.
                {
                    255. / peak.max(1.)
                } else {
                    0.08
                };
                for c in 0..3 {
                    pixel[c] = (p[c] as f32 * gain).round() as u8;
                }
                pixel[3] = p[3];
            }
            Effect::Ascii => {
                let p = sample(x / 6 * 6 + 3, y / 8 * 8 + 4);
                let glyph = &GLYPHS[((luma(p) / 255.).sqrt() * 9.) as usize];
                let ink =
                    x % 6 < 5 && y % 8 < 7 && (glyph[(y % 8) as usize] & (1 << (4 - x % 6))) != 0;
                for c in 0..3 {
                    pixel[c] = (pixel[c] as f32 * 0.6 + if ink { p[c] as f32 * 0.4 } else { 0. })
                        .round() as u8;
                }
            }
            Effect::Halftone => {
                let radius = 2. * (0.3 + 0.7 * (luma(sample(x / 4 * 4, y / 4 * 4)) / 255.).sqrt());
                let p = sample(x / 4 * 4 + 2, y / 4 * 4 + 2);
                let distance = (x as f32 % 4. - 1.5).hypot(y as f32 % 4. - 1.5);
                let coverage = (radius + 0.5 - distance).clamp(0., 1.) * p[3] as f32 / 255.;
                for c in 0..3 {
                    pixel[c] = (pixel[c] as f32 * 0.6 + p[c] as f32 * coverage * 0.4).round() as u8;
                }
            }
            Effect::Scanlines => {
                if y % 3 == 0 {
                    for c in 0..3 {
                        pixel[c] = (pixel[c] as f32 * 0.52).round() as u8;
                    }
                }
            }
            Effect::GradientBlur => {
                let soft_mix = ((at - 0.18) / if empty { 0.42 } else { 0.52 }).clamp(0., 1.);
                let strong_mix = ((at - if empty { 0.28 } else { 0.22 })
                    / if empty { 0.48 } else { 0.54 })
                .clamp(0., 1.);
                let darken = if empty {
                    if at < 0.38 {
                        ((at - 0.16) / 0.22).clamp(0., 1.) * 0.26
                    } else if at < 0.55 {
                        0.26 + (at - 0.38) / 0.17 * 0.29
                    } else {
                        0.55 + ((at - 0.55) / 0.20).clamp(0., 1.) * 0.23
                    }
                } else {
                    ((at - 0.15) / 0.61).clamp(0., 1.) * 0.70
                };
                for c in 0..3 {
                    let a = pixel[c] as f32 * (1. - soft_mix)
                        + soft
                            .as_ref()
                            .expect("haze creates the soft layer")
                            .get_pixel(x, y)[c] as f32
                            * soft_mix;
                    let b = a * (1. - strong_mix)
                        + strong
                            .as_ref()
                            .expect("haze creates the strong layer")
                            .get_pixel(x, y)[c] as f32
                            * strong_mix;
                    let mix = if y % 3 == 0 {
                        1. - (1. - darken) * 0.64
                    } else {
                        darken
                    };
                    pixel[c] = (b * (1. - mix) + background[c] as f32 * mix).round() as u8;
                }
            }
        }
    }
    output
}

pub fn png_bytes(image: RgbaImage) -> Result<Vec<u8>, String> {
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(bytes.into_inner())
}

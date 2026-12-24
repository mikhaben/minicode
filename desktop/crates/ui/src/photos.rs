use crate::type_scale::TextStep;
use futures::AsyncReadExt;
use image::AnimationDecoder;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, Asset, Hsla, Image, ImageFormat, ImageSource, Pixels, RenderImage, Resource,
    SMOOTH_SVG_SCALE_FACTOR, SharedString, Size, SvgRenderer, Window, img,
};
use minicode_app_client::rules::attachments::{
    AttachmentCategory, MAX_ATTACHMENT_BYTES, attachment_category,
};
use minicode_app_client::rules::blobs::Blob;
use minicode_protocol::auth::DeviceKind;
use minicode_protocol::sessions::{Attachment, ImageRef};

use crate::viewer::Gallery;

mod decoded;
mod embedded;
mod files_view;
mod preview;
pub mod svg_guard;

pub use decoded::{
    Decoded, decoded_image_with_source, decoded_thumbnail, decoded_thumbnail_with_source,
    release_unused_image, rgba_to_render_image,
};
#[cfg(any(test, feature = "testing"))]
pub use embedded::embedded_image_bytes;
pub use embedded::{
    EMBEDDED_IMAGE_BYTES, begin_embedded_images, embedded_image, release_embedded_images, sized_img,
};
pub use files_view::files_with_open;
pub use preview::decoded_preview_with_source;

const SVG_DISPLAY_LONG_EDGE: f32 = 512.;
#[derive(Clone, Debug)]
pub enum ImageLoad {
    Loading,
    Ready(Decoded),
    Failed(String),
}

#[cfg(target_os = "macos")]
pub(crate) fn encoded_image_clipboard(format: ImageFormat, bytes: Vec<u8>) -> gpui::ClipboardItem {
    gpui::ClipboardItem::new_image(&Image::from_bytes(format, bytes))
}

pub fn decoded_image(blob: Blob, svg: SvgRenderer) -> Result<Decoded, String> {
    let mime = image::guess_format(&blob.bytes)
        .map(|format| format.to_mime_type())
        .unwrap_or(&blob.mime_type);
    let format = ImageFormat::from_mime_type(mime)
        .ok_or_else(|| format!("{} is not an image this app can show", blob.mime_type))?;
    if format == ImageFormat::Svg {
        return decoded_svg(&blob, svg)
            .map_err(|error| format!("{} could not be decoded: {error}", blob.name));
    }
    let image = match format {
        ImageFormat::Webp => decoded_webp(blob.bytes, svg),
        _ => Image::from_bytes(format, blob.bytes)
            .to_image_data(svg)
            .map_err(|error| error.to_string()),
    }
    .map_err(|error| format!("{} could not be decoded: {error}", blob.name))?;
    let pixels = image.size(0);
    Ok(Decoded::with_thumbnail(
        image,
        pixels.width.0 as f32,
        pixels.height.0 as f32,
    ))
}

fn decoded_svg(blob: &Blob, svg: SvgRenderer) -> Result<Decoded, String> {
    let sanitized = svg_guard::sanitize_svg(&blob.bytes)?;
    let parsed = svg
        .parse_svg_without_images(&sanitized)
        .map_err(|error| error.to_string())?;
    let (width, height) = parsed.size();
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return Err("SVG has no visible size".into());
    }
    let long_edge = width.max(height);
    let scale = if long_edge < SVG_DISPLAY_LONG_EDGE {
        SVG_DISPLAY_LONG_EDGE / long_edge
    } else if long_edge > svg_guard::MAX_SVG_RASTER_EDGE {
        svg_guard::MAX_SVG_RASTER_EDGE / long_edge
    } else {
        1.
    };
    let image = svg
        .render_parsed(&parsed, scale)
        .map_err(|error| error.to_string())?;
    Ok(Decoded::new(image, width * scale, height * scale))
}

pub fn drawn_svg(
    bytes: &[u8],
    svg: &SvgRenderer,
    fit_box: Option<(f32, f32)>,
    device_scale: f32,
) -> Result<Decoded, String> {
    let sanitized = svg_guard::sanitize_svg(bytes)?;
    let parsed = svg
        .parse_svg_without_images(&sanitized)
        .map_err(|error| error.to_string())?;
    let device_scale = if device_scale.is_finite() {
        device_scale.max(1.)
    } else {
        1.
    };
    let (width, height) = parsed.size();
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return Err("SVG has no visible size".into());
    }
    let ratio = fit_box
        .filter(|(w, h)| w.is_finite() && h.is_finite() && *w > 0. && *h > 0.)
        .map_or(1., |(max_width, max_height)| {
            (max_width / width).min(max_height / height)
        });
    let fitted_width = width * ratio;
    let fitted_height = height * ratio;
    let image = svg
        .render_parsed(&parsed, device_scale / SMOOTH_SVG_SCALE_FACTOR * ratio)
        .map_err(|error| error.to_string())?;
    Ok(Decoded::new(image, fitted_width, fitted_height))
}

fn decoded_webp(bytes: Vec<u8>, svg: SvgRenderer) -> Result<Arc<RenderImage>, String> {
    let mut decoder = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&bytes))
        .map_err(|error| error.to_string())?;
    if !decoder.has_animation() {
        return Image::from_bytes(ImageFormat::Webp, bytes)
            .to_image_data(svg)
            .map_err(|error| error.to_string());
    }
    decoder
        .set_background_color(image::Rgba([0, 0, 0, 0]))
        .map_err(|error| error.to_string())?;
    let frames: Vec<_> = decoder
        .into_frames()
        .filter_map(Result::ok)
        .map(|mut frame| {
            for pixel in frame.buffer_mut().as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            frame
        })
        .collect();
    if frames.is_empty() {
        return Err("WebP could not be decoded: all frames failed".into());
    }
    Ok(Arc::new(RenderImage::new(frames)))
}

pub fn decoded_img(image: Arc<RenderImage>) -> gpui::Img {
    img(ImageSource::Render(image))
}

pub struct ImageResource;

impl Asset for ImageResource {
    type Source = Resource;
    type Output = Result<Arc<RenderImage>, gpui::ImageCacheError>;

    fn load(
        source: Resource,
        cx: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        let client = cx.http_client();
        let svg = cx.svg_renderer();
        let assets = cx.asset_source().clone();
        async move {
            let fail = |message: String| gpui::ImageCacheError::Asset(message.into());
            let bytes = match source {
                Resource::Path(path) => std::fs::read(path.as_ref())?,
                Resource::Uri(uri) if uri.as_ref().starts_with("data:") => {
                    let data = data_url::DataUrl::process(uri.as_ref())
                        .map_err(|error| fail(error.to_string()))?;
                    let mime = data.mime_type();
                    if ImageFormat::from_mime_type(&format!("{}/{}", mime.type_, mime.subtype))
                        .is_none()
                    {
                        return Err(fail("Embedded avatar is not a supported image".into()));
                    }
                    data.decode_to_vec()
                        .map_err(|error| fail(error.to_string()))?
                        .0
                }
                Resource::Uri(uri) => {
                    let mut response = client.get(uri.as_ref(), ().into(), true).await?;
                    if !response.status().is_success() {
                        return Err(gpui::ImageCacheError::BadStatus {
                            uri,
                            status: response.status(),
                            body: String::new(),
                        });
                    }
                    let mut bytes = Vec::new();
                    response.body_mut().read_to_end(&mut bytes).await?;
                    bytes
                }
                Resource::Embedded(path) => assets
                    .load(&path)?
                    .ok_or_else(|| fail(format!("Embedded image not found: {path}")))?
                    .to_vec(),
            };
            let mime_type = image::guess_format(&bytes)
                .map(|format| format.to_mime_type())
                .unwrap_or("image/svg+xml");
            decoded_image(
                Blob {
                    name: "Image".into(),
                    mime_type: mime_type.into(),
                    size: bytes.len() as u64,
                    bytes,
                },
                svg,
            )
            .map(|decoded| decoded.image)
            .map_err(fail)
        }
    }
}

pub fn resource_img(source: impl Into<Resource>) -> gpui::Img {
    let source = source.into();
    img(move |window: &mut Window, cx: &mut App| window.use_asset::<ImageResource>(&source, cx))
}

pub type OpenPhoto = Rc<dyn Fn(Gallery, &mut Window, &mut App)>;
pub type OpenFile = Rc<dyn Fn(&FileRef, &mut Window, &mut App)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Sent,
    Reply,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRef {
    pub key: String,
    pub blob_id: Option<String>,
    pub name: String,
    pub alt: String,
    pub mime_type: String,
    pub size: u64,
    pub detail: Option<String>,
    pub from_phone: bool,
}

impl FileRef {
    pub fn of_image(image: &ImageRef) -> FileRef {
        FileRef {
            key: image.blob_id.clone(),
            blob_id: Some(image.blob_id.clone()).filter(|id| !id.is_empty()),
            name: image.name.clone(),
            alt: image
                .alt
                .as_ref()
                .filter(|alt| !alt.is_empty())
                .unwrap_or(&image.name)
                .clone(),
            mime_type: image.mime_type.clone(),
            size: image.size,
            detail: None,
            from_phone: false,
        }
    }

    pub fn of_attachment(attachment: &Attachment, index: usize, environment: &str) -> FileRef {
        let key = attachment
            .blob_id
            .clone()
            .or_else(|| attachment.path.clone())
            .unwrap_or_else(|| index.to_string());
        let detail = attachment.blob_id.is_none().then(|| {
            format!(
                "Path on {environment}: {}",
                attachment.path.as_deref().unwrap_or("undefined")
            )
        });
        FileRef {
            key,
            blob_id: attachment.blob_id.clone(),
            name: attachment.name.clone(),
            alt: attachment.name.clone(),
            mime_type: attachment.mime_type.clone(),
            size: attachment.size,
            detail,
            from_phone: attachment
                .origin
                .as_ref()
                .is_some_and(|origin| origin.kind == DeviceKind::Mobile),
        }
    }

    pub fn photo_blob(&self) -> Option<&str> {
        let photo = attachment_category(&self.name, &self.mime_type) == AttachmentCategory::Image
            && self.size <= MAX_ATTACHMENT_BYTES;
        self.blob_id.as_deref().filter(|_| photo)
    }
}

#[derive(Clone)]
pub enum Photo {
    Chip,
    Loading,
    Ready(Decoded),
    Failed(String),
}

impl std::fmt::Debug for Photo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Photo::Chip => f.write_str("Chip"),
            Photo::Loading => f.write_str("Loading"),
            Photo::Ready(decoded) => write!(f, "Ready({:?})", decoded.image.id),
            Photo::Failed(error) => write!(f, "Failed({error:?})"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct File {
    pub file: FileRef,
    pub photo: Photo,
}

impl File {
    pub fn new(file: FileRef, images: &HashMap<String, ImageLoad>) -> File {
        let photo = match file.photo_blob() {
            None => Photo::Chip,
            Some(blob) => match images.get(blob) {
                None | Some(ImageLoad::Loading) => Photo::Loading,
                Some(ImageLoad::Ready(image)) => Photo::Ready(image.clone()),
                Some(ImageLoad::Failed(error)) => Photo::Failed(error.clone()),
            },
        };
        File { file, photo }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Frame {
    Ring(Hsla),
    Border { line: Hsla, fill: Hsla },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PhotoTexts {
    pub loading: SharedString,
    pub failed: SharedString,
    pub size: TextStep,
    pub ink: Hsla,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Caption {
    pub top: Pixels,
    pub gap: Pixels,
    pub size: TextStep,
    pub ink: Hsla,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FilesLook {
    pub radius: Pixels,
    pub tile_radius: Pixels,
    pub frame: Frame,
    pub texts: Option<PhotoTexts>,
    pub caption: Option<Caption>,
    pub fill: Hsla,
    pub tile_fill: Hsla,
    pub ink: Hsla,
    pub ink2: Hsla,
    pub ink3: Hsla,
    pub reply: Size<Pixels>,
    pub sent: Size<Pixels>,
    pub sent_share: f32,
    pub gap: Pixels,
    pub mark_gap: Pixels,
    pub icon: Pixels,
    pub small_icon: Pixels,
    pub chip: Size<Pixels>,
    pub chip_tile: Pixels,
    pub chip_gap: Pixels,
    pub chip_pad_right: Pixels,
    pub name_size: TextStep,
    pub meta_size: TextStep,
    pub chip_line: f32,
}

impl FilesLook {
    pub fn reply_size(&self, width: f32, height: f32) -> (f32, f32) {
        let scale = (self.reply.width.as_f32() / width)
            .min(self.reply.height.as_f32() / height)
            .min(1.);
        (width * scale, height * scale)
    }
}

pub fn files(look: &FilesLook, files: &[File], variant: Variant, open: &OpenPhoto) -> gpui::Div {
    files_with_open(look, files, variant, open, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::a11y::{Control, Tree};
    use crate::type_scale::{PX_11, PX_12};
    use gpui::{Context, IntoElement, Render, TestAppContext, px, size};
    use std::cell::RefCell;

    #[gpui::test]
    fn svg_display_size_enlarges_icons_preserves_aspect_and_leaves_large_images_alone(
        cx: &mut TestAppContext,
    ) {
        for (width, height, expected) in [
            ("1em", "1em", (512., 512.)),
            ("12", "12", (512., 512.)),
            ("12", "8", (512., 512. * 2. / 3.)),
            ("24", "96", (128., 512.)),
            ("2000", "1000", (2000., 1000.)),
        ] {
            let bytes = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 24 24" fill="currentColor"><path d="M0 0h24v24H0z"/></svg>"#,
            ).into_bytes();
            let decoded = decoded_image(
                Blob {
                    name: "icon.svg".into(),
                    mime_type: "image/svg+xml".into(),
                    size: bytes.len() as u64,
                    bytes,
                },
                cx.update(|cx| cx.svg_renderer()),
            )
            .expect("synthetic vector image");
            assert_eq!(
                (decoded.width, decoded.height),
                expected,
                "{width} x {height}"
            );
            let raster = decoded.image.size(0);
            assert_eq!(
                (raster.width.0 as f32, raster.height.0 as f32),
                (
                    (expected.0 * SMOOTH_SVG_SCALE_FACTOR).floor(),
                    (expected.1 * SMOOTH_SVG_SCALE_FACTOR).floor()
                )
            );
            assert!(
                decoded
                    .image
                    .as_bytes(0)
                    .expect("raster pixels")
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|pixel| pixel[3] != 0),
                "{width} x {height} is empty"
            );
        }
    }

    #[gpui::test]
    fn raster_preview_uses_contents_when_the_filename_has_another_image_type(
        cx: &mut TestAppContext,
    ) {
        for (format, name, mime) in [
            (image::ImageFormat::Jpeg, "screenshot.png", "image/png"),
            (image::ImageFormat::Png, "photo.jpg", "image/jpeg"),
            (image::ImageFormat::Gif, "animation.png", "image/png"),
            (image::ImageFormat::WebP, "photo.jpeg", "image/jpeg"),
        ] {
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                12,
                6,
                image::Rgb([30, 90, 180]),
            ))
            .write_to(&mut bytes, format)
            .expect("synthetic raster");
            let bytes = bytes.into_inner();
            let decoded = decoded_image(
                Blob {
                    name: name.into(),
                    mime_type: mime.into(),
                    size: bytes.len() as u64,
                    bytes,
                },
                cx.update(|cx| cx.svg_renderer()),
            )
            .expect("a mislabeled image still previews");
            assert_eq!((decoded.width, decoded.height), (12., 6.));
        }
        assert!(
            decoded_image(
                Blob {
                    name: "broken.png".into(),
                    mime_type: "image/png".into(),
                    size: 3,
                    bytes: vec![1, 2, 3]
                },
                cx.update(|cx| cx.svg_renderer()),
            )
            .is_err()
        );
    }

    #[gpui::test]
    fn raster_display_size_keeps_the_png_dimensions(cx: &mut TestAppContext) {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            12,
            6,
            image::Rgba([0, 0, 0, 255]),
        ))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("synthetic PNG");
        let bytes = bytes.into_inner();
        let decoded = decoded_image(
            Blob {
                name: "icon.png".into(),
                mime_type: "image/png".into(),
                size: bytes.len() as u64,
                bytes,
            },
            cx.update(|cx| cx.svg_renderer()),
        )
        .expect("PNG decodes");
        assert_eq!((decoded.width, decoded.height), (12., 6.));
        assert_eq!(
            (
                decoded.image.size(0).width.0,
                decoded.image.size(0).height.0
            ),
            (12, 6)
        );
    }

    type Opened = Rc<RefCell<Vec<(Vec<String>, usize)>>>;

    struct Photos(FilesLook, Vec<File>, Opened);

    impl Render for Photos {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let opened = self.2.clone();
            let open: OpenPhoto = Rc::new(move |gallery, _, _| {
                let names = gallery.items().iter().map(|item| item.name.clone());
                opened.borrow_mut().push((names.collect(), gallery.start()));
            });
            files(&self.0, &self.1, Variant::Reply, &open)
        }
    }

    fn svg(cx: &mut TestAppContext) -> Decoded {
        let bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"><rect width="8" height="4" fill="red"/></svg>"#;
        decoded_image(
            Blob {
                name: "wide.svg".into(),
                mime_type: "image/svg+xml".into(),
                size: bytes.len() as u64,
                bytes: bytes.to_vec(),
            },
            cx.update(|cx| cx.svg_renderer()),
        )
        .expect("the fixture SVG")
    }

    fn look() -> FilesLook {
        let t = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        FilesLook {
            radius: px(4.),
            tile_radius: px(2.),
            frame: Frame::Ring(t.stroke_control),
            texts: None,
            caption: None,
            fill: t.fill_control,
            tile_fill: t.fill_subtle,
            ink: t.text,
            ink2: t.text_secondary,
            ink3: t.text_tertiary,
            reply: size(px(100.), px(100.)),
            sent: size(px(120.), px(90.)),
            sent_share: 1.,
            gap: px(6.),
            mark_gap: px(4.),
            icon: px(16.),
            small_icon: px(12.),
            chip: size(px(180.), px(48.)),
            chip_tile: px(36.),
            chip_gap: px(6.),
            chip_pad_right: px(12.),
            name_size: PX_12,
            meta_size: PX_11,
            chip_line: 1.3,
        }
    }

    fn shown(key: &str, mime_type: &str, photo: Photo) -> File {
        File {
            file: FileRef {
                key: key.into(),
                blob_id: Some(key.into()),
                name: key.into(),
                alt: key.into(),
                mime_type: mime_type.into(),
                size: 8,
                detail: None,
                from_phone: false,
            },
            photo,
        }
    }

    #[gpui::test]
    fn a_photo_opens_among_the_ready_photos_of_its_own_files_only(cx: &mut TestAppContext) {
        let image = svg(cx);
        let message = vec![
            shown("first.svg", "image/svg+xml", Photo::Ready(image.clone())),
            shown("notes.pdf", "application/pdf", Photo::Chip),
            shown("waiting.svg", "image/svg+xml", Photo::Loading),
            shown("broken.png", "image/png", Photo::Failed("bad".into())),
            shown("second.svg", "image/svg+xml", Photo::Ready(image.clone())),
            shown("third.svg", "image/svg+xml", Photo::Ready(image)),
        ];
        let opened = Rc::new(RefCell::new(Vec::new()));
        let observed = opened.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Photos(look(), message, opened));
        cx.run_until_parked();
        let second = cx
            .debug_bounds("photo-second.svg")
            .expect("the second photo");
        cx.simulate_click(second.center(), gpui::Modifiers::default());
        let names = ["first.svg", "second.svg", "third.svg"].map(str::to_owned);
        assert_eq!(*observed.borrow(), [(names.to_vec(), 1)]);
    }

    #[gpui::test]
    fn a_screen_reader_names_ready_loading_and_phone_photos(cx: &mut TestAppContext) {
        let bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"><rect width="8" height="4" fill="red"/></svg>"#;
        let decoded = decoded_image(
            Blob {
                name: "wide.svg".into(),
                mime_type: "image/svg+xml".into(),
                size: bytes.len() as u64,
                bytes: bytes.to_vec(),
            },
            cx.update(|cx| cx.svg_renderer()),
        )
        .expect("the fixture SVG");
        let file = |key: &str, name: &str, photo, from_phone| File {
            file: FileRef {
                key: key.into(),
                blob_id: Some(key.into()),
                name: name.into(),
                alt: name.into(),
                mime_type: "image/svg+xml".into(),
                size: bytes.len() as u64,
                detail: None,
                from_phone,
            },
            photo,
        };
        let mut generated = FileRef::of_image(&ImageRef {
            blob_id: "ready".into(),
            name: "wide.svg".into(),
            mime_type: "image/svg+xml".into(),
            size: bytes.len() as u64,
            alt: Some("A wide red banner".into()),
        });
        generated.from_phone = true;
        let shown = vec![
            File {
                file: generated,
                photo: Photo::Ready(decoded),
            },
            file("waiting", "waiting.svg", Photo::Loading, false),
        ];
        let t = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        let look = FilesLook {
            radius: px(4.),
            tile_radius: px(2.),
            frame: Frame::Ring(t.stroke_control),
            texts: None,
            caption: None,
            fill: t.fill_control,
            tile_fill: t.fill_subtle,
            ink: t.text,
            ink2: t.text_secondary,
            ink3: t.text_tertiary,
            reply: size(px(100.), px(100.)),
            sent: size(px(120.), px(90.)),
            sent_share: 1.,
            gap: px(6.),
            mark_gap: px(4.),
            icon: px(16.),
            small_icon: px(12.),
            chip: size(px(180.), px(48.)),
            chip_tile: px(36.),
            chip_gap: px(6.),
            chip_pad_right: px(12.),
            name_size: PX_12,
            meta_size: PX_11,
            chip_line: 1.3,
        };
        let opened = Rc::new(RefCell::new(Vec::new()));
        let observed = opened.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Photos(look, shown, opened));
        cx.simulate_a11y_activation();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let controls = cx.update(|window, _| Tree::read(window).expect("photo accessibility tree"));
        assert_eq!(
            controls.controls(),
            [
                Control::new("Button", "Open wide.svg full screen"),
                Control::new("Image", "A wide red banner"),
                Control::new("Image", "From a phone"),
                Control::new("Image", "Loading waiting.svg"),
            ]
        );
        let photo = cx.debug_bounds("photo-ready").expect("the generated photo");
        cx.simulate_click(photo.center(), gpui::Modifiers::default());
        assert_eq!(
            *observed.borrow(),
            [(vec!["A wide red banner".to_owned()], 0)]
        );
    }

    #[gpui::test]
    fn non_openable_attachment_chips_do_not_expose_inert_buttons(cx: &mut TestAppContext) {
        struct Chips(FilesLook, Vec<File>);

        impl Render for Chips {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let open_photo: OpenPhoto = Rc::new(|_, _, _| {});
                let open_file: OpenFile = Rc::new(|_, _, _| {});
                files_with_open(
                    &self.0,
                    &self.1,
                    Variant::Sent,
                    &open_photo,
                    Some(&open_file),
                )
            }
        }

        let t = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        let look = FilesLook {
            radius: px(4.),
            tile_radius: px(2.),
            frame: Frame::Border {
                line: t.stroke_control,
                fill: t.fill_subtle,
            },
            texts: None,
            caption: None,
            fill: t.fill_control,
            tile_fill: t.fill_subtle,
            ink: t.text,
            ink2: t.text_secondary,
            ink3: t.text_tertiary,
            reply: size(px(100.), px(100.)),
            sent: size(px(120.), px(90.)),
            sent_share: 1.,
            gap: px(6.),
            mark_gap: px(4.),
            icon: px(16.),
            small_icon: px(12.),
            chip: size(px(180.), px(48.)),
            chip_tile: px(36.),
            chip_gap: px(6.),
            chip_pad_right: px(12.),
            name_size: PX_12,
            meta_size: PX_11,
            chip_line: 1.3,
        };
        let shown = vec![
            File {
                file: FileRef {
                    key: "blob-pdf".into(),
                    name: "spec.pdf".into(),
                    alt: "spec.pdf".into(),
                    mime_type: "application/pdf".into(),
                    size: 1024,
                    blob_id: Some("b-pdf".into()),
                    detail: None,
                    from_phone: false,
                },
                photo: Photo::Chip,
            },
            File {
                file: FileRef {
                    key: "blob-mp4".into(),
                    name: "clip.mp4".into(),
                    alt: "clip.mp4".into(),
                    mime_type: "video/mp4".into(),
                    size: 2048,
                    blob_id: Some("b-mp4".into()),
                    detail: None,
                    from_phone: false,
                },
                photo: Photo::Chip,
            },
            File {
                file: FileRef {
                    key: "/tmp/readme.md".into(),
                    name: "readme.md".into(),
                    alt: "readme.md".into(),
                    mime_type: "text/markdown".into(),
                    size: 512,
                    blob_id: None,
                    detail: Some("/tmp/readme.md".into()),
                    from_phone: false,
                },
                photo: Photo::Chip,
            },
            File {
                file: FileRef {
                    key: "no-detail".into(),
                    name: "orphan.txt".into(),
                    alt: "orphan.txt".into(),
                    mime_type: "text/plain".into(),
                    size: 128,
                    blob_id: None,
                    detail: None,
                    from_phone: false,
                },
                photo: Photo::Chip,
            },
        ];
        let (_, cx) = cx.add_window_view(move |_, _| Chips(look, shown));
        cx.simulate_a11y_activation();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let controls = cx.update(|window, _| Tree::read(window).expect("chip accessibility tree"));
        let buttons: Vec<String> = controls
            .controls()
            .into_iter()
            .filter(|control| control.role == "Button")
            .map(|control| control.name)
            .collect();
        assert_eq!(buttons, ["Open clip.mp4", "Open readme.md"]);
    }
}

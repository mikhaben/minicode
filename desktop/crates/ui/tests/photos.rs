use minicode_ui::type_scale::{PX_11, PX_12, PX_15};
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    Context, IntoElement, ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window,
    div, px, size,
};
use minicode_app_client::rules::blobs::Blob;
use minicode_protocol::sessions::{TaskItem, TaskStatus, TasksBlock};
use minicode_theme::{MiniMode, minibot_tokens};
use minicode_ui::photos::{
    Caption, Decoded, File, FileRef, FilesLook, Frame, ImageLoad, OpenPhoto, PhotoTexts, Variant,
    decoded_image, files,
};
use minicode_ui::tasks::{TasksLook, tasks};

const WIDE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="840" height="300"><rect width="840" height="300" fill="red"/></svg>"#;

#[cfg(unix)]
#[gpui::test]
fn decoding_svg_never_reads_a_local_marker_or_resolves_data_images(cx: &mut TestAppContext) {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().expect("owned SVG test root");
    let marker = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="green"/></svg>"#;
    let (mut reads, mut writer) = std::io::pipe().expect("owned marker pipe");
    writer.write_all(marker).expect("seed the marker image");
    drop(writer);
    let path = root.path().join("marker.svg");
    symlink(format!("/dev/fd/{}", reads.as_raw_fd()), &path).expect("owned marker image path");
    let embedded: String = marker.iter().map(|byte| format!("%{byte:02X}")).collect();
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"><rect width="8" height="4" fill="red"/><image href="{}" x="4" width="4" height="4"/><image href="data:image/svg+xml,{}" width="4" height="4"/></svg>"#,
        path.display(),
        embedded,
    );
    let decoded = decoded_image(
        Blob {
            name: "untrusted.svg".into(),
            mime_type: "image/svg+xml".into(),
            size: svg.len() as u64,
            bytes: svg.into_bytes(),
        },
        cx.update(|cx| cx.svg_renderer()),
    )
    .expect("the SVG's own shapes still rasterize");
    let mut unread = Vec::new();
    reads
        .read_to_end(&mut unread)
        .expect("inspect remaining marker bytes");
    assert_eq!(
        unread, marker,
        "decoding must not read the referenced local image"
    );
    assert_eq!((decoded.width, decoded.height), (512., 256.));
    assert!(
        decoded
            .image
            .as_bytes(0)
            .expect("rasterized pixels")
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel == &[0, 0, 255, 255]),
        "only the SVG's own red rectangle is rasterized"
    );
}

fn look() -> FilesLook {
    let ink = minibot_tokens(MiniMode::Night).ink3;
    FilesLook {
        radius: px(4.),
        tile_radius: px(2.),
        frame: Frame::Ring(ink),
        texts: None,
        caption: None,
        fill: ink,
        tile_fill: ink,
        ink,
        ink2: ink,
        ink3: ink,
        reply: size(px(100.), px(100.)),
        sent: size(px(200.), px(150.)),
        sent_share: 1.,
        gap: px(10.),
        mark_gap: px(2.),
        icon: px(16.),
        small_icon: px(12.),
        chip: size(px(180.), px(64.)),
        chip_tile: px(40.),
        chip_gap: px(6.),
        chip_pad_right: px(10.),
        name_size: PX_12,
        meta_size: PX_11,
        chip_line: 1.2,
    }
}

struct Shown {
    look: FilesLook,
    variant: Variant,
    files: Vec<File>,
}

impl Render for Shown {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let open: OpenPhoto = Rc::new(|_, _, _| {});
        div()
            .size_full()
            .child(files(&self.look, &self.files, self.variant, &open))
    }
}

fn decoded(cx: &mut TestAppContext) -> Decoded {
    let blob = Blob {
        name: "wide.svg".into(),
        mime_type: "image/svg+xml".into(),
        size: WIDE.len() as u64,
        bytes: WIDE.as_bytes().to_vec(),
    };
    decoded_image(blob, cx.update(|cx| cx.svg_renderer())).expect("the svg decodes")
}

fn file(key: &str, name: &str, mime: &str, images: &HashMap<String, ImageLoad>) -> File {
    File::new(
        FileRef {
            key: key.into(),
            blob_id: Some(key.into()),
            name: name.into(),
            alt: name.into(),
            mime_type: mime.into(),
            size: 2_000,
            detail: None,
            from_phone: false,
        },
        images,
    )
}

fn drawn(cx: &mut TestAppContext, variant: Variant, files: Vec<File>) -> &mut VisualTestContext {
    drawn_with(cx, look(), variant, files)
}

fn drawn_with(
    cx: &mut TestAppContext,
    look: FilesLook,
    variant: Variant,
    files: Vec<File>,
) -> &mut VisualTestContext {
    let (_, cx) = cx.add_window_view(move |_, _| Shown {
        look,
        variant,
        files,
    });
    cx.run_until_parked();
    cx
}

#[gpui::test]
fn photos_and_chips_take_their_sizes_from_the_apps_look(cx: &mut TestAppContext) {
    let image = decoded(cx);
    let images = HashMap::from([("wide".to_owned(), ImageLoad::Ready(image))]);
    let sent = vec![
        file("wide", "wide.svg", "image/svg+xml", &images),
        file(
            "notes",
            "a rather long file name that has to truncate somewhere.pdf",
            "application/pdf",
            &images,
        ),
    ];
    let cx = drawn(cx, Variant::Sent, sent);
    let photo = cx.debug_bounds("photo-wide").expect("the sent photo");
    assert_eq!(photo.size, size(px(200.), px(150.)));
    let chip = cx.debug_bounds("file-notes").expect("the chip");
    assert_eq!(chip.size.height, px(64.));
    assert_eq!(chip.size.width, px(180.));
}

#[gpui::test]
fn a_reply_photo_shrinks_into_the_looks_box(cx: &mut TestAppContext) {
    let image = decoded(cx);
    let images = HashMap::from([("wide".to_owned(), ImageLoad::Ready(image))]);
    let reply = vec![file("wide", "wide.svg", "image/svg+xml", &images)];
    let cx = drawn(cx, Variant::Reply, reply);
    let photo = cx.debug_bounds("photo-wide").expect("the reply photo");
    assert_eq!(photo.size.width, px(100.));
    assert!(
        (photo.size.height.as_f32() - 100. * 300. / 840.).abs() < 0.5,
        "{photo:?}"
    );
}

fn generated_look() -> FilesLook {
    let t = minibot_tokens(MiniMode::Night);
    FilesLook {
        frame: Frame::Border {
            line: t.line2,
            fill: t.sunk,
        },
        texts: Some(PhotoTexts {
            loading: "Loading generated image…".into(),
            failed: "Could not open generated image.".into(),
            size: PX_12,
            ink: t.ink3,
        }),
        caption: Some(Caption {
            top: px(4.),
            gap: px(8.),
            size: PX_11,
            ink: t.ink3,
        }),
        reply: size(px(10_000.), px(640.)),
        ..look()
    }
}

#[gpui::test]
fn a_look_with_texts_says_loading_and_failure_in_words_instead_of_a_tile_or_chip(
    cx: &mut TestAppContext,
) {
    let images = HashMap::from([
        ("late".to_owned(), ImageLoad::Loading),
        ("lost".to_owned(), ImageLoad::Failed("denied".into())),
    ]);
    let shown = vec![
        file("late", "late.png", "image/png", &images),
        file("lost", "lost.png", "image/png", &images),
    ];
    let cx = drawn_with(cx, generated_look(), Variant::Reply, shown);
    for key in ["late", "lost"] {
        let text: &'static str = format!("photo-text-{key}").leak();
        let tile: &'static str = format!("photo-{key}").leak();
        let chip: &'static str = format!("file-{key}").leak();
        assert!(cx.debug_bounds(text).is_some(), "{key} says nothing");
        assert!(cx.debug_bounds(tile).is_none(), "{key} drew a tile");
        assert!(cx.debug_bounds(chip).is_none(), "{key} drew a chip");
    }
}

#[gpui::test]
fn a_bordered_photo_keeps_its_size_inside_the_border_with_its_caption_under_it(
    cx: &mut TestAppContext,
) {
    let image = decoded(cx);
    let images = HashMap::from([("wide".to_owned(), ImageLoad::Ready(image))]);
    let shown = vec![file("wide", "wide.svg", "image/svg+xml", &images)];
    let cx = drawn_with(cx, generated_look(), Variant::Reply, shown);
    let frame = cx.debug_bounds("photo-wide").expect("the frame");
    assert_eq!(frame.size, size(px(842.), px(302.)));
    let caption = cx.debug_bounds("caption-wide").expect("the caption");
    assert_eq!(caption.top(), frame.bottom() + px(4.));
}

struct Listed {
    word: fn(TaskStatus) -> &'static str,
}

impl Render for Listed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let ink = minibot_tokens(MiniMode::Night).ink3;
        let look = TasksLook {
            text_size: PX_15,
            line_height: 1.5,
            ink,
            meta_size: PX_12,
            meta_ink: ink,
            list_top: px(8.),
            indent: px(16.),
            item_gap: px(2.),
            status_word: self.word,
        };
        let block = TasksBlock {
            id: "plan".into(),
            text: "Plan".into(),
            key: None,
            provider_session_id: None,
            explanation: None,
            items: vec![TaskItem {
                id: None,
                text: "Ship".into(),
                status: TaskStatus::Completed,
            }],
        };
        div().w(px(600.)).child(tasks(&look, &block))
    }
}

fn status_width(cx: &mut TestAppContext, word: fn(TaskStatus) -> &'static str) -> f32 {
    let (_, cx) = cx.add_window_view(move |_, _| Listed { word });
    cx.run_until_parked();
    let status = cx.debug_bounds("task-plan-0-status").expect("the status");
    status.size.width.as_f32()
}

#[gpui::test]
fn each_task_reads_its_status_in_the_apps_words(cx: &mut TestAppContext) {
    let short = status_width(cx, |_| "Done");
    let long = status_width(
        cx,
        |_| "finished, reviewed, verified against the spec, merged, released and announced to every team that asked for it",
    );
    assert!(long > short * 3., "{long} vs {short}");
}

#[gpui::test]
fn warm_fonts_prepares_text_svg_decoding(cx: &mut TestAppContext) {
    gpui::SvgRenderer::warm_system_fonts();
    let renderer = cx.update(|cx| cx.svg_renderer());
    renderer.warm_fonts();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60"><text x="8" y="32" font-size="16">Warm</text></svg>"#;
    let decoded = decoded_image(
        Blob {
            name: "warm.svg".into(),
            mime_type: "image/svg+xml".into(),
            size: svg.len() as u64,
            bytes: svg.as_bytes().to_vec(),
        },
        renderer,
    )
    .expect("pre-warmed text SVG decodes");
    assert!(
        ((decoded.width / decoded.height) - (200. / 60.)).abs() < 0.05,
        "unexpected decoded aspect ratio: {}x{}",
        decoded.width,
        decoded.height
    );
    assert!(decoded.image.size(0).width > gpui::DevicePixels(0));
}

fn png(width: u32, height: u32) -> Blob {
    let pixels = image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    pixels
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("encode the synthetic screenshot");
    let bytes = bytes.into_inner();
    Blob {
        name: "screenshot.png".into(),
        mime_type: "image/png".into(),
        size: bytes.len() as u64,
        bytes,
    }
}

#[gpui::test]
fn a_screenshot_keeps_its_pixels_and_gets_a_small_thumbnail(cx: &mut TestAppContext) {
    let svg = cx.update(|cx| cx.svg_renderer());
    let shot = decoded_image(png(1624, 984), svg.clone()).expect("the screenshot decodes");
    let full = shot.image.size(0);
    assert_eq!((full.width.0, full.height.0), (1624, 984));
    let thumbnail = shot.thumbnail().size(0);
    assert_eq!(
        (thumbnail.width.0, thumbnail.height.0),
        (317, 192),
        "the thumbnail keeps the aspect ratio at a 192 px short edge"
    );
    let small = decoded_image(png(300, 200), svg).expect("the small image decodes");
    assert!(
        std::sync::Arc::ptr_eq(&small.thumbnail(), &small.image),
        "an image already near thumbnail size draws its own pixels"
    );
}

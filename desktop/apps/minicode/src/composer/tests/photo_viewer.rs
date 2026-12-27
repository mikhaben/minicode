use super::*;
use minicode_ui::draft_files::Bytes;

#[gpui::test]
fn a_jpeg_named_png_from_the_picker_has_a_clickable_preview(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let composer = composer(&host, cx);
    let dir = tempfile::tempdir().expect("synthetic attachment directory");
    let path = dir.path().join("Screenshot.png");
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        12,
        6,
        image::Rgb([30, 90, 180]),
    ))
    .save_with_format(&path, image::ImageFormat::Jpeg)
    .expect("JPEG with a PNG filename");
    composer.update(cx, |composer, cx| composer.pick(cx));
    cx.simulate_path_prompt_response(|_| Some(vec![path]));
    crate::settings::flow_tests::until(cx, "decoded picker attachment", |cx| {
        composer
            .read(cx)
            .files
            .first()
            .is_some_and(|file| file.photo.is_some())
    });
    minicode_launch::testing::render_frame(cx);
    crate::settings::view::control_tests::click_role(
        cx,
        "Button",
        "Open Screenshot.png full screen",
    );
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("viewer-image").is_some(),
        "click opens full-screen image"
    );
    cx.simulate_keystrokes("escape");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert!(composer.read_with(cx, |composer, _| composer.viewing.is_none()));
}

fn shot(cx: &mut VisualTestContext) -> DraftFile {
    let pixels = crate::settings::background_pixels::png_bytes(image::RgbaImage::new(2, 2))
        .expect("a synthetic png");
    let photo = cx.update(|_, cx| {
        minicode_ui::photos::decoded_image(
            minicode_app_client::rules::blobs::Blob {
                name: "shot.png".into(),
                mime_type: "image/png".into(),
                size: pixels.len() as u64,
                bytes: pixels.clone(),
            },
            cx.svg_renderer(),
        )
        .expect("a decoded photo")
    });
    let mut file = DraftFile::new(
        Bytes::Held(std::sync::Arc::new(pixels.clone())),
        "shot.png",
        Some("image/png"),
        pixels.len() as u64,
    );
    file.photo = Some(photo);
    file
}

#[gpui::test]
fn escape_closes_an_attached_photos_preview_while_the_chat_idles_or_works(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let composer = composer(&host, cx);
    let file = shot(cx);
    for busy in [false, true] {
        follow(&host, busy, serde_json::json!({}), cx);
        cx.update(|window, cx| {
            composer.update(cx, |composer, cx| {
                composer.files = vec![file.clone()];
                composer.open_file(&file, window, cx);
            })
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("viewer-image").is_some(),
            "the preview opens"
        );
        cx.simulate_keystrokes("escape");
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(
            composer.read_with(cx, |composer, _| composer.viewing.is_none()),
            "Escape closes the preview when busy is {busy}"
        );
    }
}

#[gpui::test]
fn an_attached_photos_preview_steps_through_the_other_attached_photos_and_skips_other_files(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    let composer = composer(&host, cx);
    let photo = shot(cx);
    let named = |name: &str| {
        let mut file = photo.clone();
        file.id = name.into();
        file.name = name.into();
        file
    };
    let mut notes = named("notes.txt");
    notes.photo = None;
    let files = vec![
        named("one.png"),
        notes,
        named("two.png"),
        named("three.png"),
    ];
    let first = files[0].clone();
    cx.update(|window, cx| {
        composer.update(cx, |composer, cx| {
            composer.files = files;
            composer.open_file(&first, window, cx);
        })
    });
    cx.run_until_parked();
    let arrows = |cx: &mut VisualTestContext| {
        (
            cx.debug_bounds("viewer-previous").is_some(),
            cx.debug_bounds("viewer-next").is_some(),
        )
    };
    assert_eq!(arrows(cx), (false, true), "the first photo only goes on");
    for expected in [(true, true), (true, false), (true, false)] {
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        assert_eq!(arrows(cx), expected, "notes.txt is not a stop");
    }
    let previous = cx.debug_bounds("viewer-previous").expect("the back arrow");
    cx.simulate_click(previous.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(arrows(cx), (true, true), "the back arrow steps back");
    assert!(
        composer.read_with(cx, |composer, _| composer.viewing.is_some()),
        "stepping keeps the preview open"
    );
}

#[gpui::test]
fn an_attached_video_is_a_stop_in_the_attached_photos_preview(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let composer = composer(&host, cx);
    let photo = shot(cx);
    let mut clip = photo.clone();
    clip.id = "clip.mp4".into();
    clip.name = "clip.mp4".into();
    clip.mime_type = "video/mp4".into();
    clip.photo = None;
    cx.update(|window, cx| {
        composer.update(cx, |composer, cx| {
            composer.files = vec![photo.clone(), clip];
            composer.open_file(&photo, window, cx);
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("viewer-image").is_some());
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("viewer-video").is_some(),
        "the video is the next stop"
    );
    assert!(
        cx.debug_bounds("viewer-play").is_some(),
        "the video has a play control"
    );
    assert!(cx.debug_bounds("viewer-next").is_none());
}

#[gpui::test]
fn a_37mb_draft_mov_plays_from_clicking_its_card_without_playing_on_remove(
    cx: &mut TestAppContext,
) {
    use std::cell::RefCell;
    use std::rc::Rc;

    let played = Rc::new(RefCell::new(Vec::<(String, &'static str, bool, u64)>::new()));
    let seen = played.clone();
    cx.update(|cx| {
        cx.set_global(minicode_ui::video_player::VideoPlayerOverride(Rc::new(
            move |_, name, video, _| {
                seen.borrow_mut().push((
                    name.to_owned(),
                    video.mime,
                    matches!(
                        video.source,
                        minicode_ui::video_player::VideoSource::LocalFile { .. }
                    ),
                    video.len(),
                ));
            },
        )));
    });

    let dir = tempfile::tempdir().expect("temp video dir");
    let mov_path = dir.path().join("Screen Recording 2026.mov");
    let size = 37 * 1024 * 1024u64;
    let file = std::fs::File::create(&mov_path).expect("create synthetic mov");
    file.set_len(size).expect("set 37 MB length");
    {
        use std::io::Write;
        let mut header = std::fs::OpenOptions::new()
            .write(true)
            .open(&mov_path)
            .expect("open mov");
        header
            .write_all(b"\0\0\0\x14ftypqt  \0\0\x02\0qt  ")
            .expect("write qt header");
    }

    let (host, cx) = open(None, cx);
    let composer = composer(&host, cx);
    let draft_mov = DraftFile::from_path(&mov_path).expect("draft mov");
    assert_eq!(draft_mov.size, size);
    composer.update(cx, |composer, cx| {
        composer.add(vec![draft_mov], cx);
    });
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);

    let card = cx
        .debug_bounds("composer-file-Screen Recording 2026.mov")
        .expect("37 MB MOV draft card");
    let face = cx
        .debug_bounds("composer-file-face-Screen Recording 2026.mov")
        .expect("37 MB MOV draft face");
    let text_area = gpui::point(face.right() + px(24.), card.center().y);
    assert!(card.contains(&text_area));
    cx.simulate_click(text_area, gpui::Modifiers::none());
    crate::settings::flow_tests::until(cx, "37 MB draft MOV launches playback", |_| {
        played.borrow().len() == 1
    });
    assert_eq!(
        played.borrow().as_slice(),
        [(
            "Screen Recording 2026.mov".to_owned(),
            "video/quicktime",
            true,
            size,
        )]
    );

    let remove = cx
        .debug_bounds("composer-remove-Screen Recording 2026.mov")
        .expect("remove button");
    cx.simulate_click(remove.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(
        composer.read_with(cx, |composer, _| composer.files.is_empty()),
        "remove removes the draft file"
    );
    assert_eq!(
        played.borrow().len(),
        1,
        "clicking remove must not trigger video playback"
    );
}

use super::*;

const SHOT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="red"/></svg>"#;

#[gpui::test]
fn a_sent_path_svg_is_loaded_and_renders_as_a_clickable_image(cx: &mut TestAppContext) {
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": "Look at this",
          "attachments": [
            { "path": "/synthetic/shot.svg", "name": "shot.svg", "mimeType": "image/svg+xml",
              "kind": "image", "size": SHOT.len() },
            { "path": "/synthetic/notes.txt", "name": "notes.txt", "mimeType": "text/plain",
              "kind": "file", "size": 4 }
          ],
          "turn": { "runId": "r1", "state": "settled" } }
    ])));
    let waiting = transcript.unloaded_path_images();
    assert_eq!(waiting.len(), 1, "only the image needs reading");
    assert_eq!(waiting[0].path.as_deref(), Some("/synthetic/shot.svg"));
    let image = decoded_image(
        Blob {
            name: "shot.svg".into(),
            mime_type: "image/svg+xml".into(),
            size: SHOT.len() as u64,
            bytes: SHOT.as_bytes().to_vec(),
        },
        cx.update(|cx| cx.svg_renderer()),
    )
    .expect("the synthetic SVG decodes");
    assert!(
        image
            .image
            .as_bytes(0)
            .expect("rasterized SVG pixels")
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] != 0)
    );
    transcript.set_image("path:/synthetic/shot.svg".into(), ImageLoad::Ready(image));
    assert!(transcript.unloaded_path_images().is_empty());
    let (host, cx) = mount_host(transcript, cx);
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let tree = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("reader tree");
    assert!(
        tree.controls()
            .iter()
            .any(|control| control.name == "Open shot.svg full screen")
    );
    assert!(cx.debug_bounds("composer-file-notes.txt").is_some());
    let thumb = cx
        .debug_bounds("composer-file-face-shot.svg")
        .expect("SVG thumbnail");
    cx.simulate_click(thumb.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.photos_opened.clone()),
        vec!["shot.svg"]
    );
}

fn sent_with_files(text: &str) -> HostSession {
    session(json!([
        { "role": "user", "id": "u1", "text": text,
          "attachments": [
            { "blobId": "b1", "name": "shot.svg", "mimeType": "image/svg+xml", "kind": "image",
              "size": SHOT.len(), "origin": { "kind": "mobile", "deviceId": "synthetic-phone" } },
            { "blobId": "b2", "name": "notes.txt", "mimeType": "text/plain", "kind": "file", "size": 4,
              "origin": { "kind": "mobile", "deviceId": "synthetic-phone" } },
            { "path": "/tmp/p1/app", "name": "app", "mimeType": "inode/directory", "kind": "file", "size": 0 }
          ],
          "turn": { "runId": "r1", "state": "settled" } },
        { "role": "assistant", "id": "a1", "text": "Got them." }
    ]))
}

#[gpui::test]
fn a_sent_messages_attachments_draw_the_composers_card_with_its_face_and_no_remove_button(
    cx: &mut TestAppContext,
) {
    let mut transcript = Transcript::default();
    transcript.sync(&sent_with_files("Look at these"));
    let (_, cx) = mount_host(transcript, cx);
    for (card, face, remove) in [
        (
            "composer-file-shot.svg",
            "composer-file-face-shot.svg",
            "composer-remove-shot.svg",
        ),
        (
            "composer-file-notes.txt",
            "composer-file-face-notes.txt",
            "composer-remove-notes.txt",
        ),
        (
            "composer-file-app",
            "composer-file-face-app",
            "composer-remove-app",
        ),
    ] {
        let card_at = cx
            .debug_bounds(card)
            .unwrap_or_else(|| panic!("{card} is drawn"));
        let face_at = cx
            .debug_bounds(face)
            .unwrap_or_else(|| panic!("{face} is drawn"));
        assert_eq!(
            card_at.size.height,
            px(48.),
            "{card}: the composer card's height"
        );
        assert_eq!(
            (face_at.size.width, face_at.size.height),
            (px(36.), px(36.)),
            "{face}: the composer card's face"
        );
        assert!(card_at.contains(&face_at.center()), "{card}");
        assert!(
            cx.debug_bounds(remove).is_none(),
            "{card}: a sent attachment has no remove button"
        );
    }
}

#[gpui::test]
fn a_sent_messages_files_show_before_its_text_and_its_image_opens_full_screen(
    cx: &mut TestAppContext,
) {
    let mut transcript = Transcript::default();
    transcript.sync(&sent_with_files("Look at these"));
    assert_eq!(
        transcript.unloaded_images(),
        vec![("b1".to_owned(), SHOT.len() as u64)],
        "the sent image is read; the file and folder are not"
    );
    let (host, cx) = mount_host(transcript, cx);
    let files = cx.debug_bounds("user:u1-files").expect("the files row");
    let notes = cx
        .debug_bounds("composer-file-notes.txt")
        .expect("the file chip");
    assert!(
        cx.debug_bounds("composer-file-app").is_some(),
        "the folder chip"
    );
    assert!(files.contains(&notes.center()));
    let blob = Blob {
        name: "shot.svg".into(),
        mime_type: "image/svg+xml".into(),
        size: SHOT.len() as u64,
        bytes: SHOT.as_bytes().to_vec(),
    };
    let image = decoded_image(blob, cx.update(|_, cx| cx.svg_renderer())).expect("decodes");
    host.update(cx, |host, cx| {
        host.transcript
            .set_image("b1".to_owned(), ImageLoad::Ready(image));
        cx.notify();
    });
    cx.run_until_parked();
    let thumb = cx
        .debug_bounds("composer-file-face-shot.svg")
        .expect("the image thumbnail");
    cx.simulate_click(thumb.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.photos_opened.clone()),
        vec!["shot.svg".to_owned()]
    );
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let tree = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("reader tree");
    assert_eq!(
        tree.controls()
            .iter()
            .filter(|control| control.name == "From a phone")
            .count(),
        2,
        "one origin mark for the phone file and one for the loaded image"
    );
    for selector in ["composer-file-notes.txt", "composer-file-shot.svg"] {
        let chip = cx.debug_bounds(selector).expect("phone attachment");
        let marks = tree
            .measurements()
            .iter()
            .filter(|mark| {
                mark.control.name == "From a phone"
                    && chip.contains(&point(
                        px((mark.bounds[0] + mark.bounds[2] / 2.) as f32),
                        px((mark.bounds[1] + mark.bounds[3] / 2.) as f32),
                    ))
            })
            .count();
        assert_eq!(marks, 1, "one origin mark inside {selector}");
    }
}

#[gpui::test]
fn a_files_only_message_offers_copy_with_its_folder_paths(cx: &mut TestAppContext) {
    let (seen, cx) = mount(&sent_with_files(""), cx);
    let copy = cx
        .debug_bounds("user:u1-copy")
        .expect("a message with only files offers Copy");
    cx.simulate_click(copy.center(), Modifiers::none());
    assert_eq!(
        *seen.turn_copies.borrow(),
        vec![("user:u1".to_owned(), "/tmp/p1/app".to_owned())]
    );
}

#[gpui::test]
fn a_message_with_only_an_image_and_a_file_offers_copy(cx: &mut TestAppContext) {
    let (_, cx) = mount(
        &session(json!([
            { "role": "user", "id": "u1", "text": "",
              "attachments": [
                { "blobId": "b1", "name": "shot.svg", "mimeType": "image/svg+xml", "kind": "image",
                  "size": SHOT.len() },
                { "blobId": "b2", "name": "notes.txt", "mimeType": "text/plain", "kind": "file", "size": 4 }
              ],
              "turn": { "runId": "r1", "state": "settled" } },
            { "role": "assistant", "id": "a1", "text": "Got them." }
        ])),
        cx,
    );
    assert!(
        cx.debug_bounds("bubble-user:u1").is_some(),
        "the bubble is drawn"
    );
    assert!(
        cx.debug_bounds("user:u1-copy").is_some(),
        "a message of an image and a file still offers Copy"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_clamped_message_with_a_line_just_inside_the_bubble_keeps_its_actions_below_and_within_it() {
    use gpui::TestDispatcher;
    use std::sync::Arc;

    let text = "man wtf is this?\nin the lft side shoud be:\nicons of harness and acess (justify between) terminal and context ring (no numbers...\nright side: send\nmore";
    for attachments in [
        json!([{"blobId":"b1", "name":"image.png", "mimeType":"image/png", "kind":"image", "size":64_512}]),
        json!([]),
    ] {
        let mut app = TestAppContext::build_with_text_system(
            TestDispatcher::new(0),
            None,
            Arc::new(gpui_apple::AppleTextSystem::new()),
        );
        let asked = session(json!([
            {"role":"user", "id":"u1", "text":text, "startedAt":NINE_AM_UTC, "attachments":attachments},
            {"role":"assistant", "id":"a1", "text":"Reply"}
        ]));
        let (_, cx) = mount(&asked, &mut app);
        cx.simulate_resize(size(px(896.), px(800.)));
        cx.run_until_parked();
        let bubble = cx.debug_bounds("bubble-user:u1").expect("the bubble");
        let row = cx.debug_bounds("user:u1-actions").expect("the actions row");
        assert!(
            cx.debug_bounds("user:u1-more").is_some(),
            "the message is clamped"
        );
        let case = format!("attachments {attachments}: bubble {bubble:?}, actions {row:?}");
        assert!(
            row.top() >= bubble.bottom(),
            "the actions sit below the bubble, {case}"
        );
        assert!(
            row.left() >= bubble.left(),
            "Show more starts inside the bubble, {case}"
        );
        assert!(
            row.right() <= bubble.right(),
            "the time ends inside the bubble, {case}"
        );
    }
}

#[gpui::test]
fn a_sent_image_opens_among_its_own_messages_images_and_skips_its_other_files(
    cx: &mut TestAppContext,
) {
    let size = SHOT.len();
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": "Two shots",
          "attachments": [
            { "blobId": "b1", "name": "one.svg", "mimeType": "image/svg+xml", "kind": "image", "size": size },
            { "blobId": "b2", "name": "notes.txt", "mimeType": "text/plain", "kind": "file", "size": 4 },
            { "blobId": "b3", "name": "two.svg", "mimeType": "image/svg+xml", "kind": "image", "size": size }
          ],
          "turn": { "runId": "r1", "state": "settled" } },
        { "role": "assistant", "id": "a1", "text": "Seen." },
        { "role": "user", "id": "u2", "text": "Another",
          "attachments": [
            { "blobId": "b4", "name": "three.svg", "mimeType": "image/svg+xml", "kind": "image", "size": size }
          ],
          "turn": { "runId": "r2", "state": "settled" } }
    ])));
    let svg = cx.update(|cx| cx.svg_renderer());
    for blob in ["b1", "b3", "b4"] {
        let image = decoded_image(
            Blob {
                name: "shot.svg".into(),
                mime_type: "image/svg+xml".into(),
                size: SHOT.len() as u64,
                bytes: SHOT.as_bytes().to_vec(),
            },
            svg.clone(),
        )
        .expect("the synthetic SVG decodes");
        transcript.set_image(blob.to_owned(), ImageLoad::Ready(image));
    }
    let (host, cx) = mount_host(transcript, cx);
    let two = cx
        .debug_bounds("composer-file-face-two.svg")
        .expect("the second image of the first message");
    cx.simulate_click(two.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.galleries_opened.clone()),
        vec![(vec!["one.svg".to_owned(), "two.svg".to_owned()], 1)]
    );
}

#[gpui::test]
fn a_sent_video_plays_from_its_card_and_joins_its_messages_images_in_the_preview(
    cx: &mut TestAppContext,
) {
    let size = SHOT.len();
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": "A shot and a clip",
          "attachments": [
            { "blobId": "b1", "name": "shot.svg", "mimeType": "image/svg+xml", "kind": "image", "size": size },
            { "blobId": "b2", "name": "clip.mp4", "mimeType": "video/mp4", "kind": "file", "size": 2048 },
            { "blobId": "b3", "name": "notes.txt", "mimeType": "text/plain", "kind": "file", "size": 4 }
          ],
          "turn": { "runId": "r1", "state": "settled" } }
    ])));
    let image = decoded_image(
        Blob {
            name: "shot.svg".into(),
            mime_type: "image/svg+xml".into(),
            size: SHOT.len() as u64,
            bytes: SHOT.as_bytes().to_vec(),
        },
        cx.update(|cx| cx.svg_renderer()),
    )
    .expect("the synthetic SVG decodes");
    transcript.set_image("b1".to_owned(), ImageLoad::Ready(image));
    let (host, cx) = mount_host(transcript, cx);
    let clip = cx
        .debug_bounds("composer-file-face-clip.mp4")
        .expect("the video card's face");
    cx.simulate_click(clip.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.videos_played.clone()),
        vec!["clip.mp4".to_owned()]
    );
    let notes = cx
        .debug_bounds("composer-file-face-notes.txt")
        .expect("the text file's face");
    cx.simulate_click(notes.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.videos_played.len()),
        1,
        "a text file played"
    );
    let shot = cx
        .debug_bounds("composer-file-face-shot.svg")
        .expect("the image's face");
    cx.simulate_click(shot.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.galleries_opened.clone()),
        vec![(vec!["shot.svg".to_owned(), "clip.mp4".to_owned()], 0)]
    );
}

#[gpui::test]
fn a_sent_37mb_mov_plays_from_clicking_anywhere_on_its_card_and_joins_its_messages_gallery(
    cx: &mut TestAppContext,
) {
    let size = SHOT.len();
    let mov_bytes: u64 = 37 * 1024 * 1024;
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": "Look at this recording",
          "attachments": [
            { "blobId": "b1", "name": "image1.svg", "mimeType": "image/svg+xml", "kind": "image", "size": size },
            { "path": "/synthetic/Screen Recording.mov", "name": "Screen Recording.mov", "mimeType": "video/quicktime", "kind": "file", "size": mov_bytes },
            { "blobId": "b3", "name": "image2.svg", "mimeType": "image/svg+xml", "kind": "image", "size": size }
          ],
          "turn": { "runId": "r1", "state": "settled" } }
    ])));
    let svg = cx.update(|cx| cx.svg_renderer());
    for blob in ["b1", "b3"] {
        let image = decoded_image(
            Blob {
                name: "shot.svg".into(),
                mime_type: "image/svg+xml".into(),
                size: SHOT.len() as u64,
                bytes: SHOT.as_bytes().to_vec(),
            },
            svg.clone(),
        )
        .expect("the synthetic SVG decodes");
        transcript.set_image(blob.to_owned(), ImageLoad::Ready(image));
    }
    let (host, cx) = mount_host(transcript, cx);
    let card = cx
        .debug_bounds("composer-file-Screen Recording.mov")
        .expect("the 37 MB MOV card");
    let face = cx
        .debug_bounds("composer-file-face-Screen Recording.mov")
        .expect("the 37 MB MOV face");
    let text_area = point(face.right() + px(24.), card.center().y);
    assert!(card.contains(&text_area), "click lands on card text area");
    cx.simulate_click(text_area, Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.videos_played.clone()),
        vec!["Screen Recording.mov".to_owned()],
        "clicking the card text area of a 37 MB path MOV must launch playback"
    );
    let shot = cx
        .debug_bounds("composer-file-image1.svg")
        .expect("the first image card");
    cx.simulate_click(shot.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.galleries_opened.clone()),
        vec![(
            vec![
                "image1.svg".to_owned(),
                "Screen Recording.mov".to_owned(),
                "image2.svg".to_owned(),
            ],
            0,
        )]
    );
}

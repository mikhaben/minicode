use super::*;
use gpui::{ClipboardEntry, ClipboardItem, ExternalPaths};
use minicode_app_client::rules::blobs::{Blob, encode_base64};
use minicode_connection::minicode_protocol::blobs::{BlobUploadParams, BlobsUpload};
use minicode_connection::minicode_protocol::sessions::Attachment;
use minicode_ui::draft_files::DraftFile;

const SHOT: &str = "10000000-0000-4000-8000-000000000061";

#[gpui::test]
fn resending_after_undo_omits_a_deleted_local_image_and_keeps_the_other_file(
    cx: &mut TestAppContext,
) {
    let mut journey = Journey::new(cx);
    let dir = tempfile::tempdir().expect("synthetic attachments");
    let image = dir.path().join("deleted-after-undo.png");
    let notes = dir.path().join("notes.txt");
    std::fs::write(
        &image,
        crate::settings::background_pixels::png_bytes(image::RgbaImage::new(2, 2))
            .expect("synthetic PNG"),
    )
    .expect("image");
    std::fs::write(&notes, b"notes").expect("text file");
    let text = "Keep the usable content";
    journey.type_text(text);
    paste_image_paths(&mut journey, vec![image.clone(), notes.clone()]);
    journey.click("composer-send");
    journey.held(text);
    assert_eq!(
        journey.calls("sessions.send")[0]["params"]["attachments"]
            .as_array()
            .expect("first attachments")
            .len(),
        2
    );
    journey.click("composer-undo");
    journey.restored(text);
    std::fs::remove_file(image).expect("expire the restored path");
    journey.click("composer-send");
    let sent = journey.flow.sent.clone();
    journey
        .flow
        .until("the second send leaves the window", |_, _| {
            (sent
                .frames
                .lock()
                .expect("frames")
                .iter()
                .filter(|frame| {
                    frame.contains("\"method\":\"sessions.send\"") && frame.contains(text)
                })
                .count()
                == 2)
                .then_some(())
        });
    let sends = journey.calls("sessions.send");
    let resent = &sends[1]["params"];
    assert_eq!(resent["text"], text);
    let files = resent["attachments"]
        .as_array()
        .expect("resend attachments");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"].as_str(), notes.to_str());
    assert!(journey.shows("action-notice-send-images"));
}

fn paste_image_paths(journey: &mut Journey, paths: Vec<std::path::PathBuf>) {
    journey.flow.cx.write_to_clipboard(ClipboardItem {
        entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(paths.into()))],
    });
    journey.flow.cx.simulate_keystrokes("cmd-v");
}

#[gpui::test]
fn sending_the_remaining_content_names_the_missing_image_in_a_toast(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let dir = tempfile::tempdir().expect("synthetic pasteboard files");
    let good = dir.path().join("good.png");
    let missing = dir.path().join("missing.png");
    let pasteboard = dir
        .path()
        .join("group.com.apple.coreservices.useractivityd/shared-pasteboard/items/synthetic-item");
    std::fs::create_dir_all(&pasteboard).expect("transient pasteboard directory");
    let transient = pasteboard.join("from-phone.png");
    let image = |width| {
        crate::settings::background_pixels::png_bytes(image::RgbaImage::new(width, 2))
            .expect("synthetic PNG")
    };
    let bytes = image(3);
    std::fs::write(&transient, &bytes).expect("transient image");
    std::fs::write(&missing, image(2)).expect("image that will disappear");
    std::fs::write(&good, image(5)).expect("regular image");
    let text = "Please review the available screenshot";
    journey.type_text(text);
    paste_image_paths(
        &mut journey,
        vec![missing.clone(), transient.clone(), good.clone()],
    );
    journey
        .flow
        .until("all three images have previews", |workspace, cx| {
            let files = open_view(workspace).read(cx).composer().read(cx).files();
            (files.len() == 3 && files.iter().all(|file| file.photo.is_some())).then_some(())
        });
    std::fs::remove_file(&missing).expect("expire one image");
    std::fs::remove_file(transient).expect("expire the transient source");
    journey.click("composer-send");
    journey.held(text);
    let calls = journey.calls("sessions.send");
    assert_eq!(calls.len(), 1);
    let attachments = calls[0]["params"]["attachments"]
        .as_array()
        .expect("attachments");
    assert_eq!(attachments.len(), 2);
    assert_eq!(attachments[0]["name"], "from-phone.png");
    assert!(attachments[0]["blobId"].is_string());
    assert_eq!(attachments[1]["path"].as_str(), good.to_str());
    let uploads = journey.calls("blobs.upload");
    assert_eq!(uploads.len(), 1);
    assert_eq!(uploads[0]["params"]["data"], encode_base64(&bytes));
    assert!(
        std::fs::read_dir(pasteboard)
            .expect("pasteboard directory")
            .next()
            .is_none()
    );
    assert!(journey.shows("action-notice-send-images"));
    journey.press("action-send-images");
    let details = journey
        .flow
        .cx
        .read(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
        .expect("copied diagnostic");
    assert!(details.contains("missing.png"));
    assert!(details.contains(missing.to_str().expect("synthetic path")));
    assert!(!details.contains("from-phone.png"));
    journey.click("composer-undo");
    journey.restored(text);
    let input = journey.composer();
    input.read_with(journey.flow.cx, |composer, _| {
        let files = composer.files();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].name, "from-phone.png");
        assert_eq!(files[0].photo.as_ref().expect("retained preview").width, 3.);
        assert_eq!(files[1].name, "good.png");
        assert_eq!(files[1].photo.as_ref().expect("retained preview").width, 5.);
    });
}

#[gpui::test]
fn sending_only_an_unavailable_image_keeps_the_draft_without_a_blank_prompt(
    cx: &mut TestAppContext,
) {
    let mut journey = Journey::new(cx);
    let dir = tempfile::tempdir().expect("synthetic pasteboard files");
    let path = dir.path().join(
        "group.com.apple.coreservices.useractivityd/shared-pasteboard/items/synthetic-item/unavailable.png",
    );
    journey.type_text("");
    paste_image_paths(&mut journey, vec![path]);
    journey.click("composer-send");
    journey
        .flow
        .until("the unavailable image is reported", |workspace, cx| {
            (workspace
                .cards
                .action_keys(cx)
                .iter()
                .any(|key| key == "send-images"))
            .then_some(())
        });
    assert!(journey.calls("sessions.send").is_empty());
    assert!(journey.calls("sessions.queue").is_empty());
    let input = journey.composer();
    input.read_with(journey.flow.cx, |composer, _| {
        assert_eq!(composer.files()[0].name, "unavailable.png");
        assert!(!composer.locked());
    });
    assert!(journey.shows("action-notice-send-images"));
    let text = "Send the text without the missing image";
    journey.type_text(text);
    journey.transport.next(
        "sessions.send",
        transport::Outcome::Refuse { uncertain: false },
        false,
    );
    journey.click("composer-send");
    journey.flow.until_sent_as("sessions.send", text);
    journey.restored(text);
    let calls = journey.calls("sessions.send");
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0]["params"]["attachments"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    input.read_with(journey.flow.cx, |composer, _| {
        assert_eq!(composer.files()[0].name, "unavailable.png");
        assert!(!composer.locked());
    });
}

#[gpui::test]
fn sending_with_an_empty_pasted_image_omits_it_and_keeps_the_other_file(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let dir = tempfile::tempdir().expect("synthetic pasteboard files");
    let pasteboard = dir
        .path()
        .join("group.com.apple.coreservices.useractivityd/shared-pasteboard/items/synthetic-item");
    std::fs::create_dir_all(&pasteboard).expect("synthetic pasteboard item");
    let empty = pasteboard.join("empty.png");
    let text_file = dir.path().join("empty.txt");
    std::fs::write(&empty, []).expect("empty clipboard image");
    std::fs::write(&text_file, []).expect("empty text file");
    let text = "Send the text file without the empty image";
    journey.type_text(text);
    paste_image_paths(&mut journey, vec![empty, text_file.clone()]);
    journey.click("composer-send");
    journey.held(text);
    assert!(journey.calls("blobs.upload").is_empty());
    let calls = journey.calls("sessions.send");
    let files = calls[0]["params"]["attachments"]
        .as_array()
        .expect("attachments");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"].as_str(), text_file.to_str());
    assert!(journey.shows("action-notice-send-images"));
}

fn pasted_shot(journey: &mut Journey) -> DraftFile {
    let bytes = crate::settings::background_pixels::png_bytes(image::RgbaImage::new(2, 2))
        .expect("synthetic PNG");
    journey.flow.call::<BlobsUpload>(BlobUploadParams {
        id: SHOT.into(),
        offset: 0,
        size: bytes.len() as u64,
        name: "shot.png".into(),
        mime_type: "image/png".into(),
        data: encode_base64(&bytes),
        app: None,
    });
    let attachment: Attachment = serde_json::from_value(serde_json::json!({
        "blobId": SHOT, "name": "shot.png", "mimeType": "image/png",
        "kind": "image", "size": bytes.len(), "origin": {"kind": "desktop"}
    }))
    .expect("a pasted image");
    let photo = journey.flow.cx.read(|cx| {
        minicode_ui::photos::decoded_image(
            Blob {
                name: "shot.png".into(),
                mime_type: "image/png".into(),
                size: bytes.len() as u64,
                bytes,
            },
            cx.svg_renderer(),
        )
        .expect("decoded synthetic image")
    });
    let mut file = DraftFile::from_attachment(attachment);
    file.photo = Some(photo);
    file
}

#[gpui::test]
fn undoing_a_new_chats_first_send_brings_its_pasted_image_back_with_a_preview(
    cx: &mut TestAppContext,
) {
    let mut journey = Journey::new(cx);
    journey
        .flow
        .workspace
        .update_in(journey.flow.cx, |workspace, window, cx| {
            workspace.new_session(None, window, cx)
        });
    let draft = journey
        .flow
        .workspace
        .read_with(journey.flow.cx, |workspace, _| {
            workspace.new_session_draft().cloned()
        })
        .expect("draft");
    journey.flow.until("the new chat is ready", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    let shot = pasted_shot(&mut journey);
    let input = draft.read_with(journey.flow.cx, |draft, _| draft.composer().clone());
    input.update(journey.flow.cx, |input, cx| {
        input.add(vec![shot], cx);
        input.type_and_send("Look at this", false, cx);
    });
    journey
        .flow
        .until_sent_as("sessions.create", "Look at this");
    journey
        .flow
        .until("the created session opens", |workspace, _| {
            (workspace.new_session_draft().is_none() && workspace.open.is_some()).then_some(())
        });
    journey.held("Look at this");
    journey.click("composer-undo");
    journey.flow.until(
        "Undo brings the image back with its preview",
        |workspace, cx| {
            let draft = workspace.new_session_draft()?;
            let composer = draft.read(cx).composer().read(cx);
            let files = composer.files();
            (files.len() == 1
                && files[0]
                    .backend_attachment()
                    .and_then(|file| file.blob_id.as_deref())
                    == Some(SHOT)
                && files[0].photo.is_some())
            .then_some(())
        },
    );
}

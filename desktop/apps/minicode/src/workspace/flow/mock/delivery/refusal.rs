use super::*;
use minicode_app_client::rules::blobs::{Blob, encode_base64};
use minicode_connection::minicode_protocol::blobs::{BlobUploadParams, BlobsUpload};
use minicode_connection::minicode_protocol::sessions::Attachment;
use minicode_ui::draft_files::DraftFile;
use transport::Outcome;

#[gpui::test]
fn a_definitive_refusal_restores_machine_attachments_and_the_image_preview(
    cx: &mut TestAppContext,
) {
    let mut journey = Journey::new(cx);
    let bytes = crate::settings::background_pixels::png_bytes(image::RgbaImage::new(2, 2))
        .expect("synthetic PNG");
    let id = "10000000-0000-4000-8000-000000000032";
    journey.flow.call::<BlobsUpload>(BlobUploadParams {
        id: id.into(),
        offset: 0,
        size: bytes.len() as u64,
        name: "refused.png".into(),
        mime_type: "image/png".into(),
        data: encode_base64(&bytes),
        app: None,
    });
    let attachments: Vec<Attachment> = serde_json::from_value(serde_json::json!([
        {
            "blobId": id, "name": "refused.png", "mimeType": "image/png",
            "kind": "image", "size": bytes.len(), "origin": {"kind": "desktop"}
        },
        {
            "path": "/srv/only-on-that-machine/refused.txt", "name": "refused.txt",
            "mimeType": "text/plain", "kind": "file", "size": 17,
            "origin": {"kind": "desktop"}
        }
    ]))
    .expect("machine attachment references");
    let photo = journey.flow.cx.read(|cx| {
        minicode_ui::photos::decoded_image(
            Blob {
                name: "refused.png".into(),
                mime_type: "image/png".into(),
                size: bytes.len() as u64,
                bytes,
            },
            cx.svg_renderer(),
        )
        .expect("decoded synthetic image")
    });
    let mut files: Vec<_> = attachments
        .iter()
        .cloned()
        .map(DraftFile::from_attachment)
        .collect();
    files[0].photo = Some(photo);
    let composer = journey.composer();
    composer.update(journey.flow.cx, |input, cx| input.add(files, cx));
    journey
        .transport
        .next("sessions.send", Outcome::Refuse { uncertain: false }, false);
    let raw = "  A refused message with files\n ";
    journey.type_text(raw);
    journey.click("composer-send");
    journey.flow.until(
        "the machine's refusal appears in the notification stack",
        |workspace, cx| {
            workspace
                .cards
                .action_keys(cx)
                .iter()
                .any(|key| key == "send-refused-session-6")
                .then_some(())
        },
    );
    assert!(journey.shows("action-notice-send-refused-session-6"));
    assert!(!journey.shows("session-notice"));
    journey.press("action-send-refused-session-6");
    let details = journey
        .flow
        .cx
        .read(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
        .expect("copied diagnostic");
    for field in [
        "conflict",
        "journey_refusal",
        "The session cannot take this turn.",
    ] {
        assert!(details.contains(field), "{details}");
    }
    journey.restored(raw);
    composer.read_with(journey.flow.cx, |input, _| {
        assert_eq!(
            input.files().len(),
            2,
            "refusal must restore both machine references"
        );
        for (file, expected) in input.files().iter().zip(&attachments) {
            assert_eq!(file.backend_attachment(), Some(expected));
            assert!(
                file.local_path().is_none(),
                "a remote file must never become a local read"
            );
        }
        assert!(
            input.files()[0].photo.is_some(),
            "the restored image keeps its thumbnail"
        );
    });
    journey.click("composer-send");
    journey.held(raw);
    let calls = journey.calls("sessions.send");
    assert_eq!(calls.len(), 2);
    let expected = serde_json::to_value(&attachments).expect("attachments JSON");
    for call in calls {
        assert_eq!(call["params"]["attachments"], expected);
    }
    assert_eq!(
        journey.calls("blobs.upload").len(),
        1,
        "resending uses the existing blob"
    );
}

#[gpui::test]
fn a_refused_image_upload_uses_the_action_toast_and_keeps_the_message_draft(
    cx: &mut TestAppContext,
) {
    let mut journey = Journey::new(cx);
    let bytes = crate::settings::background_pixels::png_bytes(image::RgbaImage::new(2, 2))
        .expect("synthetic PNG");
    let input = journey.composer();
    input.update(journey.flow.cx, |composer, cx| {
        let size = bytes.len() as u64;
        let file = DraftFile::new(
            minicode_ui::draft_files::Bytes::Held(Arc::new(bytes)),
            "upload.png",
            Some("image/png"),
            size,
        );
        composer.add(vec![file], cx);
    });
    journey
        .transport
        .next("blobs.upload", Outcome::Refuse { uncertain: false }, false);
    let text = "Keep the failed upload in the draft";
    journey.type_text(text);
    journey.click("composer-send");
    journey.flow.until_sent_as("blobs.upload", "upload.png");
    journey.flow.until("the upload failure completes", |_, cx| {
        (!input.read(cx).locked()).then_some(())
    });
    assert!(journey.shows("action-notice-send-files"));
    journey.press("action-send-files");
    let details = journey
        .flow
        .cx
        .read(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
        .expect("copied diagnostic");
    for field in [
        "upload.png",
        "conflict",
        "journey_refusal",
        "The session cannot take this turn.",
    ] {
        assert!(details.contains(field), "{details}");
    }
    assert!(journey.calls("sessions.send").is_empty());
    journey.restored(text);
    input.read_with(journey.flow.cx, |composer, _| {
        assert_eq!(composer.files()[0].name, "upload.png");
        assert!(composer.file_notice().is_none());
    });
}

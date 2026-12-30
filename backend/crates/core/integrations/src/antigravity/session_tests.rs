use super::*;
use minicode_harness::api::AttachmentKind;

fn image(dir: &std::path::Path, name: &str, mime: &str) -> TurnAttachment {
    let path = dir.join(name);
    std::fs::write(&path, b"abc").expect("image");
    TurnAttachment {
        name: name.into(),
        mime_type: mime.into(),
        kind: AttachmentKind::Image,
        path,
    }
}

#[test]
fn only_vision_images_are_inlined_with_their_canonical_type() {
    let dir = tempfile::tempdir().expect("tempdir");
    let jpg =
        attachment_block(&image(dir.path(), "a.jpg", " Image/JPG "), true, None).expect("jpg");
    assert_eq!(
        jpg,
        json!({"type": "image", "mimeType": "image/jpeg", "data": "YWJj"})
    );
    let heic = image(dir.path(), "b.heic", "image/heic");
    assert_eq!(
        attachment_block(&heic, true, None).expect("heic"),
        text(&path_text(&heic, FolderMime::Normalized))
    );
}

#[test]
fn an_attachment_without_a_path_is_refused_by_name() {
    let missing = TurnAttachment {
        name: "a.png".into(),
        mime_type: "image/png".into(),
        kind: AttachmentKind::Image,
        path: std::path::PathBuf::new(),
    };
    let error = attachment_block(&missing, true, None).expect_err("no local path");
    assert!(error.to_string().contains("a.png"), "{error}");
}

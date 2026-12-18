use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use minicode_harness::shared::attachments::{self, FolderMime};
use serde_json::{Value, json};

use minicode_harness::api::{HarnessError, TurnAttachment};

pub(crate) fn content_blocks(
    text: &str,
    attachments: &[TurnAttachment],
) -> Result<Vec<Value>, HarnessError> {
    let text = attachments::prompt_text(text, attachments);
    let mut blocks = Vec::with_capacity(attachments.len() + 1);
    if !text.is_empty() {
        blocks.push(text_block(text));
    }
    for attachment in attachments {
        blocks.push(attachment_block(attachment)?);
    }
    Ok(blocks)
}

fn text_block(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

fn attachment_block(attachment: &TurnAttachment) -> Result<Value, HarnessError> {
    attachments::local_path(attachment, false)?;
    if let Some((mime, bytes)) = attachments::inline_image(attachment)? {
        return Ok(json!({
            "type": "image",
            "source": {"type": "base64", "media_type": mime, "data": STANDARD.encode(bytes)},
        }));
    }
    Ok(text_block(&attachments::path_text(
        attachment,
        FolderMime::Exact,
    )))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use minicode_harness::api::AttachmentKind;
    use minicode_harness::shared::attachments::FOLDER_MIME;

    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

    fn attachment(name: &str, mime: &str, kind: AttachmentKind, path: PathBuf) -> TurnAttachment {
        TurnAttachment {
            name: name.into(),
            mime_type: mime.into(),
            kind,
            path,
        }
    }

    fn blocks_of(text: &str, attachments: Vec<TurnAttachment>) -> Result<Vec<Value>, HarnessError> {
        content_blocks(text, &attachments)
    }

    fn png(len: usize) -> Vec<u8> {
        let mut bytes = PNG.to_vec();
        bytes.resize(len, 7);
        bytes
    }

    fn path_text(path: &Path) -> Value {
        text_block(&format!(
            "Attached file (read from disk): {}",
            Value::String(path.display().to_string())
        ))
    }

    #[test]
    fn a_small_png_becomes_an_image_block_with_the_same_bytes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("shot.png");
        let bytes = png(1024);
        std::fs::write(&path, &bytes).expect("write png");
        let blocks = blocks_of(
            "  what is this?\n",
            vec![attachment(
                "shot.png",
                "image/png",
                AttachmentKind::Image,
                path,
            )],
        )
        .expect("blocks");
        assert_eq!(
            blocks,
            [
                text_block("what is this?"),
                json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": STANDARD.encode(&bytes)}}),
            ]
        );
    }

    #[test]
    fn a_png_over_the_cap_becomes_path_text() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("huge.png");
        std::fs::write(&path, png(21 * 1024 * 1024)).expect("write png");
        let blocks = blocks_of(
            "",
            vec![attachment(
                "huge.png",
                "image/png",
                AttachmentKind::Image,
                path.clone(),
            )],
        )
        .expect("blocks");
        assert_eq!(
            blocks,
            [
                text_block(attachments::ATTACHMENT_ONLY_PROMPT),
                path_text(&path)
            ]
        );
    }

    #[test]
    fn a_fifo_image_without_a_writer_refuses_admission() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("pipe.png");
        crate::test_helpers::make_fifo(&path);
        assert_eq!(std::fs::metadata(&path).expect("metadata").len(), 0);
        let error = blocks_of(
            "look",
            vec![attachment(
                "pipe.png",
                "image/png",
                AttachmentKind::Image,
                path.clone(),
            )],
        )
        .expect_err("non-regular image must refuse admission");
        assert!(error.to_string().contains("unreadable"), "{error}");
    }

    #[test]
    fn types_folders_and_unreadable_images() {
        let dir = tempfile::tempdir().expect("tempdir");
        let jpg = dir.path().join("a.jpg");
        std::fs::write(&jpg, b"jpeg bytes").expect("write jpg");
        let svg = dir.path().join("b.svg");
        std::fs::write(&svg, b"<svg/>").expect("write svg");
        let blocks = blocks_of(
            "see",
            vec![
                attachment("a.jpg", "image/jpg", AttachmentKind::Image, jpg),
                attachment("b.svg", "image/svg+xml", AttachmentKind::Image, svg.clone()),
                attachment(
                    "src",
                    FOLDER_MIME,
                    AttachmentKind::Folder,
                    dir.path().join("src"),
                ),
            ],
        )
        .expect("blocks");
        assert_eq!(blocks[1]["source"]["media_type"], "image/jpeg");
        assert_eq!(blocks[2], path_text(&svg));
        assert_eq!(
            blocks[3],
            text_block(&format!(
                "Attached folder (list or read the files inside from this path): {}",
                Value::String(dir.path().join("src").display().to_string())
            ))
        );
        let missing = blocks_of(
            "see",
            vec![attachment(
                "gone.png",
                "image/png",
                AttachmentKind::Image,
                dir.path().join("gone.png"),
            )],
        )
        .expect_err("an unreadable image refuses the turn");
        assert!(
            missing
                .to_string()
                .starts_with("attachment gone.png is unreadable: "),
            "{missing}"
        );
    }
}

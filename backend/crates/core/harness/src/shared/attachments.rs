use super::files::{ReadError, read_bounded};
use crate::api::{AttachmentKind, HarnessError, TurnAttachment};
use serde_json::Value;
use std::path::Path;

pub const ATTACHMENT_ONLY_PROMPT: &str = "The user attached these files without saying anything. Use the conversation above to work out what they want done with them, then do that. If the conversation gives you nothing to go on, ask.";
pub const MAX_INLINE_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
pub const FOLDER_MIME: &str = "inode/directory";

#[derive(Clone, Copy)]
pub enum FolderMime {
    Ignore,
    Exact,
    Normalized,
}

pub fn vision_mime(mime: &str) -> Option<&'static str> {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        _ => None,
    }
}

pub fn prompt_text<'a>(text: &'a str, attachments: &[TurnAttachment]) -> &'a str {
    let trimmed = text.trim();
    if trimmed.is_empty() && !attachments.is_empty() {
        ATTACHMENT_ONLY_PROMPT
    } else {
        trimmed
    }
}

pub fn is_folder(attachment: &TurnAttachment, mime: FolderMime) -> bool {
    attachment.kind == AttachmentKind::Folder
        || match mime {
            FolderMime::Ignore => false,
            FolderMime::Exact => attachment.mime_type == FOLDER_MIME,
            FolderMime::Normalized => attachment
                .mime_type
                .trim()
                .eq_ignore_ascii_case(FOLDER_MIME),
        }
}

pub fn path_text(attachment: &TurnAttachment, mime: FolderMime) -> String {
    let path = Value::String(attachment.path.to_string_lossy().into_owned());
    if is_folder(attachment, mime) {
        format!("Attached folder (list or read the files inside from this path): {path}")
    } else {
        format!("Attached file (read from disk): {path}")
    }
}

pub fn local_path(
    attachment: &TurnAttachment,
    json_quotes: bool,
) -> Result<std::borrow::Cow<'_, str>, HarnessError> {
    let path = attachment.path.to_string_lossy();
    if !path.trim().is_empty() {
        return Ok(path);
    }
    let name = &attachment.name;
    let quoted = if json_quotes {
        Value::String(name.to_owned()).to_string()
    } else {
        format!("{name:?}")
    };
    Err(HarnessError::Failed {
        message: format!(
            "Cannot attach {quoted}: no local file path is available. Attach the file again."
        ),
    })
}

pub fn inline_image(
    attachment: &TurnAttachment,
) -> Result<Option<(&'static str, Vec<u8>)>, HarnessError> {
    if attachment.kind != AttachmentKind::Image {
        return Ok(None);
    }
    let Some(mime) = vision_mime(&attachment.mime_type) else {
        return Ok(None);
    };
    let bytes = read_inline(&attachment.path).map_err(|error| error.harness(&attachment.name))?;
    Ok(bytes.map(|bytes| (mime, bytes)))
}

pub fn read_inline(path: &Path) -> Result<Option<Vec<u8>>, ReadError> {
    match read_bounded(path, "inline_image_bytes", MAX_INLINE_IMAGE_BYTES) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(ReadError::LimitExceeded(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

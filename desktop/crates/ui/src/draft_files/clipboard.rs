use std::collections::HashSet;
use std::fmt::Display;
use std::future::Future;

use gpui::ClipboardItem;
use minicode_app_client::rules::attachments::{MAX_ATTACHMENT_BYTES, attachment_size_error};
use minicode_app_client::rules::blobs::{Blob, read_blob};
use minicode_app_client::rules::file_bytes::read_file_bytes;
use minicode_protocol::blobs::{BlobReadParams, BlobReadResult};
use minicode_protocol::sessions::Attachment;
use minicode_protocol::workspace::{FileBytes, ReadBytesParams, ReadPurpose};
use serde::{Deserialize, Serialize};

use super::{Bytes, DraftFile, FOLDER_MIME};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmbeddedFile {
    name: String,
    mime_type: String,
    bytes: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    text: String,
    minicode_files: Vec<EmbeddedFile>,
}

pub fn copied_message(text: String, files: Vec<Blob>) -> Result<ClipboardItem, String> {
    if text.trim().is_empty() && files.is_empty() {
        return Err("No copyable text is available.".into());
    }
    if files.is_empty() {
        return Ok(ClipboardItem::new_string(text));
    }
    #[cfg(target_os = "macos")]
    if text.trim().is_empty()
        && files.len() == 1
        && let Some(format) = gpui::ImageFormat::from_mime_type(&files[0].mime_type)
    {
        return Ok(crate::photos::encoded_image_clipboard(
            format,
            files.into_iter().next().expect("one image").bytes,
        ));
    }
    let fallback = if text.trim().is_empty() {
        files
            .iter()
            .map(|file| file.name.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        text.clone()
    };
    Ok(ClipboardItem::new_string_with_json_metadata(
        fallback,
        Message {
            text,
            minicode_files: files
                .into_iter()
                .map(|file| EmbeddedFile {
                    name: file.name,
                    mime_type: file.mime_type,
                    bytes: file.bytes,
                })
                .collect(),
        },
    ))
}

pub fn with_folder_paths(text: &str, attachments: &[Attachment]) -> String {
    let lines: HashSet<&str> = text.split('\n').collect();
    let extra: Vec<&str> = attachments
        .iter()
        .filter(|attachment| attachment.mime_type == FOLDER_MIME)
        .filter_map(|attachment| attachment.path.as_deref().map(str::trim))
        .filter(|path| !path.is_empty() && !lines.contains(path))
        .collect();
    if extra.is_empty() {
        return text.to_owned();
    }
    let suffix = extra.join("\n");
    match text {
        "" => suffix,
        text if text.ends_with('\n') => format!("{text}{suffix}"),
        text => format!("{text}\n{suffix}"),
    }
}

pub async fn copy_message<BlobPage, BlobError, Chunk, ChunkError>(
    text: String,
    files: Vec<Attachment>,
    mut read_blob_page: impl FnMut(BlobReadParams) -> BlobPage,
    mut read_file_chunk: impl FnMut(ReadBytesParams) -> Chunk,
) -> Result<ClipboardItem, String>
where
    BlobPage: Future<Output = Result<BlobReadResult, BlobError>>,
    BlobError: Display,
    Chunk: Future<Output = Result<FileBytes, ChunkError>>,
    ChunkError: Display,
{
    let mut embedded = Vec::new();
    for file in files
        .into_iter()
        .filter(|file| file.mime_type != FOLDER_MIME)
    {
        let name = file.name.clone();
        let read = async {
            if let Some(error) = attachment_size_error([(name.as_str(), file.size)]) {
                return Err(error);
            }
            let bytes = if let Some(id) = &file.blob_id {
                read_blob(id, Some(file.size), MAX_ATTACHMENT_BYTES, |params| {
                    Some(read_blob_page(params))
                })
                .await
                .expect("a copied blob request")?
                .bytes
            } else {
                let path = file
                    .path
                    .as_deref()
                    .ok_or("File content is no longer available.")?;
                read_file_bytes(path, ReadPurpose::Attach, None, |params| {
                    Some(read_file_chunk(params))
                })
                .await
                .expect("a copied file request")?
            };
            if let Some(error) = attachment_size_error([(name.as_str(), bytes.len() as u64)]) {
                return Err(error);
            }
            Ok(Blob {
                name: file.name,
                mime_type: file.mime_type,
                size: bytes.len() as u64,
                bytes,
            })
        }
        .await
        .map_err(|error: String| format!("Could not copy {name}: {error}"))?;
        embedded.push(read);
    }
    copied_message(text, embedded)
}

pub fn pasted_message(item: &ClipboardItem) -> Option<(String, Vec<DraftFile>)> {
    let message: Message = serde_json::from_str(item.metadata()?).ok()?;
    if message.minicode_files.is_empty() {
        return None;
    }
    let files = message
        .minicode_files
        .into_iter()
        .map(|file| {
            let size = file.bytes.len() as u64;
            DraftFile::new(
                Bytes::Held(std::sync::Arc::new(file.bytes)),
                &file.name,
                Some(&file.mime_type),
                size,
            )
        })
        .collect();
    Some((message.text, files))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_metadata_never_reads_paths_or_duplicates_its_images() {
        let file = Blob {
            name: "photo.png".into(),
            mime_type: "image/png".into(),
            size: 2,
            bytes: vec![1, 2],
        };
        let item = copied_message("Read this".into(), vec![file]).expect("copied image");
        assert_eq!(item.entries().len(), 1);
        let (text, files) = pasted_message(&item).expect("private payload");
        assert_eq!(text, "Read this");
        assert_eq!(files.len(), 1);
        assert_eq!(&**files[0].read().expect("held image"), &[1, 2]);
        assert!(files[0].local_path().is_none());
        let forged = ClipboardItem::new_string_with_json_metadata(
            "prose".into(),
            serde_json::json!({
                "text":"prose", "minicodeFiles":[{"name":"secret", "mimeType":"text/plain", "path":"/never-read-owner-data"}]
            }),
        );
        assert!(pasted_message(&forged).is_none());
        assert_eq!(forged.text().as_deref(), Some("prose"));
        assert!(copied_message(String::new(), Vec::new()).is_err());
    }

    fn folder(path: &str) -> Attachment {
        serde_json::from_value(serde_json::json!({
            "path": path, "name": "app", "mimeType": FOLDER_MIME, "kind": "file", "size": 0
        }))
        .expect("a folder attachment")
    }

    #[test]
    fn copied_text_names_each_folder_it_does_not_already_list() {
        assert_eq!(with_folder_paths("", &[folder("/w/app")]), "/w/app");
        assert_eq!(with_folder_paths("See", &[folder("/w/app")]), "See\n/w/app");
        assert_eq!(
            with_folder_paths("See\n", &[folder("/w/app")]),
            "See\n/w/app"
        );
        assert_eq!(with_folder_paths("/w/app", &[folder("/w/app")]), "/w/app");
    }

    fn file(name: &str, mime: &str) -> Blob {
        Blob {
            name: name.into(),
            mime_type: mime.into(),
            size: 2,
            bytes: vec![1, 2],
        }
    }

    #[test]
    fn attachment_only_metadata_keeps_fallback_names_out_of_the_draft() {
        for files in [
            vec![file("kept.txt", "text/plain")],
            vec![
                file("photo.png", "image/png"),
                file("kept.txt", "text/plain"),
            ],
        ] {
            let names: Vec<_> = files.iter().map(|file| file.name.clone()).collect();
            let item = copied_message(String::new(), files).expect("attachment-only copy");
            assert_eq!(item.text(), Some(names.join("\n")));
            let (text, files) = pasted_message(&item).expect("embedded files");
            assert_eq!(text, "");
            assert_eq!(files.len(), names.len());
            for (file, name) in files.iter().zip(names) {
                assert_eq!(file.name, name);
                assert_eq!(&**file.read().expect("held bytes"), &[1, 2]);
                assert!(file.local_path().is_none());
            }
        }
    }

    #[test]
    fn a_single_image_without_text_uses_the_platforms_supported_payload() {
        let item = copied_message(String::new(), vec![file("photo.png", "image/png")])
            .expect("image-only copy");
        assert_eq!(item.entries().len(), 1);
        if cfg!(target_os = "macos") {
            let [gpui::ClipboardEntry::Image(image)] = item.entries() else {
                panic!("macOS must receive exactly one image, not a mixed item");
            };
            assert_eq!(image.format, gpui::ImageFormat::Png);
            assert_eq!(image.bytes, [1, 2]);
            assert!(item.metadata().is_none());
            let files = super::super::pasted(&item);
            assert_eq!(files.len(), 1);
            assert_eq!(&**files[0].read().expect("pasted image"), &[1, 2]);
        } else {
            assert_eq!(item.text().as_deref(), Some("photo.png"));
            let (text, files) = pasted_message(&item).expect("embedded image");
            assert_eq!(text, "");
            assert_eq!(files[0].name, "photo.png");
            assert_eq!(&**files[0].read().expect("held image"), &[1, 2]);
        }
    }
}

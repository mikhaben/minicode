use minicode_kernel::LogCause;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;

use super::command::{FOLDER_MIME, attachment_list};
use super::core::SessionCoreHandle;
use super::decide::attached_paths;
use super::errors::SessionError;
use super::store::SessionStore;
use minicode_harness::api::{GeneratedMediaSink, SavedImage};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{LimitExceeded, SessionId};
use minicode_protocol::AppId;
use minicode_protocol::sessions::Attachment;
use minicode_runtime::blobs::{BlobId, BlobLimit, BlobOwner, BlobStore, NewBlob, decode_base64};
use rusqlite::Transaction;

const GENERATED_IMAGE: BlobLimit = BlobLimit {
    name: "generated_image_bytes",
    max: 25 * 1024 * 1024,
};

const GENERATED_IMAGE_DATA_BYTES: u64 = GENERATED_IMAGE.max * 4 / 3 + 4;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
const JPEG_SIGNATURE: [u8; 3] = [0xff, 0xd8, 0xff];

const PNG_MIME: &str = "image/png";
const JPEG_MIME: &str = "image/jpeg";
const WEBP_MIME: &str = "image/webp";

const SAFE_NAME_CHARS: usize = 80;

#[derive(Clone, Default)]
pub(crate) struct UploadPaths(Option<Arc<dyn BlobStore>>);

impl UploadPaths {
    pub(crate) fn new(blobs: Arc<dyn BlobStore>) -> UploadPaths {
        UploadPaths(Some(blobs))
    }

    pub(crate) fn path(&self, blob_id: &str) -> Option<PathBuf> {
        let blobs = self.0.as_ref()?;
        let id = BlobId::parse(blob_id).ok()?;
        Some(blobs.path(&id))
    }
}

impl fmt::Debug for UploadPaths {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() {
            "UploadPaths(store)"
        } else {
            "UploadPaths(none)"
        })
    }
}

pub(crate) async fn check_local_files(files: &[Attachment]) -> Result<(), SessionError> {
    let local: Vec<(String, String, bool)> = files
        .iter()
        .filter_map(|file| {
            let path = file.path.clone()?;
            Some((file.name.clone(), path, file.mime_type == FOLDER_MIME))
        })
        .collect();
    if local.is_empty() {
        return Ok(());
    }
    tokio::task::spawn_blocking(move || {
        local
            .into_iter()
            .try_for_each(|(name, path, folder)| check_local(name, path, folder))
    })
    .await
    .map_err(|error| {
        SessionError::Wire(BackendError::new(
            ErrorCode::Internal,
            format!("the attachment check failed: {error}"),
        ))
    })?
}

fn check_local(name: String, path: String, folder: bool) -> Result<(), SessionError> {
    let meta = match std::fs::metadata(&path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(SessionError::PathNotFound(path));
        }
        Err(error) => {
            return Err(SessionError::UnusablePath {
                path,
                message: error.to_string(),
            });
        }
    };
    let (fits, expected) = if folder {
        (meta.is_dir(), "directory")
    } else {
        (meta.is_file(), "file")
    };
    if fits {
        Ok(())
    } else {
        Err(SessionError::AttachmentKind {
            name,
            path,
            expected,
        })
    }
}

pub struct AnswerFiles {
    names: Vec<String>,
    paths: String,
    uploads: Vec<BlobId>,
    blobs: Arc<dyn BlobStore>,
}

impl AnswerFiles {
    pub async fn check(
        files: &[Attachment],
        blobs: Arc<dyn BlobStore>,
    ) -> Result<AnswerFiles, BackendError> {
        attachment_list(files)?;
        check_local_files(files).await?;
        let paths = attached_paths(&UploadPaths::new(Arc::clone(&blobs)), files)?;
        let uploads = files
            .iter()
            .filter_map(|file| file.blob_id.as_deref())
            .map(|blob| {
                BlobId::parse(blob).map_err(|_| SessionError::AttachmentNotFound(blob.into()))
            })
            .collect::<Result<_, _>>()?;
        Ok(AnswerFiles {
            names: files.iter().map(|file| file.name.clone()).collect(),
            paths,
            uploads,
            blobs,
        })
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn paths(&self) -> &str {
        &self.paths
    }

    pub fn keep_for(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        app: AppId,
    ) -> Result<(), BackendError> {
        let owner = BlobOwner::Session(SessionId(session.to_owned()));
        self.blobs.bind(tx, &self.uploads, &owner, Some(app))
    }
}

pub struct SessionMedia {
    core: SessionCoreHandle,
    blobs: Arc<dyn BlobStore>,
}

impl SessionMedia {
    pub fn new(core: SessionCoreHandle, blobs: Arc<dyn BlobStore>) -> SessionMedia {
        SessionMedia { core, blobs }
    }

    pub async fn save_generated_image(
        &self,
        session: &SessionId,
        data: &str,
        name: &str,
    ) -> Result<SavedImage, BackendError> {
        let app = self.session_app(session).await?;
        let length = data.len() as u64;
        if length > GENERATED_IMAGE_DATA_BYTES {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "generated_image_data_bytes",
                    limit: GENERATED_IMAGE_DATA_BYTES,
                    actual: length,
                },
                "The generated image's data is too long.",
            ));
        }
        let encoded: String = data
            .chars()
            .filter(|c| !matches!(c, '\t' | '\n' | '\r' | '\x0b' | '\x0c' | ' '))
            .collect();
        let bytes = decode_base64(&encoded, &GENERATED_IMAGE)?;
        self.save_verified_bytes(app, session, bytes, name).await
    }

    pub async fn save_generated_image_bytes(
        &self,
        session: &SessionId,
        bytes: Vec<u8>,
        name: &str,
    ) -> Result<SavedImage, BackendError> {
        let app = self.session_app(session).await?;
        let size = bytes.len() as u64;
        if size > GENERATED_IMAGE.max {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: GENERATED_IMAGE.name,
                    limit: GENERATED_IMAGE.max,
                    actual: size,
                },
                "The generated image is too large.",
            ));
        }
        self.save_verified_bytes(app, session, bytes, name).await
    }

    async fn session_app(&self, session: &SessionId) -> Result<AppId, BackendError> {
        if self.core.is_retiring(session) {
            return Err(SessionError::Retiring(session.0.clone()).into());
        }
        let id = session.0.clone();
        let app =
            SessionStore::read(self.core.store(), move |conn| SessionStore::app(conn, &id)).await?;
        app.ok_or_else(|| SessionError::SessionNotFound(session.0.clone()).into())
    }

    async fn save_verified_bytes(
        &self,
        app: AppId,
        session: &SessionId,
        bytes: Vec<u8>,
        name: &str,
    ) -> Result<SavedImage, BackendError> {
        let Some((mime_type, ext)) = sniff_image(&bytes) else {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "the generated image data is not a PNG, JPEG, or WebP image",
            ));
        };
        let new = NewBlob {
            id: BlobId::new(),
            name: image_blob_name(name, ext),
            mime_type: mime_type.to_owned(),
            size: bytes.len() as u64,
            limit: GENERATED_IMAGE,
            app: Some(app),
        };
        let owner = BlobOwner::Session(session.clone());
        let meta = self.blobs.put(new, Bytes::from(bytes), Some(owner)).await?;
        Ok(SavedImage {
            blob_id: meta.id.to_string(),
            mime_type,
            size: meta.size,
        })
    }

    async fn unbind(&self, session: &SessionId, blob_ids: &[String]) -> Result<(), BackendError> {
        let ids: Vec<BlobId> = blob_ids
            .iter()
            .filter_map(|id| BlobId::parse(id).ok())
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        let owner = BlobOwner::Session(session.clone());
        let blobs = Arc::clone(&self.blobs);
        let orphans = SessionStore::write(self.core.store(), move |tx| {
            blobs
                .unbind(tx, &owner, Some(&ids))
                .map_err(SessionError::Wire)
        })
        .await?;
        self.blobs.collect(orphans).await;
        Ok(())
    }
}

#[async_trait]
impl GeneratedMediaSink for SessionMedia {
    async fn save_image(
        &self,
        session_id: &SessionId,
        data: &str,
        name: &str,
    ) -> Result<SavedImage, String> {
        self.save_generated_image(session_id, data, name)
            .await
            .map_err(|error| error.message)
    }

    async fn save_image_bytes(
        &self,
        session_id: &SessionId,
        bytes: Vec<u8>,
        name: &str,
    ) -> Result<SavedImage, String> {
        self.save_generated_image_bytes(session_id, bytes, name)
            .await
            .map_err(|error| error.message)
    }

    async fn discard(&self, session_id: &SessionId, blob_ids: &[String]) {
        if let Err(error) = self.unbind(session_id, blob_ids).await {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "sessions.media.discard",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id.0,
                "cannot drop discarded images: {error}"
            );
        }
    }
}

impl fmt::Debug for SessionMedia {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionMedia")
    }
}

fn sniff_image(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(&PNG_SIGNATURE) {
        Some((PNG_MIME, "png"))
    } else if bytes.starts_with(&JPEG_SIGNATURE) {
        Some((JPEG_MIME, "jpg"))
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some((WEBP_MIME, "webp"))
    } else {
        None
    }
}

fn image_blob_name(name: &str, ext: &str) -> String {
    let safe = safe_name(name);
    let base = match safe.rsplit_once('.') {
        Some((stem, suffix))
            if matches!(
                suffix.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif"
            ) =>
        {
            stem.trim_end_matches('.').trim_end_matches('-')
        }
        _ => safe.as_str(),
    };
    let base = if base.is_empty() { "attachment" } else { base };
    format!("{base}.{ext}")
}

fn safe_name(name: &str) -> String {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let replaced: String = leaf
        .encode_utf16()
        .map(|unit| match char::from_u32(u32::from(unit)) {
            Some(c) if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') => c,
            _ => '-',
        })
        .collect();
    let kept: String = replaced
        .trim_matches('.')
        .trim_matches('-')
        .chars()
        .take(SAFE_NAME_CHARS)
        .collect();
    if kept.is_empty() {
        "attachment".to_owned()
    } else {
        kept
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_names_keep_only_a_safe_leaf() {
        assert_eq!(safe_name("../../private image"), "private-image");
        assert_eq!(safe_name("C:\\pics\\shot 1.png"), "shot-1.png");
        assert_eq!(safe_name("..-a-.."), "a");
        assert_eq!(safe_name("-.a"), ".a");
        assert_eq!(safe_name("a😀b"), "a--b");
        assert_eq!(safe_name("...."), "attachment");
        assert_eq!(safe_name("dir/"), "attachment");
        assert_eq!(safe_name(&"x".repeat(100)), "x".repeat(80));
    }

    #[test]
    fn image_sniffing_recognizes_png_jpeg_and_webp_only() {
        assert_eq!(sniff_image(&PNG_SIGNATURE), Some((PNG_MIME, "png")));
        assert_eq!(
            sniff_image(&[0xff, 0xd8, 0xff, 0xe0]),
            Some((JPEG_MIME, "jpg"))
        );
        assert_eq!(
            sniff_image(b"RIFF\x12\x00\x00\x00WEBPVP8 "),
            Some((WEBP_MIME, "webp"))
        );
        assert_eq!(sniff_image(b"GIF89a"), None);
        assert_eq!(sniff_image(b"RIFF\x12\x00\x00\x00WAVE"), None);
        assert_eq!(sniff_image(b"plain text"), None);
    }

    #[test]
    fn image_blob_names_replace_mismatched_image_extensions() {
        assert_eq!(
            image_blob_name("../../private image", "png"),
            "private-image.png"
        );
        assert_eq!(image_blob_name("chart.png", "jpg"), "chart.jpg");
        assert_eq!(image_blob_name("photo.JPEG", "webp"), "photo.webp");
        assert_eq!(
            image_blob_name("red_circle_123.jpg", "jpg"),
            "red_circle_123.jpg"
        );
        assert_eq!(image_blob_name("notes.v1", "png"), "notes.v1.png");
    }
}

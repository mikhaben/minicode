use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use futures::{FutureExt, future::Shared};

use gpui::{App, AppContext, AsyncApp, ExternalPaths, Image, ImageFormat, Task, Window};
use minicode_app_client::rules::attachments::{
    Attachable, AttachmentCategory, MAX_ATTACHMENT_BYTES, attachment_category,
    attachment_limit_warning, attachment_mime, attachment_size_error, fallback_attachment_name,
    is_skipped_attachment_name, kind_from_mime, merge_attachments,
};
use minicode_app_client::rules::blobs::{Blob, encode_base64, upload_acknowledged, upload_chunks};
use minicode_app_client::rules::file_preview::is_video_path;
use minicode_protocol::blobs::{BlobUploadParams, BlobUploadResult};
use minicode_protocol::sessions::{Attachment, AttachmentKind};

use crate::photos::{Decoded, decoded_image};
use crate::viewer::{Gallery, Play, ViewerItem};

pub mod clipboard;

pub const UPLOAD_FAILED: &str = "The files didn’t upload";
pub const FOLDER_MIME: &str = "inode/directory";

type FileRead = Shared<Task<Result<Arc<Vec<u8>>, String>>>;

#[derive(Clone, Debug)]
pub enum Bytes {
    Path(PathBuf),
    Held(Arc<Vec<u8>>),
    Backend(Attachment),
    Deferred {
        path: String,
        read: FileRead,
    },
    PastedImage {
        path: PathBuf,
        read: Shared<Task<Result<Arc<Vec<u8>>, PrepareError>>>,
    },
}

#[derive(Clone, Debug)]
pub struct DraftFile {
    pub id: String,
    pub bytes: Bytes,
    pub name: String,
    pub mime_type: String,
    pub kind: AttachmentKind,
    pub size: u64,
    pub photo: Option<Decoded>,
}

pub type PlayFile = Rc<dyn Fn(&DraftFile, &mut Window, &mut App)>;

pub fn gallery(files: &[DraftFile], id: &str, play: Option<&PlayFile>) -> Option<Gallery> {
    let shown: Vec<(&str, ViewerItem)> = files
        .iter()
        .filter_map(|file| {
            let item = match (&file.photo, play) {
                (Some(image), _) => ViewerItem::image(image.clone(), file.name.clone())
                    .with_attachment(file.backend_attachment().cloned()),
                (None, Some(play)) if file.opens_as_video() => {
                    let (play, played) = (play.clone(), file.clone());
                    let play = Play::new(move |window, cx| play(&played, window, cx));
                    ViewerItem::video(play, file.name.clone())
                }
                (None, _) => return None,
            };
            Some((file.id.as_str(), item))
        })
        .collect();
    let start = shown.iter().position(|(item, _)| *item == id)?;
    Gallery::new(shown.into_iter().map(|(_, item)| item).collect(), start)
}

pub fn attachment_key(file: &Attachment) -> Option<String> {
    file.blob_id
        .as_ref()
        .map(|id| format!("blob:{id}"))
        .or_else(|| file.path.as_ref().map(|path| format!("path:{path}")))
}

impl Attachable for DraftFile {
    fn id(&self) -> &str {
        &self.id
    }

    fn path(&self) -> Option<&str> {
        match &self.bytes {
            Bytes::Path(path) | Bytes::PastedImage { path, .. } => path.to_str(),
            Bytes::Held(_) => None,
            Bytes::Backend(_) => None,
            Bytes::Deferred { path, .. } => Some(path),
        }
    }
}

impl DraftFile {
    pub fn from_attachment(attachment: Attachment) -> DraftFile {
        DraftFile {
            id: uuid::Uuid::new_v4().to_string(),
            name: attachment.name.clone(),
            mime_type: attachment.mime_type.clone(),
            kind: attachment.kind,
            size: attachment.size,
            bytes: Bytes::Backend(attachment),
            photo: None,
        }
    }

    pub fn backend_attachment(&self) -> Option<&Attachment> {
        match &self.bytes {
            Bytes::Backend(attachment) => Some(attachment),
            _ => None,
        }
    }

    pub fn new(bytes: Bytes, name: &str, reported: Option<&str>, size: u64) -> DraftFile {
        let mime_type = attachment_mime(name, reported);
        let name = match name.trim() {
            "" => fallback_attachment_name(&mime_type).to_owned(),
            name => name.to_owned(),
        };
        DraftFile {
            id: uuid::Uuid::new_v4().to_string(),
            bytes,
            kind: kind_from_mime(&mime_type),
            mime_type,
            name,
            size,
            photo: None,
        }
    }

    pub fn from_path(path: &Path) -> Option<DraftFile> {
        let meta = std::fs::metadata(path).ok().filter(|meta| meta.is_file())?;
        let name = path.file_name()?.to_string_lossy();
        Some(DraftFile::new(
            Bytes::Path(path.to_owned()),
            &name,
            None,
            meta.len(),
        ))
    }

    pub fn from_entry(path: &Path) -> Option<DraftFile> {
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_dir() {
            return DraftFile::from_path(path);
        }
        let name = path.file_name()?.to_string_lossy();
        Some(DraftFile::new(
            Bytes::Path(path.to_owned()),
            &name,
            Some(FOLDER_MIME),
            meta.len(),
        ))
    }

    pub fn from_image(image: &Image) -> DraftFile {
        DraftFile::from_encoded_image(image.format, image.bytes.clone())
    }

    pub fn from_encoded_image(format: ImageFormat, bytes: Vec<u8>) -> DraftFile {
        let size = bytes.len() as u64;
        DraftFile::new(
            Bytes::Held(Arc::new(bytes)),
            "",
            Some(format.mime_type()),
            size,
        )
    }

    pub fn is_folder(&self) -> bool {
        self.mime_type == FOLDER_MIME
    }

    pub fn local_path(&self) -> Option<&Path> {
        match &self.bytes {
            Bytes::Path(path) => Some(path),
            Bytes::Held(_) => None,
            Bytes::Backend(_) => None,
            Bytes::Deferred { .. } | Bytes::PastedImage { .. } => None,
        }
    }

    pub fn read(&self) -> Result<Arc<Vec<u8>>, String> {
        match &self.bytes {
            Bytes::Held(bytes) => Ok(bytes.clone()),
            Bytes::Backend(_) => Err(format!("{} is stored on the session’s machine", self.name)),
            Bytes::Deferred { read, .. } => read
                .peek()
                .cloned()
                .unwrap_or_else(|| Err(format!("{} is still being read", self.name))),
            Bytes::PastedImage { read, .. } => read
                .peek()
                .cloned()
                .map(|result| result.map_err(PrepareError::into_message))
                .unwrap_or_else(|| Err(format!("{} is still being read", self.name))),
            Bytes::Path(path) => std::fs::read(path)
                .map(Arc::new)
                .map_err(|error| format!("{} could not be read: {error}", self.name)),
        }
    }

    pub fn is_path_backed(&self) -> bool {
        match &self.bytes {
            Bytes::Path(_) => true,
            Bytes::Backend(attachment) => attachment.blob_id.is_none() && attachment.path.is_some(),
            Bytes::Held(_) | Bytes::Deferred { .. } | Bytes::PastedImage { .. } => false,
        }
    }

    pub fn opens_as_video(&self) -> bool {
        if self.is_folder() {
            return false;
        }
        let video = attachment_category(&self.name, &self.mime_type) == AttachmentCategory::Video
            || is_video_path(&self.name);
        if !video {
            return false;
        }
        self.is_path_backed() || self.size <= MAX_ATTACHMENT_BYTES
    }

    pub fn is_reading(&self) -> bool {
        match &self.bytes {
            Bytes::Deferred { read, .. } => read.peek().is_none(),
            Bytes::PastedImage { read, .. } => read.peek().is_none(),
            _ => false,
        }
    }

    pub async fn ready_bytes(&self) -> Result<Arc<Vec<u8>>, String> {
        match &self.bytes {
            Bytes::Deferred { read, .. } => read.clone().await,
            Bytes::PastedImage { read, .. } => {
                read.clone().await.map_err(PrepareError::into_message)
            }
            _ => self.read(),
        }
    }

    pub fn by_path(&self) -> Option<Attachment> {
        let path = self.local_path()?.to_str()?.to_owned();
        Some(Attachment {
            blob_id: None,
            path: Some(path),
            name: self.name.clone(),
            mime_type: self.mime_type.clone(),
            kind: self.kind,
            size: self.size,
            origin: None,
        })
    }
}

pub fn decode_photo(file: &DraftFile, cx: &App) -> Option<Task<Option<Decoded>>> {
    if file.kind != AttachmentKind::Image || file.size > MAX_ATTACHMENT_BYTES {
        return None;
    }
    let (file, svg) = (file.clone(), cx.svg_renderer());
    Some(cx.background_spawn(async move {
        let bytes = file.ready_bytes().await.ok()?;
        decoded_image(
            Blob {
                name: file.name,
                mime_type: file.mime_type,
                size: bytes.len() as u64,
                bytes: bytes.to_vec(),
            },
            svg,
        )
        .ok()
    }))
}

pub fn pasted(item: &gpui::ClipboardItem) -> Vec<DraftFile> {
    if let Some((_, files)) = clipboard::pasted_message(item) {
        return files;
    }
    item.entries()
        .iter()
        .flat_map(|entry| match entry {
            gpui::ClipboardEntry::Image(image) => vec![DraftFile::from_image(image)],
            gpui::ClipboardEntry::ExternalPaths(paths) => from_paths(paths.paths()),
            gpui::ClipboardEntry::String(_) => Vec::new(),
        })
        .collect()
}

pub fn from_paths(paths: &[PathBuf]) -> Vec<DraftFile> {
    paths
        .iter()
        .filter_map(|path| DraftFile::from_path(path))
        .collect()
}

pub fn dropped(paths: &ExternalPaths) -> Vec<DraftFile> {
    from_paths(paths.paths())
}

pub fn add(
    existing: &[DraftFile],
    incoming: Vec<DraftFile>,
    local: bool,
) -> (Vec<DraftFile>, Option<String>) {
    let kept: Vec<DraftFile> = incoming
        .into_iter()
        .filter(|file| !is_skipped_attachment_name(&file.name))
        .collect();
    if let Some(oversized) = attachment_size_error(
        kept.iter()
            .filter(|file| uploads_bytes(file, local))
            .map(|file| (file.name.as_str(), file.size)),
    ) {
        return (existing.to_vec(), Some(oversized));
    }
    let files = merge_attachments(existing, &kept);
    let warning = attachment_limit_warning(existing, &kept, &files);
    (files, warning)
}

pub fn refused(incoming: &[DraftFile], local: bool) -> Option<&DraftFile> {
    incoming
        .iter()
        .filter(|file| !is_skipped_attachment_name(&file.name) && uploads_bytes(file, local))
        .find(|file| file.size > MAX_ATTACHMENT_BYTES)
}

fn uploads_bytes(file: &DraftFile, local: bool) -> bool {
    !file.is_folder()
        && file.backend_attachment().is_none()
        && !(local && file.local_path().is_some())
}

pub async fn prepare<E: std::fmt::Display + 'static>(
    file: DraftFile,
    local: bool,
    cx: &mut AsyncApp,
    send: impl Fn(BlobUploadParams, &mut App) -> Task<Result<BlobUploadResult, E>>,
) -> Result<Attachment, String> {
    prepare_with_read_error(file, local, cx, send)
        .await
        .map_err(PrepareError::into_message)
}

#[derive(Clone, Debug)]
pub enum PrepareError<E = Infallible> {
    Read(String),
    Other(String),
    Upload(E),
}

impl<E: std::fmt::Display> PrepareError<E> {
    fn into_message(self) -> String {
        match self {
            Self::Read(message) | Self::Other(message) => message,
            Self::Upload(error) => error.to_string(),
        }
    }
}

impl PrepareError {
    fn before_upload<E>(self) -> PrepareError<E> {
        match self {
            Self::Read(message) => PrepareError::Read(message),
            Self::Other(message) => PrepareError::Other(message),
            Self::Upload(impossible) => match impossible {},
        }
    }
}

pub fn snapshot_pasted_image(file: &mut DraftFile, path: PathBuf, cx: &App) {
    let source = path.clone();
    let name = file.name.clone();
    let read = cx
        .background_spawn(async move { read_pasted_image(&source, &name) })
        .shared();
    file.bytes = Bytes::PastedImage { path, read };
}

fn read_pasted_image(path: &Path, name: &str) -> Result<Arc<Vec<u8>>, PrepareError> {
    use std::io::Read as _;

    let io = |error| PrepareError::Read(format!("{name} could not be read: {error}"));
    let metadata = std::fs::metadata(path).map_err(io)?;
    if !metadata.is_file() {
        return Err(PrepareError::Read(format!("{name} is no longer a file")));
    }
    let mut source = std::fs::File::open(path).map_err(io)?;
    let size = source.metadata().map_err(io)?.len();
    if size == 0 {
        return Err(PrepareError::Read(format!("{name} is an empty image")));
    }
    if let Some(error) = attachment_size_error([(name, size)]) {
        return Err(PrepareError::Other(error));
    }
    let mut bytes = vec![0; size as usize];
    source.read_exact(&mut bytes).map_err(io)?;
    if source.read(&mut [0]).map_err(io)? != 0 {
        let current_size = source.metadata().map_err(io)?.len();
        return Err(match attachment_size_error([(name, current_size)]) {
            Some(error) => PrepareError::Other(error),
            None => PrepareError::Read(format!("{name} changed while it was being read")),
        });
    }
    Ok(Arc::new(bytes))
}

pub async fn prepare_with_read_error<E: std::fmt::Display + 'static>(
    file: DraftFile,
    local: bool,
    cx: &mut AsyncApp,
    send: impl Fn(BlobUploadParams, &mut App) -> Task<Result<BlobUploadResult, E>>,
) -> Result<Attachment, PrepareError<E>> {
    if let Some(attachment) = file.backend_attachment() {
        return Ok(attachment.clone());
    }
    if local && let Some(attachment) = file.by_path() {
        return Ok(attachment);
    }
    if let Some(error) = attachment_size_error([(file.name.as_str(), file.size)]) {
        return Err(PrepareError::Other(error));
    }
    let bytes = match &file.bytes {
        Bytes::PastedImage { read, .. } => {
            read.clone().await.map_err(PrepareError::before_upload)?
        }
        _ => {
            let read = file.clone();
            cx.background_spawn(async move { read.ready_bytes().await })
                .await
                .map_err(PrepareError::Read)?
        }
    };
    let size = bytes.len();
    if size == 0 && file.kind == AttachmentKind::Image {
        return Err(PrepareError::Read(format!(
            "{} is an empty image",
            file.name
        )));
    }
    if let Some(error) = attachment_size_error([(file.name.as_str(), size as u64)]) {
        return Err(PrepareError::Other(error));
    }
    let id = uuid::Uuid::new_v4().to_string();
    for piece in upload_chunks(size) {
        let params = BlobUploadParams {
            id: id.clone(),
            offset: piece.start as u64,
            size: size as u64,
            name: file.name.clone(),
            mime_type: file.mime_type.clone(),
            data: encode_base64(&bytes[piece.clone()]),
            app: None,
        };
        let saved = cx
            .update(|cx| send(params, cx))
            .await
            .map_err(PrepareError::Upload)?;
        if !upload_acknowledged(&piece, size, saved.offset, saved.complete) {
            return Err(PrepareError::Other(format!(
                "Blob {id} upload returned an invalid offset {}",
                saved.offset
            )));
        }
    }
    Ok(Attachment {
        blob_id: Some(id),
        path: None,
        name: file.name,
        mime_type: file.mime_type,
        kind: file.kind,
        size: size as u64,
        origin: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    async fn a_pasted_image_that_grew_after_listing_hits_the_upload_limit(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().join("growing.png");
        let source = std::fs::File::create(&path).expect("a synthetic image");
        let mut file = DraftFile::from_path(&path).expect("the original file entry");
        let size = MAX_ATTACHMENT_BYTES + 1;
        source.set_len(size).expect("grow the image after listing");
        cx.update(|cx| snapshot_pasted_image(&mut file, path, cx));
        let result = prepare_with_read_error::<String>(file, true, &mut cx.to_async(), |_, _| {
            panic!("an oversized image never starts uploading")
        })
        .await;
        assert!(
            matches!(result, Err(PrepareError::Other(message)) if message.contains(&format!("asked for {size} (growing.png)")))
        );
    }

    fn held(name: &str, size: usize) -> DraftFile {
        DraftFile::new(
            Bytes::Held(Arc::new(vec![0; size])),
            name,
            None,
            size as u64,
        )
    }

    #[gpui::test]
    async fn a_restored_backend_file_keeps_its_origin_without_reading_or_uploading_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let mut cx = cx.to_async();
        for source in [
            serde_json::json!({"blobId":"synthetic-blob"}),
            serde_json::json!({"path":"/not-a-local-file/queued.png"}),
        ] {
            let mut value = serde_json::json!({
                "name":"queued.png", "mimeType":"image/png", "kind":"image", "size":35688973,
                "origin":{"kind":"mobile","deviceId":"synthetic-phone"}
            });
            value
                .as_object_mut()
                .expect("attachment")
                .extend(source.as_object().expect("file reference").clone());
            let attachment: Attachment = serde_json::from_value(value).expect("backend attachment");
            let file = DraftFile::from_attachment(attachment.clone());
            assert!(file.local_path().is_none());
            assert!(file.read().is_err());
            let sent = prepare::<String>(file, false, &mut cx, |_, _| {
                panic!("backend files never upload again")
            })
            .await
            .expect("ready backend file");
            assert_eq!(sent, attachment);
        }
    }

    #[test]
    fn only_videos_within_the_attachment_cap_join_a_gallery_and_only_with_a_player() {
        let named = |name: &str, size: u64| {
            let mut file = held(name, 8);
            file.id = name.to_owned();
            file.size = size;
            file
        };
        let files = [
            named("one.mp4", 8),
            named("notes.pdf", 8),
            named("long.mov", MAX_ATTACHMENT_BYTES + 1),
            named("two.webm", 8),
        ];
        let play: PlayFile = Rc::new(|_, _, _| {});
        let shown = gallery(&files, "two.webm", Some(&play)).expect("a video gallery");
        let names: Vec<_> = shown
            .items()
            .iter()
            .map(|item| item.name.as_str())
            .collect();
        assert_eq!(names, ["one.mp4", "two.webm"]);
        assert_eq!(shown.start(), 1);
        assert!(gallery(&files, "one.mp4", None).is_none());
    }

    #[test]
    fn path_backed_videos_over_the_upload_limit_open_and_join_galleries_while_blobs_take_precedence()
     {
        let size = 37 * 1024 * 1024;
        let local_draft = DraftFile::new(
            Bytes::Path(PathBuf::from("/tmp/Screen Recording.mov")),
            "Screen Recording.mov",
            Some("video/quicktime"),
            size,
        );
        assert!(
            local_draft.opens_as_video(),
            "local path draft MOV over 20 MiB must open as video"
        );

        let sent_path_mov = DraftFile::from_attachment(Attachment {
            blob_id: None,
            path: Some("/Users/demo/Screen Recording.mov".into()),
            name: "Screen Recording.mov".into(),
            mime_type: "video/quicktime".into(),
            kind: AttachmentKind::File,
            size,
            origin: None,
        });
        assert!(
            sent_path_mov.opens_as_video(),
            "sent path MOV over 20 MiB must open as video"
        );

        let draft_m4v = DraftFile::new(
            Bytes::Path(PathBuf::from("/tmp/demo.m4v")),
            "demo.m4v",
            None,
            size,
        );
        assert!(draft_m4v.opens_as_video());
        assert_eq!(draft_m4v.mime_type, "application/octet-stream");

        let sent_m4v = DraftFile::from_attachment(Attachment {
            blob_id: None,
            path: Some("/Users/demo/demo.m4v".into()),
            name: "demo.m4v".into(),
            mime_type: "application/octet-stream".into(),
            kind: AttachmentKind::File,
            size,
            origin: None,
        });
        assert!(
            sent_m4v.opens_as_video(),
            "supported .m4v path video must open as video"
        );

        let blob_and_path_over_limit = DraftFile::from_attachment(Attachment {
            blob_id: Some("blob-1".into()),
            path: Some("/Users/demo/spoof.mov".into()),
            name: "spoof.mov".into(),
            mime_type: "video/quicktime".into(),
            kind: AttachmentKind::File,
            size,
            origin: None,
        });
        assert!(
            !blob_and_path_over_limit.opens_as_video(),
            "blob_id takes precedence over path so oversized blob attachment does not treat path as backing"
        );

        let play: PlayFile = Rc::new(|_, _, _| {});
        let files = [sent_path_mov.clone(), blob_and_path_over_limit];
        let shown = gallery(&files, &sent_path_mov.id, Some(&play))
            .expect("path MOV over 20 MiB joins gallery");
        assert_eq!(shown.items().len(), 1);
        assert_eq!(shown.items()[0].name, "Screen Recording.mov");
    }

    #[test]
    fn a_nameless_pasted_photo_is_named_by_its_type() {
        let photo = DraftFile::new(Bytes::Held(Arc::new(Vec::new())), "", Some("image/png"), 0);
        assert_eq!(photo.name, "image.png");
        assert_eq!(photo.kind, AttachmentKind::Image);
    }

    #[test]
    fn clutter_is_skipped_and_an_oversized_batch_keeps_the_draft() {
        let first = held("a.txt", 1);
        let (files, warning) = add(
            std::slice::from_ref(&first),
            vec![held(".DS_Store", 1), held("b.txt", 2)],
            false,
        );
        assert_eq!(
            files
                .iter()
                .map(|file| file.name.as_str())
                .collect::<Vec<_>>(),
            ["a.txt", "b.txt"]
        );
        assert_eq!(warning, None);
        let mut huge = held("huge.bin", 0);
        huge.size = 20 * 1024 * 1024 + 1;
        for local in [false, true] {
            let (files, warning) = add(std::slice::from_ref(&first), vec![huge.clone()], local);
            assert_eq!(files.len(), 1);
            assert!(warning.is_some_and(|warning| warning.contains("huge.bin")));
            assert_eq!(
                refused(std::slice::from_ref(&huge), local).map(|file| file.name.as_str()),
                Some("huge.bin")
            );
        }
        assert!(refused(&[first, held("b.txt", 2)], false).is_none());
    }

    #[test]
    fn a_folder_attaches_by_its_path_and_never_counts_against_the_size_limit() {
        let temp = tempfile::tempdir().expect("a temp dir");
        let dir = temp.path().join("src");
        std::fs::create_dir(&dir).expect("a temp folder");
        let mut folder = DraftFile::from_entry(&dir).expect("a folder entry");
        assert!(DraftFile::from_path(&dir).is_none(), "files only");
        assert!(folder.is_folder());
        folder.size = 20 * 1024 * 1024 + 1;
        assert!(refused(std::slice::from_ref(&folder), false).is_none());
        let (files, warning) = add(&[], vec![folder], true);
        assert_eq!(warning, None);
        let sent = files[0].by_path().expect("a path attachment");
        assert_eq!(sent.mime_type, FOLDER_MIME);
        assert_eq!(sent.path.as_deref(), dir.to_str());
    }
}

use super::media::Decode;
use super::*;
use crate::artifacts::on_each_step;
use crate::transcript::{Transcript, sent_photo_key};
use minicode_connection::minicode_protocol::files::{
    FilesList, FilesListParams, FilesRevisionParams, FilesRevisionTopic, SessionFile,
};
use minicode_ui::photos::FileRef;
use minicode_ui::viewer::ViewerItem;

pub(super) struct FilesFeed {
    listed: Vec<SessionFile>,
    latest: u64,
    _follow: Task<()>,
}

impl FilesFeed {
    pub(super) fn follow(machine: &Machine, cx: &mut Context<SessionView>) -> Self {
        Self {
            listed: Vec::new(),
            latest: 0,
            _follow: on_each_step::<FilesRevisionTopic, _>(
                machine,
                FilesRevisionParams {},
                cx,
                SessionView::list_files,
            ),
        }
    }
}

pub(crate) fn image_key(file: &SessionFile) -> Option<String> {
    match (&file.image, &file.attachment) {
        (Some(image), _) => FileRef::of_image(image).photo_blob().map(str::to_owned),
        (None, Some(attachment)) => sent_photo_key(attachment),
        (None, None) => None,
    }
}

const OWN_KEY: &str = "files:";

fn own_key(key: &str) -> String {
    format!("{OWN_KEY}{key}")
}

pub(crate) fn file_image<'a>(
    transcript: &'a Transcript,
    file: &SessionFile,
) -> Option<&'a ImageLoad> {
    let key = image_key(file)?;
    let shared = transcript.image(&key);
    if matches!(shared, Some(ImageLoad::Ready(_))) {
        return shared;
    }
    transcript.image(&own_key(&key)).or(shared)
}

fn same(file: &SessionFile, session_id: &str, block_id: &str, index: u32) -> bool {
    file.session_id == session_id && file.block_id == block_id && file.index == index
}

impl SessionView {
    pub fn artifacts(&self) -> &[ArtifactSummary] {
        &self.artifacts
    }

    pub(super) fn list_artifacts(&mut self, cx: &mut Context<Self>) {
        self.artifacts_latest += 1;
        let request = self.artifacts_latest;
        let listed = self.machine.request::<ArtifactsList>(
            ArtifactsListParams {
                session_id: self.key.session_id.clone(),
                app: None,
            },
            cx,
        );
        cx.spawn(async move |view, cx| {
            if let Ok(listed) = listed.await {
                let _ = view.update(cx, |view, cx| {
                    if request == view.artifacts_latest && view.artifacts != listed.artifacts {
                        view.artifacts = listed.artifacts;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub fn files(&self) -> &[SessionFile] {
        &self.files.listed
    }

    fn list_files(&mut self, cx: &mut Context<Self>) {
        self.files.latest += 1;
        let request = self.files.latest;
        let listed = self.machine.request::<FilesList>(
            FilesListParams {
                session_id: self.key.session_id.clone(),
                app: None,
            },
            cx,
        );
        cx.spawn(async move |view, cx| {
            if let Ok(listed) = listed.await {
                let _ = view.update(cx, |view, cx| {
                    if request == view.files.latest {
                        view.set_files(listed.files, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn set_files(&mut self, files: Vec<SessionFile>, cx: &mut Context<Self>) {
        if self.files.listed == files {
            return;
        }
        self.files.listed = files;
        self.load_file_images(cx);
        cx.notify();
    }

    fn load_file_images(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<(String, SessionFile)> = self
            .files
            .listed
            .iter()
            .filter(|file| file_image(&self.transcript, file).is_none())
            .filter_map(|file| Some((image_key(file)?, file.clone())))
            .collect();
        for (key, file) in wanted {
            if file_image(&self.transcript, &file).is_some() {
                continue;
            }
            let size = match (file.image, file.attachment) {
                (Some(image), _) => image.size,
                (None, Some(attachment)) if attachment.blob_id.is_some() => attachment.size,
                (None, Some(attachment)) => {
                    self.load_path_image(attachment, cx);
                    continue;
                }
                (None, None) => continue,
            };
            self.load_blob_image(
                own_key(&key),
                key,
                Some(size),
                Decode::ThumbnailWithSource,
                cx,
            );
        }
    }

    fn file_gallery(&self, session_id: &str, block_id: &str, index: u32) -> Option<Gallery> {
        let mut start = None;
        let mut items = Vec::new();
        for file in &self.files.listed {
            let Some(ImageLoad::Ready(decoded)) = file_image(&self.transcript, file) else {
                continue;
            };
            if same(file, session_id, block_id, index) {
                start = Some(items.len());
            }
            items.push(match (&file.image, &file.attachment) {
                (Some(image), _) => {
                    ViewerItem::image(decoded.clone(), FileRef::of_image(image).alt)
                }
                (None, attachment) => {
                    let name = attachment
                        .as_ref()
                        .map_or_else(String::new, |sent| sent.name.clone());
                    ViewerItem::image(decoded.clone(), name).with_attachment(attachment.clone())
                }
            });
        }
        Gallery::new(items.into(), start?)
    }

    pub(crate) fn open_file(
        &mut self,
        (session_id, block_id, index): (&str, &str, u32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(gallery) = self.file_gallery(session_id, block_id, index) {
            self.open_viewer(gallery, window, cx);
        }
    }

    pub(crate) fn play_attachment(&self, attachment: &Attachment, cx: &mut Context<Self>) {
        self.play_file(&DraftFile::from_attachment(attachment.clone()), cx);
    }
}

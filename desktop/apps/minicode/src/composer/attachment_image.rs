use super::*;
use gpui::AsyncApp;
use minicode_app_client::rules::{
    attachments::{MAX_ATTACHMENT_BYTES, attachment_size_error},
    blobs::{Blob, read_blob},
    file_bytes::read_file_bytes,
};
use minicode_connection::minicode_protocol::{
    blobs::BlobsRead,
    sessions::AttachmentKind,
    workspace::{FilesReadBytes, ReadPurpose},
};
use minicode_ui::{
    draft_files::{PlayFile, attachment_key},
    photos::decoded_image,
};

use crate::video;

pub(crate) fn release_draft_file(file: DraftFile, cx: &mut App) {
    if let Some(photo) = file.photo {
        photo.release_from_atlas(cx);
    }
}

pub(crate) fn release_draft_files(files: impl IntoIterator<Item = DraftFile>, cx: &mut App) {
    for file in files {
        release_draft_file(file, cx);
    }
}

pub(crate) fn release_draft(draft: Draft, cx: &mut App) {
    release_draft_files(draft.files, cx);
}

impl Composer {
    pub fn show_photo(&mut self, gallery: Gallery, window: &mut Window, cx: &mut Context<Self>) {
        self.viewer_leave = None;
        if let Some(previous) = self.viewing.take() {
            previous.release_from_atlas(cx);
        }
        self.viewing = Some(Viewing::new(gallery, cx.background_executor().now()));
        self.viewer_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewing) = &mut self.viewing else {
            return;
        };
        if viewing.phase == Phase::Leaving {
            return;
        }
        viewing.phase = Phase::Leaving;
        viewing.since = cx.background_executor().now();
        window.focus(&self.field.focus_handle(cx), cx);
        let leave = modal::transition(VIEWER_MOTION, cx);
        self.viewer_leave = Some(cx.spawn(async move |composer, cx| {
            cx.background_executor().timer(leave).await;
            let _ = composer.update(cx, |composer, cx| {
                if let Some(viewing) = composer.viewing.take() {
                    viewing.release_from_atlas(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn remove_file(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut removed = Vec::new();
        let mut index = 0;
        while index < self.files.len() {
            if self.files[index].id == id {
                removed.push(self.files.remove(index));
            } else {
                index += 1;
            }
        }
        release_draft_files(removed, cx);
        self.file_notice = None;
        cx.notify();
    }

    pub(super) fn replace_files(&mut self, next: Vec<DraftFile>, cx: &mut App) {
        let previous = std::mem::replace(&mut self.files, next);
        release_draft_files(previous, cx);
    }

    pub(super) fn release_media(&mut self, cx: &mut App) {
        self.viewer_leave = None;
        if let Some(viewing) = self.viewing.take() {
            viewing.release_from_atlas(cx);
        }
        release_draft_files(std::mem::take(&mut self.files), cx);
        for (_, photo) in self.sent_photos.drain() {
            photo.release_from_atlas(cx);
        }
        for draft in self.delivery.drain_drafts() {
            release_draft(draft, cx);
        }
    }
}

pub(crate) async fn read_attachment_image(
    machine: Machine,
    file: Attachment,
    cx: &AsyncApp,
) -> Result<Decoded, String> {
    let blob = read_attachment_blob(machine, file, cx).await?;
    let svg = cx.update(|cx| cx.svg_renderer());
    cx.background_spawn(async move { decoded_image(blob, svg) })
        .await
}

pub(crate) async fn read_attachment_blob(
    machine: Machine,
    file: Attachment,
    cx: &AsyncApp,
) -> Result<Blob, String> {
    if let Some(error) = attachment_size_error([(file.name.as_str(), file.size)]) {
        return Err(error);
    }
    Ok(if let Some(id) = &file.blob_id {
        read_blob(id, Some(file.size), MAX_ATTACHMENT_BYTES, |params| {
            Some(cx.update(|cx| machine.request::<BlobsRead>(params, cx)))
        })
        .await
        .expect("a blob page request")?
    } else {
        let path = file
            .path
            .as_deref()
            .ok_or_else(|| format!("{} has no blob or path to read", file.name))?;
        let bytes = read_file_bytes(path, ReadPurpose::Attach, None, |params| {
            Some(cx.update(|cx| machine.request::<FilesReadBytes>(params, cx)))
        })
        .await
        .expect("a file chunk request")?;
        Blob {
            name: file.name,
            mime_type: file.mime_type,
            size: bytes.len() as u64,
            bytes,
        }
    })
}

impl Composer {
    pub(super) fn play_file(&self, cx: &mut Context<Self>) -> PlayFile {
        let (composer, machine) = (cx.weak_entity(), self.machine.clone());
        Rc::new(move |file, _, cx| {
            let composer = composer.clone();
            let failed: video::Failed = Rc::new(move |reason, cx| {
                let _ = composer.update(cx, |composer, cx| {
                    composer.file_notice = Some(reason);
                    cx.notify();
                });
            });
            video::play_file(file, &machine, failed, cx);
        })
    }

    pub(super) fn hydrate_recalled_photos(&mut self, cx: &mut Context<Self>) {
        let missing: Vec<Attachment> = self
            .files
            .iter()
            .filter(|file| file.photo.is_none())
            .filter_map(|file| file.backend_attachment())
            .filter(|attachment| attachment.kind == AttachmentKind::Image)
            .cloned()
            .collect();
        for attachment in missing {
            let Some(key) = attachment_key(&attachment) else {
                continue;
            };
            let machine = self.machine.clone();
            cx.spawn(async move |composer, cx| {
                let Ok(photo) = read_attachment_image(machine, attachment, cx).await else {
                    return;
                };
                let _ = composer.update(cx, |composer, cx| {
                    for file in &mut composer.files {
                        let same = file.backend_attachment().and_then(attachment_key);
                        if file.photo.is_none() && same.as_ref() == Some(&key) {
                            file.photo = Some(photo.clone());
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

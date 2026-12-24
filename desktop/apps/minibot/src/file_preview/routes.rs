use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{App, AppContext, Entity, Window};
use minicode_app_client::rules::attachments::MAX_ATTACHMENT_BYTES;
use minicode_app_client::rules::blobs::{Blob, read_blob};
use minicode_app_client::rules::file_bytes::read_file_bytes;
use minicode_app_client::rules::file_preview::{
    document_preview_kind, is_image_path, is_video_path, sniff_image_mime,
};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::blobs::BlobsRead;
use minicode_connection::minicode_protocol::workspace::{FilesReadBytes, ReadPurpose};
use minicode_ui::code_block::CodePath;
use minicode_ui::file_reveal::{
    LocalBinaryProbe, probe_local_unsupported_binary, reveal_local_path,
};
use minicode_ui::photos::{FileRef, decoded_image};
use minicode_ui::video_player::{self, Failed};
use minicode_ui::viewer::{Gallery, ViewerItem};

use super::{NoticeFn, OpenTarget, PhotoOpened, PreviewHost, auto_reveal_enabled, file_name};

pub fn open_attachment_file(
    host: PreviewHost,
    file: &FileRef,
    preview_host: impl Fn(OpenTarget, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let PreviewHost {
        machines,
        machine,
        on_photo,
        on_notice,
    } = host;
    let local = machine == MachineId::local();
    if let Some(blob_id) = file.blob_id.clone() {
        if is_video_path(&file.name) || file.mime_type.starts_with("video/") {
            let key = format!("minibot-blob:{}:{blob_id}", machine.0);
            let name = file.name.clone();
            let size = file.size;
            let failed: Failed = on_notice.clone();
            cx.spawn(async move |cx| {
                let read =
                    read_blob(&blob_id, Some(size), MAX_ATTACHMENT_BYTES, |params| {
                        Some(cx.update(|cx| {
                            machines.read(cx).request::<BlobsRead>(&machine, params, cx)
                        }))
                    })
                    .await;
                let Some(read) = read else {
                    return;
                };
                let video = match read {
                    Ok(blob) => {
                        let shown = name.clone();
                        cx.background_spawn(async move {
                            video_player::video_from_bytes(&shown, &blob.bytes, None)
                        })
                        .await
                    }
                    Err(error) => Err(format!("{} {error}", video_player::CANT_PLAY)),
                };
                cx.update(|cx| match video {
                    Ok(video) => video_player::play(&key, &name, video, None, failed, cx),
                    Err(reason) => failed(reason, cx),
                });
            })
            .detach();
            return;
        }
        on_notice(
            format!("Previewing uploaded {} is not supported here.", file.name),
            cx,
        );
        return;
    }
    if file.detail.is_none() {
        return;
    }
    let path = file.key.clone();
    if is_video_path(&path) || file.mime_type.starts_with("video/") {
        if local {
            video_player::play_local_path(PathBuf::from(path), None, on_notice, cx);
        } else {
            video_player::play_remote_path(machines, machine, path, None, on_notice, cx);
        }
        return;
    }
    if is_image_path(&path) {
        open_image_path(machines, machine, path, on_photo, on_notice, window, cx);
        return;
    }
    preview_host(
        OpenTarget {
            machines,
            machine,
            path,
            line: None,
        },
        window,
        cx,
    );
}

pub fn open_image_path(
    machines: Entity<Machines>,
    machine: MachineId,
    path: String,
    on_photo: PhotoOpened,
    on_notice: NoticeFn,
    window: &mut Window,
    cx: &mut App,
) {
    let name = file_name(&path);
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let read = read_file_bytes(&path, ReadPurpose::Preview, None, |params| {
            Some(cx.update(|cx| {
                machines
                    .read(cx)
                    .request::<FilesReadBytes>(&machine, params, cx)
            }))
        })
        .await;
        let Some(read) = read else {
            return;
        };
        let decoded = match read {
            Err(error) => Err(format!("Couldn’t open {name}: {error}")),
            Ok(bytes) => match sniff_image_mime(&bytes) {
                None => Err(format!("{name} is not a readable image.")),
                Some(mime) => {
                    let svg = cx.update(|cx| cx.svg_renderer());
                    let blob = Blob {
                        name: name.clone(),
                        mime_type: mime.to_owned(),
                        size: bytes.len() as u64,
                        bytes,
                    };
                    cx.background_spawn(async move { decoded_image(blob, svg) })
                        .await
                }
            },
        };
        cx.update(|cx| match decoded {
            Ok(image) => {
                if let Some(gallery) = Gallery::new(Rc::from([ViewerItem::image(image, name)]), 0) {
                    let _ = handle.update(cx, |_, window, cx| on_photo(gallery, window, cx));
                }
            }
            Err(error) => on_notice(error, cx),
        });
    })
    .detach();
}

pub fn route_file_path(
    host: PreviewHost,
    code_path: &CodePath,
    open_modal: impl Fn(OpenTarget, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let PreviewHost {
        machines,
        machine,
        on_photo,
        on_notice,
    } = host;
    let local = machine == MachineId::local();
    let path = code_path.path.clone();
    if is_video_path(&path) {
        if local {
            video_player::play_local_path(PathBuf::from(path), None, on_notice, cx);
        } else {
            video_player::play_remote_path(machines, machine, path, None, on_notice, cx);
        }
        return;
    }
    if is_image_path(&path) {
        open_image_path(machines, machine, path, on_photo, on_notice, window, cx);
        return;
    }
    if local
        && code_path.line.is_none()
        && document_preview_kind(&path).is_none()
        && auto_reveal_enabled(cx)
    {
        let probe_path = PathBuf::from(&path);
        let handle = window.window_handle();
        let line = code_path.line;
        cx.spawn(async move |cx| {
            let probed = cx
                .background_spawn(async move { probe_local_unsupported_binary(&probe_path) })
                .await;
            cx.update(|cx| {
                if matches!(probed, LocalBinaryProbe::UnsupportedBinary { .. }) {
                    if let Err(error) = reveal_local_path(Path::new(&path), cx) {
                        on_notice(format!("Couldn’t reveal {}: {error}", file_name(&path)), cx);
                    }
                    return;
                }
                let _ = handle.update(cx, |_, window, cx| {
                    open_modal(
                        OpenTarget {
                            machines,
                            machine,
                            path,
                            line,
                        },
                        window,
                        cx,
                    );
                });
            });
        })
        .detach();
        return;
    }
    open_modal(
        OpenTarget {
            machines,
            machine,
            path,
            line: code_path.line,
        },
        window,
        cx,
    );
}

pub fn play_draft_video(
    file: &minicode_ui::draft_files::DraftFile,
    on_notice: NoticeFn,
    cx: &mut App,
) -> bool {
    if !is_video_path(&file.name) && !file.mime_type.starts_with("video/") {
        return false;
    }
    if let minicode_ui::draft_files::Bytes::Path(path) = &file.bytes {
        video_player::play_local_path(path.clone(), None, on_notice, cx);
        return true;
    }
    let key = format!("minibot-draft:{}", file.id);
    let name = file.name.clone();
    let file = file.clone();
    cx.spawn(async move |cx| {
        let shown = name.clone();
        let video = cx
            .background_spawn(async move {
                video_player::video_from_bytes(&shown, &file.ready_bytes().await?, None)
            })
            .await;
        cx.update(|cx| match video {
            Ok(video) => video_player::play(&key, &name, video, None, on_notice, cx),
            Err(reason) => on_notice(reason, cx),
        });
    })
    .detach();
    true
}

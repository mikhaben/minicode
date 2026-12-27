use std::collections::HashSet;
use std::path::PathBuf;

use gpui::{App, AppContext, Global};
use minicode_app_client::rules::attachments::{MAX_ATTACHMENT_BYTES, attachment_size_error};
use minicode_app_client::rules::blobs::read_blob;
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::blobs::BlobsRead;
use minicode_ui::draft_files::{Bytes, DraftFile, attachment_key};

use crate::machine::Machine;

pub use minicode_ui::video_player::{CANT_PLAY, Failed, Video, VideoSource, focus_open};

fn cache_dir(cx: &App) -> Option<PathBuf> {
    cx.try_global::<crate::settings::runtime::SettingsRuntime>()
        .map(|runtime| {
            runtime
                .cache
                .join(minicode_ui::video_player::clip_cache::CLIPS_FOLDER)
        })
}

pub fn play(key: &str, name: &str, video: Video, failed: Failed, cx: &mut App) {
    minicode_ui::video_player::play(key, name, video, cache_dir(cx), failed, cx);
}

pub fn play_local_path(path: PathBuf, failed: Failed, cx: &mut App) {
    minicode_ui::video_player::play_local_path(path, cache_dir(cx), failed, cx);
}

pub fn play_remote_path(machine: &Machine, path: String, failed: Failed, cx: &mut App) {
    minicode_ui::video_player::play_remote_path(
        machine.machines.clone(),
        machine.id.clone(),
        path,
        cache_dir(cx),
        failed,
        cx,
    );
}

pub fn video_of(name: &str, bytes: &[u8]) -> Result<Video, String> {
    minicode_ui::video_player::video_from_bytes(name, bytes, None)
}

#[derive(Default)]
struct Reading(HashSet<String>);

impl Global for Reading {}

fn player_key(file: &DraftFile, machine: &Machine) -> String {
    match file.backend_attachment().and_then(attachment_key) {
        Some(stored) => format!("{}:{stored}", machine.id),
        None => format!("draft:{}", file.id),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum PlayRoute {
    LocalPath(PathBuf),
    RemotePath(String),
    Blob { id: String, size: u64 },
    DraftBytes,
    Unavailable(String),
}

fn route_file(file: &DraftFile, machine: &Machine) -> PlayRoute {
    if let Some(attachment) = file.backend_attachment() {
        if let Some(blob_id) = attachment.blob_id.as_deref() {
            return PlayRoute::Blob {
                id: blob_id.to_owned(),
                size: attachment.size,
            };
        }
        if let Some(path) = attachment.path.as_deref() {
            return if machine.id == MachineId::local() {
                PlayRoute::LocalPath(PathBuf::from(path))
            } else {
                PlayRoute::RemotePath(path.to_owned())
            };
        }
        return PlayRoute::Unavailable(format!("{} has no blob or path to read", file.name));
    }
    if let Bytes::Path(local_path) = &file.bytes {
        return PlayRoute::LocalPath(local_path.clone());
    }
    PlayRoute::DraftBytes
}

fn defer_failure(failed: Failed, reason: String, cx: &mut App) {
    cx.defer(move |cx| failed(reason, cx));
}

fn play_draft_bytes(key: String, file: &DraftFile, failed: Failed, cx: &mut App) {
    if let Some(error) = attachment_size_error([(file.name.as_str(), file.size)]) {
        defer_failure(failed, error, cx);
        return;
    }
    if focus_open(&key, cx) || !cx.default_global::<Reading>().0.insert(key.clone()) {
        return;
    }
    let file = file.clone();
    cx.spawn(async move |cx| {
        let (name, shown) = (file.name.clone(), file.name.clone());
        let video = cx
            .background_spawn(async move { video_of(&shown, &file.ready_bytes().await?) })
            .await;
        cx.update(|cx| {
            cx.default_global::<Reading>().0.remove(&key);
            match video {
                Ok(video) => play(&key, &name, video, failed, cx),
                Err(reason) => failed(reason, cx),
            }
        });
    })
    .detach();
}

pub fn play_local_draft(file: &DraftFile, failed: Failed, cx: &mut App) {
    if file.backend_attachment().is_some() {
        defer_failure(
            failed,
            format!("{} is stored on the session’s machine", file.name),
            cx,
        );
        return;
    }
    if let Bytes::Path(local_path) = &file.bytes {
        play_local_path(local_path.clone(), failed, cx);
        return;
    }
    play_draft_bytes(format!("draft:{}", file.id), file, failed, cx);
}

pub fn play_file(file: &DraftFile, machine: &Machine, failed: Failed, cx: &mut App) {
    match route_file(file, machine) {
        PlayRoute::LocalPath(local_path) => {
            play_local_path(local_path, failed, cx);
        }
        PlayRoute::RemotePath(remote_path) => {
            play_remote_path(machine, remote_path, failed, cx);
        }
        PlayRoute::Unavailable(reason) => {
            defer_failure(failed, reason, cx);
        }
        PlayRoute::Blob { id, size } => {
            if let Some(error) = attachment_size_error([(file.name.as_str(), size)]) {
                defer_failure(failed, error, cx);
                return;
            }
            let key = player_key(file, machine);
            if focus_open(&key, cx) || !cx.default_global::<Reading>().0.insert(key.clone()) {
                return;
            }
            let (name, shown, machine) = (file.name.clone(), file.name.clone(), machine.clone());
            cx.spawn(async move |cx| {
                let read = read_blob(&id, Some(size), MAX_ATTACHMENT_BYTES, |params| {
                    Some(cx.update(|cx| machine.request::<BlobsRead>(params, cx)))
                })
                .await
                .expect("a blob page request");
                let video = match read {
                    Ok(blob) => {
                        cx.background_spawn(async move { video_of(&shown, &blob.bytes) })
                            .await
                    }
                    Err(error) => Err(error),
                };
                cx.update(|cx| {
                    cx.default_global::<Reading>().0.remove(&key);
                    match video {
                        Ok(video) => play(&key, &name, video, failed, cx),
                        Err(reason) => failed(reason, cx),
                    }
                });
            })
            .detach();
        }
        PlayRoute::DraftBytes => {
            play_draft_bytes(player_key(file, machine), file, failed, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use minicode_connection::machines::Machines;
    use minicode_connection::minicode_protocol::sessions::{Attachment, AttachmentKind};

    use super::*;

    fn test_machine(id: MachineId, cx: &mut gpui::TestAppContext) -> Machine {
        let runtime = minicode_connection::runtime().expect("runtime");
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        Machine { machines, id }
    }

    #[gpui::test]
    fn route_file_preserves_blob_precedence_and_machine_boundaries(cx: &mut gpui::TestAppContext) {
        let local = test_machine(MachineId::local(), cx);
        let remote = test_machine(MachineId("dev-box".into()), cx);

        let local_draft = DraftFile::new(
            Bytes::Path(PathBuf::from("/Users/me/Screen Recording.mov")),
            "Screen Recording.mov",
            Some("video/quicktime"),
            37 * 1024 * 1024,
        );
        assert_eq!(
            route_file(&local_draft, &local),
            PlayRoute::LocalPath(PathBuf::from("/Users/me/Screen Recording.mov"))
        );
        assert_eq!(
            route_file(&local_draft, &remote),
            PlayRoute::LocalPath(PathBuf::from("/Users/me/Screen Recording.mov")),
            "draft Bytes::Path always lives on the local desktop"
        );

        let backend_path = DraftFile::from_attachment(Attachment {
            blob_id: None,
            path: Some("/srv/demo.mov".into()),
            name: "demo.mov".into(),
            mime_type: "video/quicktime".into(),
            kind: AttachmentKind::File,
            size: 37 * 1024 * 1024,
            origin: None,
        });
        assert_eq!(
            route_file(&backend_path, &local),
            PlayRoute::LocalPath(PathBuf::from("/srv/demo.mov"))
        );
        assert_eq!(
            route_file(&backend_path, &remote),
            PlayRoute::RemotePath("/srv/demo.mov".into()),
            "remote backend path never reads the local filesystem"
        );

        let blob_and_path = DraftFile::from_attachment(Attachment {
            blob_id: Some("b-1".into()),
            path: Some("/Users/me/secret.mov".into()),
            name: "clip.mov".into(),
            mime_type: "video/quicktime".into(),
            kind: AttachmentKind::File,
            size: 4096,
            origin: None,
        });
        assert_eq!(
            route_file(&blob_and_path, &local),
            PlayRoute::Blob {
                id: "b-1".into(),
                size: 4096,
            },
            "blob_id always takes precedence over path"
        );
        assert_eq!(
            route_file(&blob_and_path, &remote),
            PlayRoute::Blob {
                id: "b-1".into(),
                size: 4096,
            }
        );
    }

    #[gpui::test]
    fn play_local_draft_refuses_backend_attachments_without_touching_backend_routes(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::cell::RefCell;
        use std::rc::Rc;

        let backend = DraftFile::from_attachment(Attachment {
            blob_id: Some("b-1".into()),
            path: None,
            name: "remote.mov".into(),
            mime_type: "video/quicktime".into(),
            kind: AttachmentKind::File,
            size: 1024,
            origin: None,
        });
        let errors = Rc::new(RefCell::new(Vec::<String>::new()));
        let sink = errors.clone();
        cx.update(|cx| {
            play_local_draft(
                &backend,
                Rc::new(move |reason, _| sink.borrow_mut().push(reason)),
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(
            errors.borrow().as_slice(),
            ["remote.mov is stored on the session’s machine"]
        );
    }

    #[test]
    fn only_mp4_quicktime_and_webm_bytes_become_a_playable_video() {
        let mp4 = b"\0\0\0\x18ftypisom\0\0\x02\0isomiso2";
        assert_eq!(
            video_of("clip.mp4", mp4).map(|video| video.mime),
            Ok("video/mp4")
        );
        let webm = [0x1a, 0x45, 0xdf, 0xa3, 0x01];
        assert_eq!(
            video_of("clip.webm", &webm).map(|video| video.mime),
            Ok("video/webm")
        );
        let refused = video_of("clip.mp4", b"not a video").map(|video| video.mime);
        assert_eq!(
            refused,
            Err(format!(
                "{CANT_PLAY} clip.mp4 isn’t an MP4, QuickTime or WebM video."
            ))
        );
    }

    #[test]
    fn video_memory_constructor_wraps_arc_bytes() {
        let clip = Video::memory(Arc::from([1u8, 2, 3]), "video/mp4");
        assert_eq!(clip.len(), 3);
    }
}

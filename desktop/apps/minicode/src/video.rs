use std::collections::HashSet;
use std::path::PathBuf;

use gpui::{App, AppContext, Global};
use minicode_connection::machines::MachineId;
use minicode_ui::draft_files::{DraftFile, attachment_key};

use crate::composer::attachment_image::read_attachment_blob;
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

pub fn play_file(file: &DraftFile, machine: &Machine, failed: Failed, cx: &mut App) {
    if machine.id == MachineId::local()
        && let Some(local_path) = file
            .backend_attachment()
            .filter(|attachment| attachment.blob_id.is_none())
            .and_then(|attachment| attachment.path.as_deref())
            .map(PathBuf::from)
            .or_else(|| match &file.bytes {
                minicode_ui::draft_files::Bytes::Path(path)
                    if file.backend_attachment().is_none() =>
                {
                    Some(path.clone())
                }
                _ => None,
            })
    {
        play_local_path(local_path, failed, cx);
        return;
    }
    let key = player_key(file, machine);
    if focus_open(&key, cx) || !cx.default_global::<Reading>().0.insert(key.clone()) {
        return;
    }
    let (file, machine) = (file.clone(), machine.clone());
    cx.spawn(async move |cx| {
        let (name, shown) = (file.name.clone(), file.name.clone());
        let video = match file.backend_attachment().cloned() {
            Some(attachment) => {
                let read = read_attachment_blob(machine, attachment, cx).await;
                cx.background_spawn(async move { video_of(&shown, &read?.bytes) })
                    .await
            }
            None => {
                cx.background_spawn(async move { video_of(&shown, &file.ready_bytes().await?) })
                    .await
            }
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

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

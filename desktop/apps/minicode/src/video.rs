use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, AppContext, Global};
use minicode_app_client::rules::inbox_media::{MediaKind, sniff_media};
use minicode_ui::draft_files::{DraftFile, attachment_key};

use crate::composer::attachment_image::read_attachment_blob;
use crate::machine::Machine;

pub mod clip_cache;
#[cfg(target_os = "macos")]
mod player;

pub const CANT_PLAY: &str = "This video can’t play here.";

pub type Failed = Rc<dyn Fn(String, &mut App)>;

#[derive(Clone, Debug)]
pub struct Video {
    pub bytes: Arc<[u8]>,
    pub mime: &'static str,
}

#[cfg(target_os = "macos")]
pub fn play(key: &str, name: &str, video: Video, failed: Failed, cx: &mut App) {
    let reported = failed.clone();
    if let Err(error) = player::open_player(
        key,
        name,
        video,
        move |cx| reported(CANT_PLAY.to_owned(), cx),
        cx,
    ) {
        failed(format!("{CANT_PLAY} {error}"), cx);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn play(_: &str, _: &str, video: Video, failed: Failed, cx: &mut App) {
    let Some(cache) = cx
        .try_global::<crate::settings::runtime::SettingsRuntime>()
        .map(|runtime| runtime.cache.join(clip_cache::CLIPS_FOLDER))
    else {
        failed(format!("{CANT_PLAY} The app has no cache folder."), cx);
        return;
    };
    clip_cache::open_cached(
        cache,
        video,
        |path, cx| cx.open_with_system(path),
        move |reason, cx| failed(reason, cx),
        cx,
    );
}

pub fn video_of(name: &str, bytes: &[u8]) -> Result<Video, String> {
    match sniff_media(bytes) {
        Some(MediaKind::Video(mime)) => Ok(Video {
            bytes: Arc::from(bytes),
            mime,
        }),
        _ => Err(format!(
            "{CANT_PLAY} {name} isn’t an MP4, QuickTime or WebM video."
        )),
    }
}

#[derive(Default)]
struct Reading(HashSet<String>);

impl Global for Reading {}

#[cfg(target_os = "macos")]
fn focus_open(key: &str, cx: &mut App) -> bool {
    player::focus_open(key, cx)
}

#[cfg(not(target_os = "macos"))]
fn focus_open(_: &str, _: &mut App) -> bool {
    false
}

fn player_key(file: &DraftFile, machine: &Machine) -> String {
    match file.backend_attachment().and_then(attachment_key) {
        Some(stored) => format!("{}:{stored}", machine.id),
        None => format!("draft:{}", file.id),
    }
}

pub fn play_file(file: &DraftFile, machine: &Machine, failed: Failed, cx: &mut App) {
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
}

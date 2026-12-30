use std::path::PathBuf;

use gpui::{App, Global};

pub use minicode_ui::video_player::{CANT_PLAY, Failed, Video, VideoSource, focus_open};

#[derive(Clone, Debug)]
pub struct VideoCacheDir(pub PathBuf);

impl Global for VideoCacheDir {}

pub fn cache_dir(cx: &App) -> Option<PathBuf> {
    cx.try_global::<VideoCacheDir>().map(|dir| {
        dir.0
            .join(minicode_ui::video_player::clip_cache::CLIPS_FOLDER)
    })
}

pub fn play(key: &str, name: &str, video: Video, failed: Failed, cx: &mut App) {
    minicode_ui::video_player::play(key, name, video, cache_dir(cx), failed, cx);
}

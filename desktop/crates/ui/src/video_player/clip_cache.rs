use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use gpui::{App, AppContext, Global};

use super::Video;

pub const CLIPS_FOLDER: &str = "inbox-videos";

fn extension(mime: &str) -> &'static str {
    match mime {
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        _ => "mp4",
    }
}

pub fn clip_name(bytes: &[u8], mime: &str) -> String {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!(
        "{:016x}-{}.{}",
        hasher.finish(),
        bytes.len(),
        extension(mime)
    )
}

fn not_saved(path: &Path, error: &std::io::Error) -> String {
    format!("Couldn’t save this video to {}: {error}", path.display())
}

pub fn cached_clip(dir: &Path, bytes: &[u8], mime: &str) -> Result<PathBuf, String> {
    let path = dir.join(clip_name(bytes, mime));
    if fs::read(&path).is_ok_and(|kept| kept[..] == bytes[..]) {
        return Ok(path);
    }
    fs::create_dir_all(dir).map_err(|error| not_saved(dir, &error))?;
    let partial = path.with_extension("partial");
    fs::write(&partial, bytes)
        .and_then(|()| fs::rename(&partial, &path))
        .map_err(|error| not_saved(&path, &error))?;
    Ok(path)
}

struct ClipsForgottenOnQuit;

impl Global for ClipsForgottenOnQuit {}

fn forget_on_quit(dir: PathBuf, cx: &mut App) {
    if cx.has_global::<ClipsForgottenOnQuit>() {
        return;
    }
    cx.set_global(ClipsForgottenOnQuit);
    cx.on_app_quit(move |_| {
        let _gone = fs::remove_dir_all(&dir);
        async {}
    })
    .detach();
}

pub fn open_cached(
    dir: PathBuf,
    video: Video,
    open: impl FnOnce(&Path, &mut App) + 'static,
    failed: impl FnOnce(String, &mut App) + 'static,
    cx: &mut App,
) {
    let bytes = match &video.source {
        super::VideoSource::Memory(bytes) => bytes.clone(),
        super::VideoSource::LocalFile { path, .. } => {
            open(path, cx);
            return;
        }
    };
    let mime = video.mime;
    forget_on_quit(dir.clone(), cx);
    let saved = cx.background_spawn(async move { cached_clip(&dir, &bytes, mime) });
    cx.spawn(async move |cx| {
        let saved = saved.await;
        cx.update(|cx| match saved {
            Ok(path) => open(&path, cx),
            Err(reason) => failed(reason, cx),
        });
    })
    .detach();
}

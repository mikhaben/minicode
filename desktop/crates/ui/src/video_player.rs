use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, AppContext, Entity, Global};
use minicode_app_client::rules::attachments::format_file_size;
use minicode_app_client::rules::file_bytes::read_file_bytes;
use minicode_app_client::rules::file_preview::is_video_path;
use minicode_app_client::rules::inbox_media::{MediaKind, sniff_media};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::workspace::{
    FilesInspect, FilesReadBytes, InspectParams, ReadPurpose,
};

pub mod clip_cache;
pub mod page;
#[cfg(target_os = "macos")]
pub mod window;

pub const CANT_PLAY: &str = "This video can’t play here.";
pub const REMOTE_VIDEO_MAX_BYTES: u64 = 25 * 1024 * 1024;
const HEADER_PROBE_BYTES: usize = 64;

pub type Failed = Rc<dyn Fn(String, &mut App)>;

#[derive(Clone, Debug)]
pub enum VideoSource {
    Memory(Arc<[u8]>),
    LocalFile { path: PathBuf, len: u64 },
}

#[derive(Clone, Debug)]
pub struct Video {
    pub source: VideoSource,
    pub mime: &'static str,
    pub display_path: Option<String>,
    pub local_path: Option<PathBuf>,
}

impl Video {
    pub fn memory(bytes: Arc<[u8]>, mime: &'static str) -> Self {
        Self {
            source: VideoSource::Memory(bytes),
            mime,
            display_path: None,
            local_path: None,
        }
    }

    pub fn len(&self) -> u64 {
        match &self.source {
            VideoSource::Memory(bytes) => bytes.len() as u64,
            VideoSource::LocalFile { len, .. } => *len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub type PlayOverrideHook = Rc<dyn Fn(&str, &str, &Video, &mut App)>;

#[derive(Clone)]
pub struct VideoPlayerOverride(pub PlayOverrideHook);

impl Global for VideoPlayerOverride {}

#[derive(Default)]
struct Reading(HashSet<String>);

impl Global for Reading {}

pub fn focus_open(key: &str, cx: &mut App) -> bool {
    #[cfg(target_os = "macos")]
    {
        window::focus_open(key, cx)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (key, cx);
        false
    }
}

pub fn play(
    key: &str,
    name: &str,
    video: Video,
    cache_dir: Option<PathBuf>,
    failed: Failed,
    cx: &mut App,
) {
    if let Some(hook) = cx.try_global::<VideoPlayerOverride>().cloned() {
        (hook.0)(key, name, &video, cx);
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = cache_dir;
        let reported = failed.clone();
        if let Err(error) = window::open_player(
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
    {
        let _ = (key, name);
        match &video.source {
            VideoSource::LocalFile { path, .. } => {
                if is_video_path(&path.to_string_lossy()) {
                    cx.open_with_system(path);
                } else {
                    failed(
                        format!("{CANT_PLAY} Refused to open a non-video path externally."),
                        cx,
                    );
                }
            }
            VideoSource::Memory(_) => {
                let Some(cache) = cache_dir else {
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
        }
    }
}

pub fn video_from_bytes(
    name: &str,
    bytes: &[u8],
    display_path: Option<String>,
) -> Result<Video, String> {
    match sniff_media(bytes) {
        Some(MediaKind::Video(mime)) => Ok(Video {
            source: VideoSource::Memory(Arc::from(bytes)),
            mime,
            display_path,
            local_path: None,
        }),
        _ => Err(format!(
            "{CANT_PLAY} {name} isn’t an MP4, QuickTime or WebM video."
        )),
    }
}

pub fn probe_local_video(path: &Path) -> Result<Video, String> {
    let display = path.to_string_lossy().into_owned();
    let name = path
        .file_name()
        .map_or_else(|| display.clone(), |n| n.to_string_lossy().into_owned());
    if !is_video_path(&display) {
        return Err(format!("{CANT_PLAY} {name} isn’t a supported video file."));
    }
    let meta = std::fs::metadata(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!("Couldn’t open {name}: Not found")
        } else {
            format!("Couldn’t open {name}: {error}")
        }
    })?;
    if !meta.is_file() {
        return Err(format!("Couldn’t open {name}: Not a file"));
    }
    let len = meta.len();
    if len == 0 {
        return Err(format!("{CANT_PLAY} {name} is empty."));
    }
    let mut file = File::open(path).map_err(|error| format!("Couldn’t open {name}: {error}"))?;
    let mut header = [0u8; HEADER_PROBE_BYTES];
    let read = file
        .read(&mut header)
        .map_err(|error| format!("Couldn’t open {name}: {error}"))?;
    match sniff_media(&header[..read]) {
        Some(MediaKind::Video(mime)) => Ok(Video {
            source: VideoSource::LocalFile {
                path: path.to_path_buf(),
                len,
            },
            mime,
            display_path: Some(display),
            local_path: Some(path.to_path_buf()),
        }),
        _ => Err(format!(
            "{CANT_PLAY} {name} isn’t an MP4, QuickTime or WebM video."
        )),
    }
}

pub fn play_local_path(path: PathBuf, cache_dir: Option<PathBuf>, failed: Failed, cx: &mut App) {
    let key = format!("local-video:{}", path.to_string_lossy());
    if focus_open(&key, cx) || !cx.default_global::<Reading>().0.insert(key.clone()) {
        return;
    }
    let name = path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    cx.spawn(async move |cx| {
        let probed = cx
            .background_spawn(async move { probe_local_video(&path) })
            .await;
        cx.update(|cx| {
            cx.default_global::<Reading>().0.remove(&key);
            match probed {
                Ok(video) => play(&key, &name, video, cache_dir, failed, cx),
                Err(reason) => failed(reason, cx),
            }
        });
    })
    .detach();
}

pub fn remote_display_path(machine_id: &str, path: &str) -> String {
    format!(
        "remote://{machine_id}/{}",
        path.replace('\\', "/").trim_start_matches('/')
    )
}

pub fn remote_video_limit_error(size: u64) -> Option<String> {
    (size > REMOTE_VIDEO_MAX_BYTES).then(|| {
        format!(
            "{CANT_PLAY} Remote video preview is limited to {} (max_preview_bytes={REMOTE_VIDEO_MAX_BYTES}, asked for {size}).",
            format_file_size(REMOTE_VIDEO_MAX_BYTES)
        )
    })
}

pub fn play_remote_path(
    machines: Entity<Machines>,
    machine_id: MachineId,
    path: String,
    cache_dir: Option<PathBuf>,
    failed: Failed,
    cx: &mut App,
) {
    let key = format!("remote-video:{}:{path}", machine_id.0);
    if focus_open(&key, cx) || !cx.default_global::<Reading>().0.insert(key.clone()) {
        return;
    }
    let name = Path::new(&path)
        .file_name()
        .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
    let inspect = machines.read(cx).request::<FilesInspect>(
        &machine_id,
        InspectParams {
            paths: vec![path.clone()],
        },
        cx,
    );
    cx.spawn(async move |cx| {
        if let Ok(info) = inspect.await
            && let Some(entry) = info.files.first()
            && let Some(reason) = remote_video_limit_error(entry.size)
        {
            cx.update(|cx| {
                cx.default_global::<Reading>().0.remove(&key);
                failed(reason, cx);
            });
            return;
        }
        let read = read_file_bytes(&path, ReadPurpose::Preview, None, |params| {
            Some(cx.update(|cx| {
                machines
                    .read(cx)
                    .request::<FilesReadBytes>(&machine_id, params, cx)
            }))
        })
        .await;
        let Some(read) = read else {
            cx.update(|cx| {
                cx.default_global::<Reading>().0.remove(&key);
            });
            return;
        };
        let display = remote_display_path(&machine_id.0, &path);
        let result = match read {
            Ok(bytes) => {
                let shown = name.clone();
                cx.background_spawn(async move { video_from_bytes(&shown, &bytes, Some(display)) })
                    .await
            }
            Err(error) => Err(format!("{CANT_PLAY} {error}")),
        };
        cx.update(|cx| {
            cx.default_global::<Reading>().0.remove(&key);
            match result {
                Ok(video) => play(&key, &name, video, cache_dir, failed, cx),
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
    fn local_probe_validates_regular_file_extension_and_header_without_whole_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mp4 = dir.path().join("my video.mp4");
        std::fs::write(&mp4, b"\0\0\0\x18ftypisom\0\0\x02\0isomiso2").expect("mp4");
        let video = probe_local_video(&mp4).expect("valid mp4");
        assert_eq!(video.mime, "video/mp4");
        assert_eq!(video.len(), 24);
        assert!(matches!(video.source, VideoSource::LocalFile { .. }));

        let webm = dir.path().join("clip.webm");
        std::fs::write(&webm, [0x1a, 0x45, 0xdf, 0xa3, 0x01]).expect("webm");
        assert_eq!(
            probe_local_video(&webm).expect("valid webm").mime,
            "video/webm"
        );

        let spoofed = dir.path().join("evil.mp4");
        std::fs::write(&spoofed, b"<html><script>alert(1)</script></html>").expect("spoofed");
        assert!(probe_local_video(&spoofed).is_err());

        let renamed = dir.path().join("clip.command");
        std::fs::write(&renamed, b"\0\0\0\x18ftypisom").expect("command");
        assert!(probe_local_video(&renamed).is_err());

        assert!(probe_local_video(dir.path()).is_err());
        assert!(probe_local_video(&dir.path().join("missing.mp4")).is_err());
    }

    #[test]
    fn remote_video_preview_enforces_25_mib_limit_with_explicit_error() {
        assert_eq!(remote_video_limit_error(REMOTE_VIDEO_MAX_BYTES), None);
        let too_big = REMOTE_VIDEO_MAX_BYTES + 1;
        let message = remote_video_limit_error(too_big).expect("over limit fails");
        assert!(message.contains("max_preview_bytes=26214400"), "{message}");
        assert!(message.contains(&too_big.to_string()), "{message}");
        assert_eq!(
            remote_display_path("dev", "/Users/me/clip.mp4"),
            "remote://dev/Users/me/clip.mp4"
        );
    }
}

use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{App, AppContext, Entity, Global};
use minicode_app_client::rules::attachments::format_file_size;
use minicode_app_client::rules::file_bytes::stream_file_bytes;
use minicode_app_client::rules::file_preview::is_video_path;
use minicode_app_client::rules::inbox_media::{MediaKind, sniff_media};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::workspace::{
    FilesInspect, FilesReadBytes, InspectParams, ReadPurpose,
};

use self::clip_cache::{RemoteClipWriter, TempVideoFile};

pub mod clip_cache;
pub mod controls;
pub mod page;
#[cfg(target_os = "macos")]
pub mod window;

pub const CANT_PLAY: &str = "This video can’t play here.";
pub const REMOTE_VIDEO_PREVIEW_BYTES: u64 = 25 * 1024 * 1024;
pub const REMOTE_VIDEO_MAX_BYTES: u64 = 256 * 1024 * 1024;
const HEADER_PROBE_BYTES: usize = 64;

pub type Failed = Rc<dyn Fn(String, &mut App)>;

#[derive(Clone, Debug)]
pub enum VideoSource {
    Memory(Arc<[u8]>),
    LocalFile { path: PathBuf, len: u64 },
    TempFile { file: Arc<TempVideoFile>, len: u64 },
}

impl VideoSource {
    pub fn file_path(&self) -> Option<&Path> {
        match self {
            VideoSource::Memory(_) => None,
            VideoSource::LocalFile { path, .. } => Some(path),
            VideoSource::TempFile { file, .. } => Some(file.path()),
        }
    }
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
            VideoSource::LocalFile { len, .. } | VideoSource::TempFile { len, .. } => *len,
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

fn defer_failure(failed: Failed, reason: String, cx: &mut App) {
    cx.defer(move |cx| failed(reason, cx));
}

#[cfg(target_os = "linux")]
fn launch_with_xdg_open(path: PathBuf, cx: &mut App) -> gpui::Task<Result<(), String>> {
    cx.background_spawn(async move {
        let status = std::process::Command::new("xdg-open")
            .arg(&path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|error| format!("{CANT_PLAY} Couldn’t launch xdg-open: {error}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("{CANT_PLAY} xdg-open exited with {status}."))
        }
    })
}

#[cfg(any(not(target_os = "macos"), test))]
fn play_external_with_launcher<F, Fut>(
    video: Video,
    cache_dir: Option<PathBuf>,
    open: F,
    failed: Failed,
    cx: &mut App,
) where
    F: FnOnce(PathBuf, &mut App) -> Fut + 'static,
    Fut: Future<Output = Result<(), String>> + 'static,
{
    match &video.source {
        VideoSource::LocalFile { path, .. } => {
            if is_video_path(&path.to_string_lossy()) {
                let launch = open(path.clone(), cx);
                cx.spawn(async move |cx| {
                    if let Err(reason) = launch.await {
                        cx.update(|cx| failed(reason, cx));
                    }
                })
                .detach();
            } else {
                defer_failure(
                    failed,
                    format!("{CANT_PLAY} Refused to open a non-video path externally."),
                    cx,
                );
            }
        }
        VideoSource::Memory(_) | VideoSource::TempFile { .. } => {
            let Some(cache) = cache_dir else {
                defer_failure(
                    failed,
                    format!("{CANT_PLAY} The app has no cache folder."),
                    cx,
                );
                return;
            };
            clip_cache::open_cached(cache, video, open, move |reason, cx| failed(reason, cx), cx);
        }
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
            defer_failure(failed, format!("{CANT_PLAY} {error}"), cx);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (key, name);
        #[cfg(target_os = "linux")]
        {
            play_external_with_launcher(video, cache_dir, launch_with_xdg_open, failed, cx);
        }
        #[cfg(not(target_os = "linux"))]
        {
            play_external_with_launcher(
                video,
                cache_dir,
                |path, cx| {
                    cx.open_with_system(&path);
                    std::future::ready(Ok(()))
                },
                failed,
                cx,
            );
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
            "{CANT_PLAY} Remote video preview is limited to {} (max_media_bytes={REMOTE_VIDEO_MAX_BYTES}, asked for {size}).",
            format_file_size(REMOTE_VIDEO_MAX_BYTES)
        )
    })
}

pub fn remote_video_read_purpose(size: Option<u64>) -> ReadPurpose {
    match size {
        Some(bytes) if bytes > REMOTE_VIDEO_PREVIEW_BYTES => ReadPurpose::Media,
        _ => ReadPurpose::Preview,
    }
}

struct RemoteStreamState {
    header: Vec<u8>,
    mime: Option<&'static str>,
    writer: Option<RemoteClipWriter>,
    cache_dir: Option<PathBuf>,
    name: String,
    delete_on_drop: bool,
}

impl RemoteStreamState {
    fn new(cache_dir: Option<PathBuf>, name: String, delete_on_drop: bool) -> Self {
        Self {
            header: Vec::with_capacity(HEADER_PROBE_BYTES),
            mime: None,
            writer: None,
            cache_dir,
            name,
            delete_on_drop,
        }
    }

    fn push(&mut self, bytes: &[u8], expected_size: u64) -> Result<(), String> {
        if self.mime.is_none() {
            let need = HEADER_PROBE_BYTES.saturating_sub(self.header.len());
            let take = need.min(bytes.len());
            self.header.extend_from_slice(&bytes[..take]);
            if self.header.len() >= 12 || bytes.len() < need {
                match sniff_media(&self.header) {
                    Some(MediaKind::Video(mime)) => {
                        self.mime = Some(mime);
                        let mut writer = RemoteClipWriter::create(
                            self.cache_dir.as_deref(),
                            mime,
                            expected_size.min(REMOTE_VIDEO_MAX_BYTES),
                            self.delete_on_drop,
                        )?;
                        writer.write_chunk(&self.header)?;
                        if bytes.len() > take {
                            writer.write_chunk(&bytes[take..])?;
                        }
                        self.writer = Some(writer);
                        self.header.clear();
                        return Ok(());
                    }
                    _ => {
                        return Err(format!(
                            "{CANT_PLAY} {} isn’t an MP4, QuickTime or WebM video.",
                            self.name
                        ));
                    }
                }
            }
            return Ok(());
        }
        if let Some(writer) = self.writer.as_mut() {
            writer.write_chunk(bytes)?;
        }
        Ok(())
    }

    fn finish(mut self, display: String) -> Result<Video, String> {
        if self.mime.is_none() {
            if self.header.is_empty() {
                return Err(format!("{CANT_PLAY} {} is empty.", self.name));
            }
            return match sniff_media(&self.header) {
                Some(MediaKind::Video(mime)) => {
                    let mut writer = RemoteClipWriter::create(
                        self.cache_dir.as_deref(),
                        mime,
                        self.header.len() as u64,
                        self.delete_on_drop,
                    )?;
                    writer.write_chunk(&self.header)?;
                    let (file, len) = writer.commit()?;
                    Ok(Video {
                        source: VideoSource::TempFile { file, len },
                        mime,
                        display_path: Some(display),
                        local_path: None,
                    })
                }
                _ => Err(format!(
                    "{CANT_PLAY} {} isn’t an MP4, QuickTime or WebM video.",
                    self.name
                )),
            };
        }
        let mime = self.mime.expect("video mime verified");
        let writer = self.writer.take().expect("video writer initialized");
        let (file, len) = writer.commit()?;
        Ok(Video {
            source: VideoSource::TempFile { file, len },
            mime,
            display_path: Some(display),
            local_path: None,
        })
    }
}

async fn stream_remote_video(
    machines: &Entity<Machines>,
    machine_id: &MachineId,
    path: &str,
    name: &str,
    purpose: ReadPurpose,
    cache_dir: Option<PathBuf>,
    cx: &gpui::AsyncApp,
) -> Option<Result<Video, String>> {
    let delete_on_drop = cfg!(target_os = "macos");
    let state = Arc::new(Mutex::new(Some(RemoteStreamState::new(
        cache_dir,
        name.to_owned(),
        delete_on_drop,
    ))));
    let streamed = stream_file_bytes(
        path,
        purpose,
        None,
        REMOTE_VIDEO_MAX_BYTES,
        "max_media_bytes",
        |params| {
            Some(cx.update(|cx| {
                machines
                    .read(cx)
                    .request::<FilesReadBytes>(machine_id, params, cx)
            }))
        },
        |chunk, expected_size| {
            let state = state.clone();
            cx.background_spawn(async move {
                let mut guard = state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let Some(stream) = guard.as_mut() else {
                    return Err("Remote video stream closed".to_owned());
                };
                stream.push(&chunk, expected_size)
            })
        },
    )
    .await?;
    let display = remote_display_path(&machine_id.0, path);
    match streamed {
        Ok(_) => Some(
            cx.background_spawn(async move {
                let mut guard = state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let stream = guard
                    .take()
                    .ok_or_else(|| "Remote video stream missing".to_owned())?;
                stream.finish(display)
            })
            .await,
        ),
        Err(error) => {
            cx.background_spawn(async move {
                let _ = state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
            })
            .await;
            Some(Err(if error.starts_with(CANT_PLAY) {
                error
            } else {
                format!("{CANT_PLAY} {error}")
            }))
        }
    }
}

pub fn play_remote_path(
    machines: Entity<Machines>,
    machine_id: MachineId,
    path: String,
    cache_dir: Option<PathBuf>,
    failed: Failed,
    cx: &mut App,
) {
    let name = Path::new(&path)
        .file_name()
        .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
    if !is_video_path(&path) {
        defer_failure(
            failed,
            format!("{CANT_PLAY} {name} isn’t a supported video file."),
            cx,
        );
        return;
    }
    let key = format!("remote-video:{}:{path}", machine_id.0);
    if focus_open(&key, cx) || !cx.default_global::<Reading>().0.insert(key.clone()) {
        return;
    }
    if let Some(dir) = cache_dir.clone() {
        clip_cache::forget_on_quit(dir, cx);
    }
    let inspect = machines.read(cx).request::<FilesInspect>(
        &machine_id,
        InspectParams {
            paths: vec![path.clone()],
        },
        cx,
    );
    cx.spawn(async move |cx| {
        let mut inspected_size = None;
        if let Ok(info) = inspect.await
            && let Some(entry) = info.files.first()
        {
            if entry.is_dir {
                cx.update(|cx| {
                    cx.default_global::<Reading>().0.remove(&key);
                    failed(format!("Couldn’t open {name}: Not a file"), cx);
                });
                return;
            }
            if entry.size == 0 {
                cx.update(|cx| {
                    cx.default_global::<Reading>().0.remove(&key);
                    failed(format!("{CANT_PLAY} {name} is empty."), cx);
                });
                return;
            }
            if let Some(reason) = remote_video_limit_error(entry.size) {
                cx.update(|cx| {
                    cx.default_global::<Reading>().0.remove(&key);
                    failed(reason, cx);
                });
                return;
            }
            inspected_size = Some(entry.size);
        }
        let purpose = remote_video_read_purpose(inspected_size);
        let mut result = stream_remote_video(
            &machines,
            &machine_id,
            &path,
            &name,
            purpose,
            cache_dir.clone(),
            cx,
        )
        .await;
        if purpose == ReadPurpose::Preview
            && let Some(Err(ref error)) = result
            && error.contains("max_preview_bytes")
        {
            result = stream_remote_video(
                &machines,
                &machine_id,
                &path,
                &name,
                ReadPurpose::Media,
                cache_dir.clone(),
                cx,
            )
            .await;
        }
        let Some(result) = result else {
            cx.update(|cx| {
                cx.default_global::<Reading>().0.remove(&key);
            });
            return;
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
    fn remote_video_preview_enforces_256_mib_limit_and_picks_purpose_by_size() {
        assert_eq!(remote_video_read_purpose(None), ReadPurpose::Preview);
        assert_eq!(
            remote_video_read_purpose(Some(REMOTE_VIDEO_PREVIEW_BYTES)),
            ReadPurpose::Preview
        );
        assert_eq!(
            remote_video_read_purpose(Some(REMOTE_VIDEO_PREVIEW_BYTES + 1)),
            ReadPurpose::Media
        );
        assert_eq!(remote_video_limit_error(REMOTE_VIDEO_MAX_BYTES), None);
        let too_big = REMOTE_VIDEO_MAX_BYTES + 1;
        let message = remote_video_limit_error(too_big).expect("over limit fails");
        assert!(message.contains("max_media_bytes=268435456"), "{message}");
        assert!(message.contains(&too_big.to_string()), "{message}");
        assert_eq!(
            remote_display_path("dev", "/Users/me/clip.mp4"),
            "remote://dev/Users/me/clip.mp4"
        );
    }

    #[test]
    fn remote_stream_state_sniffs_early_and_writes_temp_file_without_local_path() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut bad =
            RemoteStreamState::new(Some(dir.path().to_path_buf()), "evil.mov".into(), true);
        let err = bad
            .push(b"<html><script>alert(1)</script></html>", 38)
            .expect_err("non-video header fails on first chunk");
        assert!(
            err.contains("isn’t an MP4, QuickTime or WebM video"),
            "{err}"
        );

        let mut good =
            RemoteStreamState::new(Some(dir.path().to_path_buf()), "demo.mov".into(), true);
        good.push(b"\0\0\0\x14ftypqt  \0\0\x02\0", 20)
            .expect("first chunk");
        good.push(b"moov", 20).expect("second chunk");
        let video = good
            .finish("remote://dev/Users/me/demo.mov".into())
            .expect("video");
        assert_eq!(video.mime, "video/quicktime");
        assert_eq!(video.len(), 20);
        assert!(video.local_path.is_none());
        assert_eq!(
            video.display_path.as_deref(),
            Some("remote://dev/Users/me/demo.mov")
        );
        let path = video
            .source
            .file_path()
            .expect("temp file path")
            .to_path_buf();
        assert!(path.exists());
        assert_eq!(
            std::fs::read(&path).expect("saved bytes"),
            b"\0\0\0\x14ftypqt  \0\0\x02\0moov"
        );
        drop(video);
        assert!(!path.exists(), "temp file removed when video drops");
    }

    #[gpui::test]
    fn play_external_with_launcher_protects_remote_clip_during_async_handoff_and_refuses_non_video_paths(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().to_path_buf();

        let errors = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = errors.clone();
        let failed: Failed = Rc::new(move |reason, _| seen.borrow_mut().push(reason));
        let non_video = Video {
            source: VideoSource::LocalFile {
                path: root.join("evil.sh"),
                len: 10,
            },
            mime: "video/mp4",
            display_path: None,
            local_path: Some(root.join("evil.sh")),
        };
        cx.update(|cx| {
            play_external_with_launcher(
                non_video,
                Some(root.clone()),
                |_, _| async { panic!("non-video path must not invoke external launcher") },
                failed.clone(),
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(errors.borrow().len(), 1);
        assert!(errors.borrow()[0].contains("non-video path"));

        let mut first =
            RemoteClipWriter::create_with_budget(Some(&root), "video/mp4", 80, 120, false)
                .expect("first remote clip");
        let payload = [4u8; 80];
        first.write_chunk(&payload).expect("write first");
        let (first_file, len) = first.commit().expect("commit first");
        let first_path = first_file.path().to_path_buf();
        let remote_video = Video {
            source: VideoSource::TempFile {
                file: first_file,
                len,
            },
            mime: "video/mp4",
            display_path: Some("remote://linux/demo.mp4".into()),
            local_path: None,
        };

        let (release_tx, release_rx) = futures::channel::oneshot::channel::<()>();
        let (opened_tx, mut opened_rx) =
            futures::channel::oneshot::channel::<Result<Vec<u8>, String>>();
        cx.update(|cx| {
            play_external_with_launcher(
                remote_video,
                Some(root.clone()),
                move |path, cx| {
                    cx.spawn(async move |_| {
                        let _ = release_rx.await;
                        let bytes = std::fs::read(&path).map_err(|error| error.to_string());
                        let ok = bytes.is_ok();
                        let _ = opened_tx.send(bytes);
                        if ok {
                            Ok(())
                        } else {
                            Err("missing clip".to_owned())
                        }
                    })
                },
                failed.clone(),
                cx,
            );
        });
        cx.run_until_parked();

        assert!(
            RemoteClipWriter::create_with_budget(Some(&root), "video/mp4", 80, 120, false).is_err(),
            "second remote clip must be rejected while first clip awaits external launch"
        );
        assert!(first_path.exists());

        let _ = release_tx.send(());
        cx.run_until_parked();
        assert_eq!(
            opened_rx
                .try_recv()
                .expect("launcher completed")
                .expect("launcher sent bytes")
                .expect("clip remained readable during async handoff"),
            payload
        );
        assert_eq!(errors.borrow().len(), 1);

        let mut second =
            RemoteClipWriter::create_with_budget(Some(&root), "video/mp4", 80, 120, false)
                .expect("second remote clip succeeds after handoff completes");
        second.write_chunk(&[6u8; 80]).expect("write second");
        let (second_file, _) = second.commit().expect("commit second");
        assert!(!first_path.exists());
        drop(second_file);
    }
}

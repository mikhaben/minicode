use std::collections::hash_map::DefaultHasher;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use gpui::{App, AppContext, Global};
use minicode_app_client::rules::attachments::format_file_size;

use super::Video;

pub const CLIPS_FOLDER: &str = "inbox-videos";
pub const REMOTE_PREVIEW_DISK_BUDGET_BYTES: u64 = 256 * 1024 * 1024;
const REMOTE_SUBDIR: &str = "remote-previews";
const ROOT_LOCK_FILE: &str = ".budget.lock";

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

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with('.'))
}

fn is_part_file(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()) == Some("part")
}

fn part_filename(id: &str, reserved_bytes: u64, ext: &str) -> String {
    format!("{id}-{reserved_bytes}.{ext}.part")
}

fn parse_part_reserved(path: &Path) -> u64 {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return 0;
    };
    let Some(without_part) = name.strip_suffix(".part") else {
        return 0;
    };
    let Some((stem, _ext)) = without_part.rsplit_once('.') else {
        return 0;
    };
    let Some((_, reserved)) = stem.rsplit_once('-') else {
        return 0;
    };
    reserved.parse::<u64>().unwrap_or(0)
}

fn acquire_root_lock(dir: &Path) -> Result<File, String> {
    fs::create_dir_all(dir).map_err(|error| not_saved(dir, &error))?;
    let lock_path = dir.join(ROOT_LOCK_FILE);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(|error| not_saved(&lock_path, &error))?;
    file.lock().map_err(|error| not_saved(&lock_path, &error))?;
    Ok(file)
}

fn try_lock_path_exclusive(path: &Path) -> Result<Option<File>, std::io::Error> {
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn budget_full_error(needed: u64, budget: u64, in_use: u64) -> String {
    format!(
        "Preview cache is full: needs {} ({needed} bytes), exceeding the {} ({budget} bytes) limit while {} is held by active videos. Close an open video player and try again.",
        format_file_size(needed),
        format_file_size(budget),
        format_file_size(in_use),
    )
}

fn sweep_and_reserve_locked(dir: &Path, extra_bytes: u64, budget_bytes: u64) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|error| not_saved(dir, &error))?;
    let mut evictable: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut pinned_bytes: u64 = 0;
    let mut active_part_bytes: u64 = 0;
    let mut unused_bytes: u64 = 0;

    for entry in entries.flatten() {
        let path = entry.path();
        if is_hidden(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let size = meta.len();
        if is_part_file(&path) {
            match try_lock_path_exclusive(&path) {
                Ok(Some(_abandoned_lock)) => {
                    if fs::remove_file(&path).is_err() {
                        active_part_bytes = active_part_bytes.saturating_add(size);
                    }
                }
                Ok(None) | Err(_) => {
                    let accounted = size.max(parse_part_reserved(&path));
                    active_part_bytes = active_part_bytes.saturating_add(accounted);
                }
            }
            continue;
        }
        match try_lock_path_exclusive(&path) {
            Ok(Some(_unused_lock)) => {
                unused_bytes = unused_bytes.saturating_add(size);
                let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                evictable.push((path, size, modified));
            }
            Ok(None) | Err(_) => {
                pinned_bytes = pinned_bytes.saturating_add(size);
            }
        }
    }

    let in_use = pinned_bytes.saturating_add(active_part_bytes);
    let mut total = in_use
        .saturating_add(unused_bytes)
        .saturating_add(extra_bytes);

    if total > budget_bytes {
        evictable.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
        for (path, size, _) in evictable {
            if total <= budget_bytes {
                break;
            }
            if let Ok(Some(_lock)) = try_lock_path_exclusive(&path)
                && fs::remove_file(&path).is_ok()
            {
                total = total.saturating_sub(size);
            }
        }
    }

    if total > budget_bytes {
        return Err(budget_full_error(total, budget_bytes, in_use));
    }
    Ok(())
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

#[derive(Debug)]
pub struct TempVideoFile {
    dir: PathBuf,
    path: PathBuf,
    lease: Option<File>,
    delete_on_drop: bool,
}

impl TempVideoFile {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempVideoFile {
    fn drop(&mut self) {
        if self.delete_on_drop {
            let _root_lock = acquire_root_lock(&self.dir).ok();
            self.lease = None;
            if let Ok(Some(_exclusive)) = try_lock_path_exclusive(&self.path) {
                let _gone = fs::remove_file(&self.path);
            }
        } else {
            self.lease = None;
        }
    }
}

pub struct RemoteClipWriter {
    dir: PathBuf,
    id: String,
    ext: &'static str,
    part_path: PathBuf,
    final_path: PathBuf,
    file: Option<File>,
    written: u64,
    reserved: u64,
    budget_bytes: u64,
    delete_on_drop: bool,
}

impl RemoteClipWriter {
    pub fn create(
        cache_dir: Option<&Path>,
        mime: &str,
        expected_bytes: u64,
        delete_on_drop: bool,
    ) -> Result<Self, String> {
        Self::create_with_budget(
            cache_dir,
            mime,
            expected_bytes,
            REMOTE_PREVIEW_DISK_BUDGET_BYTES,
            delete_on_drop,
        )
    }

    pub(crate) fn create_with_budget(
        cache_dir: Option<&Path>,
        mime: &str,
        expected_bytes: u64,
        budget_bytes: u64,
        delete_on_drop: bool,
    ) -> Result<Self, String> {
        let dir = match cache_dir {
            Some(base) => base.join(REMOTE_SUBDIR),
            None => std::env::temp_dir()
                .join("minicode-video-previews")
                .join(REMOTE_SUBDIR),
        };
        let _root_lock = acquire_root_lock(&dir)?;
        sweep_and_reserve_locked(&dir, expected_bytes, budget_bytes)?;
        let id = uuid::Uuid::new_v4().to_string();
        let ext = extension(mime);
        let final_path = dir.join(format!("{id}.{ext}"));
        let part_path = dir.join(part_filename(&id, expected_bytes, ext));
        let file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&part_path)
            .map_err(|error| not_saved(&part_path, &error))?;
        file.lock().map_err(|error| not_saved(&part_path, &error))?;
        Ok(Self {
            dir,
            id,
            ext,
            part_path,
            final_path,
            file: Some(file),
            written: 0,
            reserved: expected_bytes,
            budget_bytes,
            delete_on_drop,
        })
    }

    pub fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), String> {
        let next_written = self.written.saturating_add(bytes.len() as u64);
        if next_written > self.reserved {
            let extra = next_written - self.reserved;
            let _root_lock = acquire_root_lock(&self.dir)?;
            sweep_and_reserve_locked(&self.dir, extra, self.budget_bytes)?;
            let next_part = self
                .dir
                .join(part_filename(&self.id, next_written, self.ext));
            fs::rename(&self.part_path, &next_part)
                .map_err(|error| not_saved(&next_part, &error))?;
            self.part_path = next_part;
            self.reserved = next_written;
        }
        let Some(file) = self.file.as_mut() else {
            return Err("Remote video writer is closed".to_owned());
        };
        file.write_all(bytes)
            .map_err(|error| not_saved(&self.part_path, &error))?;
        self.written = next_written;
        Ok(())
    }

    pub fn commit(mut self) -> Result<(Arc<TempVideoFile>, u64), String> {
        let Some(mut file) = self.file.take() else {
            return Err("Remote video writer is closed".to_owned());
        };
        file.flush()
            .map_err(|error| not_saved(&self.part_path, &error))?;
        let _root_lock = acquire_root_lock(&self.dir)?;
        fs::rename(&self.part_path, &self.final_path)
            .map_err(|error| not_saved(&self.final_path, &error))?;
        file.lock_shared()
            .map_err(|error| not_saved(&self.final_path, &error))?;
        let dir = self.dir.clone();
        let final_path = self.final_path.clone();
        let written = self.written;
        let delete_on_drop = self.delete_on_drop;
        self.part_path = PathBuf::new();
        Ok((
            Arc::new(TempVideoFile {
                dir,
                path: final_path,
                lease: Some(file),
                delete_on_drop,
            }),
            written,
        ))
    }
}

impl Drop for RemoteClipWriter {
    fn drop(&mut self) {
        if !self.part_path.as_os_str().is_empty() {
            let _root_lock = acquire_root_lock(&self.dir).ok();
            let _gone = fs::remove_file(&self.part_path);
        }
        self.file = None;
    }
}

fn cleanup_unused_remote_locked(remote_dir: &Path) {
    let Ok(entries) = fs::read_dir(remote_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if is_hidden(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if let Ok(Some(_lock)) = try_lock_path_exclusive(&path) {
            let _gone = fs::remove_file(&path);
        }
    }
}

pub(crate) fn cleanup_unused_on_quit(dir: &Path) {
    let remote_dir = dir.join(REMOTE_SUBDIR);
    if remote_dir.is_dir()
        && let Ok(_root_lock) = acquire_root_lock(&remote_dir)
    {
        cleanup_unused_remote_locked(&remote_dir);
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == remote_dir || is_hidden(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() {
            let _gone = fs::remove_file(&path);
        }
    }
    let _empty = fs::remove_dir(dir);
}

struct ClipsForgottenOnQuit;

impl Global for ClipsForgottenOnQuit {}

pub fn forget_on_quit(dir: PathBuf, cx: &mut App) {
    if cx.has_global::<ClipsForgottenOnQuit>() {
        return;
    }
    cx.set_global(ClipsForgottenOnQuit);
    cx.on_app_quit(move |_| {
        cleanup_unused_on_quit(&dir);
        async {}
    })
    .detach();
}

pub fn open_cached<F, Fut>(
    dir: PathBuf,
    video: Video,
    open: F,
    failed: impl FnOnce(String, &mut App) + 'static,
    cx: &mut App,
) where
    F: FnOnce(PathBuf, &mut App) -> Fut + 'static,
    Fut: Future<Output = Result<(), String>> + 'static,
{
    match video.source {
        super::VideoSource::LocalFile { path, .. } => {
            let launch = open(path, cx);
            cx.spawn(async move |cx| {
                if let Err(reason) = launch.await {
                    cx.update(|cx| failed(reason, cx));
                }
            })
            .detach();
        }
        super::VideoSource::TempFile { file, .. } => {
            forget_on_quit(dir, cx);
            let launch = open(file.path().to_path_buf(), cx);
            cx.spawn(async move |cx| {
                let outcome = launch.await;
                drop(file);
                if let Err(reason) = outcome {
                    cx.update(|cx| failed(reason, cx));
                }
            })
            .detach();
        }
        super::VideoSource::Memory(bytes) => {
            let mime = video.mime;
            forget_on_quit(dir.clone(), cx);
            let saved = cx.background_spawn(async move { cached_clip(&dir, &bytes, mime) });
            cx.spawn(async move |cx| match saved.await {
                Ok(path) => {
                    let launch = cx.update(|cx| open(path, cx));
                    if let Err(reason) = launch.await {
                        cx.update(|cx| failed(reason, cx));
                    }
                }
                Err(reason) => {
                    cx.update(|cx| failed(reason, cx));
                }
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    #[test]
    fn remote_clip_writer_sweeps_oldest_unused_files_past_budget_and_cleans_up_on_drop() {
        let dir = tempfile::tempdir().expect("temp dir");
        let remote_dir = dir.path().join(REMOTE_SUBDIR);
        fs::create_dir_all(&remote_dir).expect("remote dir");
        let old_a = remote_dir.join("a.mov");
        let old_b = remote_dir.join("b.mov");
        fs::write(&old_a, vec![1u8; 60]).expect("old a");
        fs::write(&old_b, vec![2u8; 60]).expect("old b");

        let mut writer = RemoteClipWriter::create_with_budget(
            Some(dir.path()),
            "video/quicktime",
            50,
            110,
            true,
        )
        .expect("evicts unused clip to fit");
        assert!(
            !(old_a.exists() && old_b.exists()),
            "sweeping removes older unused files to stay within budget"
        );
        writer.write_chunk(&[3u8; 50]).expect("write");
        let (temp, len) = writer.commit().expect("commit");
        assert_eq!(len, 50);
        let path = temp.path().to_path_buf();
        assert!(path.exists());
        assert_eq!(path.extension().and_then(|ext| ext.to_str()), Some("mov"));
        drop(temp);
        assert!(!path.exists(), "temp clip is deleted when dropped");
    }

    #[test]
    fn aborted_remote_clip_writer_deletes_partial_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut writer =
            RemoteClipWriter::create_with_budget(Some(dir.path()), "video/mp4", 16, 128, true)
                .expect("open");
        writer.write_chunk(b"partial").expect("write");
        let part = writer.part_path.clone();
        assert!(part.exists());
        drop(writer);
        assert!(!part.exists(), "aborted partial file must be deleted");
    }

    #[test]
    fn active_player_clip_survives_second_download_sweep_and_abandoned_parts_are_cleaned() {
        let dir = tempfile::tempdir().expect("temp dir");
        let remote_dir = dir.path().join(REMOTE_SUBDIR);
        fs::create_dir_all(&remote_dir).expect("remote dir");

        let stale_part = remote_dir.join("stale-crashed-64.mp4.part");
        fs::write(&stale_part, vec![9u8; 64]).expect("stale part");

        let mut first =
            RemoteClipWriter::create_with_budget(Some(dir.path()), "video/mp4", 80, 120, true)
                .expect("first");
        first.write_chunk(&[1u8; 80]).expect("write first");
        let (active_clip, _) = first.commit().expect("commit first");
        let active_path = active_clip.path().to_path_buf();
        assert!(active_path.exists());
        assert!(
            !stale_part.exists(),
            "abandoned unlocked .part file must be cleaned during reservation"
        );

        let err = match RemoteClipWriter::create_with_budget(
            Some(dir.path()),
            "video/mp4",
            60,
            120,
            true,
        ) {
            Ok(_) => panic!("second download past budget must fail while active clip is open"),
            Err(error) => error,
        };
        assert!(
            active_path.exists(),
            "sweep must never unlink a cached clip held by an active player"
        );
        assert!(
            err.contains("140 bytes")
                && err.contains("120 bytes")
                && err.contains("Close an open video player"),
            "full-cache rejection must name actual, limit, and recovery hint: {err}"
        );

        let mut fits =
            RemoteClipWriter::create_with_budget(Some(dir.path()), "video/mp4", 40, 120, false)
                .expect("fits alongside active clip");
        fits.write_chunk(&[2u8; 40]).expect("write second");
        let (second_clip, _) = fits.commit().expect("commit second");
        let second_path = second_clip.path().to_path_buf();
        drop(second_clip);
        assert!(
            second_path.exists(),
            "non-delete-on-drop clip remains on disk after drop"
        );

        let mut third =
            RemoteClipWriter::create_with_budget(Some(dir.path()), "video/mp4", 40, 120, true)
                .expect("evicts unused second clip while preserving active first clip");
        third.write_chunk(&[3u8; 40]).expect("write third");
        let (third_clip, _) = third.commit().expect("commit third");
        assert!(
            active_path.exists(),
            "active player clip must survive eviction of unused clip"
        );
        assert!(
            !second_path.exists(),
            "unused clip is evicted before rejecting"
        );
        drop(third_clip);
        drop(active_clip);
        assert!(!active_path.exists());

        let recovered =
            RemoteClipWriter::create_with_budget(Some(dir.path()), "video/mp4", 100, 120, true)
                .expect("closing active player frees budget for new clip");
        drop(recovered);
    }

    #[test]
    fn concurrent_writers_count_active_part_reservations_and_cannot_exceed_budget() {
        let dir = tempfile::tempdir().expect("temp dir");
        let base = dir.path().to_path_buf();

        let mut writer_a =
            RemoteClipWriter::create_with_budget(Some(&base), "video/mp4", 70, 100, true)
                .expect("writer A reserves 70/100");
        let part_a = writer_a.part_path.clone();

        let base_b = base.clone();
        let err = thread::spawn(move || {
            RemoteClipWriter::create_with_budget(Some(&base_b), "video/mp4", 40, 100, true)
                .err()
                .expect("writer B (40) must not exceed 100 while writer A holds 70")
        })
        .join()
        .expect("thread");
        assert!(
            err.contains("110 bytes") && err.contains("100 bytes"),
            "concurrent overrun error reports actual+limit: {err}"
        );
        assert!(
            part_a.exists(),
            "active writer A .part file must never be deleted by concurrent writer B"
        );

        writer_a.write_chunk(&[5u8; 70]).expect("write A");
        let grow_err = writer_a
            .write_chunk(&[5u8; 31])
            .expect_err("growing past total budget fails cleanly");
        assert!(
            grow_err.contains("101 bytes") && grow_err.contains("100 bytes"),
            "chunk growth over budget reports actual+limit: {grow_err}"
        );
        drop(writer_a);

        let writer_after =
            RemoteClipWriter::create_with_budget(Some(&base), "video/mp4", 90, 100, true)
                .expect("aborted writer A releases reservation immediately");
        drop(writer_after);
    }

    #[test]
    fn quit_cleanup_preserves_active_leases_and_root_lock_while_cleaning_unused_files() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let remote_dir = root.join(REMOTE_SUBDIR);

        let local_cached = cached_clip(root, b"\0\0\0\x18ftypisom", "video/mp4").expect("cached");
        assert!(local_cached.exists());

        let mut active_player =
            RemoteClipWriter::create_with_budget(Some(root), "video/mp4", 32, 256, false)
                .expect("active player clip");
        active_player.write_chunk(&[1u8; 32]).expect("write");
        let (active_clip, _) = active_player.commit().expect("commit");
        let active_path = active_clip.path().to_path_buf();

        let mut unused_writer =
            RemoteClipWriter::create_with_budget(Some(root), "video/mp4", 32, 256, false)
                .expect("unused clip");
        unused_writer.write_chunk(&[2u8; 32]).expect("write");
        let (unused_clip, _) = unused_writer.commit().expect("commit");
        let unused_path = unused_clip.path().to_path_buf();
        drop(unused_clip);

        let active_writer =
            RemoteClipWriter::create_with_budget(Some(root), "video/mp4", 32, 256, true)
                .expect("active writer");
        let active_part = active_writer.part_path.clone();

        let abandoned_part = remote_dir.join("abandoned-16.mp4.part");
        fs::write(&abandoned_part, [9u8; 16]).expect("abandoned part");

        cleanup_unused_on_quit(root);

        assert!(
            !local_cached.exists(),
            "unused top-level cached clip is removed on quit"
        );
        assert!(
            !unused_path.exists(),
            "unused remote preview clip is removed on quit"
        );
        assert!(
            !abandoned_part.exists(),
            "abandoned .part file is removed on quit"
        );
        assert!(
            active_path.exists(),
            "active player lease survives another process quitting"
        );
        assert!(
            active_part.exists(),
            "active writer .part survives another process quitting"
        );
        assert!(
            remote_dir.join(ROOT_LOCK_FILE).exists(),
            "root budget lock file is never removed on quit"
        );

        drop(active_writer);
        drop(active_clip);
    }

    #[gpui::test]
    fn external_launch_retains_remote_clip_lease_until_handoff_completes(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().to_path_buf();
        let mut first =
            RemoteClipWriter::create_with_budget(Some(&root), "video/mp4", 80, 120, false)
                .expect("first remote clip");
        let payload = [7u8; 80];
        first.write_chunk(&payload).expect("write first");
        let (first_file, len) = first.commit().expect("commit first");
        let first_path = first_file.path().to_path_buf();
        let video = Video {
            source: crate::video_player::VideoSource::TempFile {
                file: first_file,
                len,
            },
            mime: "video/mp4",
            display_path: Some("remote://linux/clip1.mp4".into()),
            local_path: None,
        };

        let (release_tx, release_rx) = futures::channel::oneshot::channel::<()>();
        let (opened_tx, mut opened_rx) =
            futures::channel::oneshot::channel::<Result<Vec<u8>, String>>();
        cx.update(|cx| {
            open_cached(
                root.clone(),
                video,
                move |path, cx| {
                    cx.spawn(async move |_| {
                        let _ = release_rx.await;
                        let bytes = fs::read(&path).map_err(|error| error.to_string());
                        let ok = bytes.is_ok();
                        let _ = opened_tx.send(bytes);
                        if ok {
                            Ok(())
                        } else {
                            Err("missing clip".to_owned())
                        }
                    })
                },
                |reason, _| panic!("unexpected open_cached failure: {reason}"),
                cx,
            );
        });
        cx.run_until_parked();

        let second_err = match RemoteClipWriter::create_with_budget(
            Some(&root),
            "video/mp4",
            80,
            120,
            false,
        ) {
            Ok(_) => {
                panic!(
                    "second remote clip must not evict first clip while external launch is pending"
                )
            }
            Err(error) => error,
        };
        assert!(
            second_err.contains("160 bytes")
                && second_err.contains("120 bytes")
                && second_err.contains("Close an open video player"),
            "unexpected budget error: {second_err}"
        );
        assert!(
            first_path.exists(),
            "first clip must survive sweep while waiting on external launch"
        );

        let mut fits =
            RemoteClipWriter::create_with_budget(Some(&root), "video/mp4", 40, 120, false)
                .expect("clip within remaining budget fits alongside pending launch");
        fits.write_chunk(&[2u8; 40]).expect("write smaller clip");
        let (smaller_clip, _) = fits.commit().expect("commit smaller clip");
        drop(smaller_clip);

        cleanup_unused_on_quit(&root);
        assert!(
            first_path.exists(),
            "quit cleanup must not unlink a clip with a pending external launch lease"
        );

        let _ = release_tx.send(());
        cx.run_until_parked();
        let read_bytes = opened_rx
            .try_recv()
            .expect("launcher finished")
            .expect("launcher sent outcome")
            .expect("external launcher must read intact clip bytes");
        assert_eq!(read_bytes, payload);
        assert!(
            first_path.exists(),
            "non-delete-on-drop clip stays on disk after launch handoff completes"
        );

        let mut after_handoff =
            RemoteClipWriter::create_with_budget(Some(&root), "video/mp4", 80, 120, false)
                .expect("released external launch lease allows bounded eviction on later download");
        after_handoff.write_chunk(&[9u8; 80]).expect("write second");
        let (second_clip, _) = after_handoff.commit().expect("commit second");
        assert!(
            !first_path.exists(),
            "first clip is evicted once its handoff lease completes"
        );
        drop(second_clip);
    }

    #[gpui::test]
    fn external_launch_failure_reports_error_and_releases_lease(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().to_path_buf();
        let mut first =
            RemoteClipWriter::create_with_budget(Some(&root), "video/mp4", 80, 120, false)
                .expect("first remote clip");
        first.write_chunk(&[3u8; 80]).expect("write first");
        let (first_file, len) = first.commit().expect("commit first");
        let video = Video {
            source: crate::video_player::VideoSource::TempFile {
                file: first_file,
                len,
            },
            mime: "video/mp4",
            display_path: Some("remote://linux/fail.mp4".into()),
            local_path: None,
        };

        let (release_tx, release_rx) = futures::channel::oneshot::channel::<()>();
        let failures = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = failures.clone();
        cx.update(|cx| {
            open_cached(
                root.clone(),
                video,
                move |_path, cx| {
                    cx.spawn(async move |_| {
                        let _ = release_rx.await;
                        Err("xdg-open exited with status 1".to_owned())
                    })
                },
                move |reason, _| seen.borrow_mut().push(reason),
                cx,
            );
        });
        cx.run_until_parked();

        assert!(
            RemoteClipWriter::create_with_budget(Some(&root), "video/mp4", 80, 120, false).is_err(),
            "lease stays held until failed launcher resolves"
        );

        let _ = release_tx.send(());
        cx.run_until_parked();
        assert_eq!(
            failures.borrow().as_slice(),
            &["xdg-open exited with status 1".to_owned()]
        );

        let recovered =
            RemoteClipWriter::create_with_budget(Some(&root), "video/mp4", 80, 120, false)
                .expect("failed external launch releases lease for future downloads");
        drop(recovered);
    }
}

use std::collections::hash_map::DefaultHasher;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use gpui::{App, AppContext, Global};

use super::Video;

pub const CLIPS_FOLDER: &str = "inbox-videos";
pub const REMOTE_PREVIEW_DISK_BUDGET_BYTES: u64 = 256 * 1024 * 1024;
const REMOTE_SUBDIR: &str = "remote-previews";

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

#[derive(Debug)]
pub struct TempVideoFile {
    path: PathBuf,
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
            let _gone = fs::remove_file(&self.path);
        }
    }
}

pub struct RemoteClipWriter {
    part_path: PathBuf,
    final_path: PathBuf,
    file: Option<File>,
    written: u64,
    delete_on_drop: bool,
}

impl RemoteClipWriter {
    pub fn create(
        cache_dir: Option<&Path>,
        mime: &str,
        expected_bytes: u64,
        delete_on_drop: bool,
    ) -> Result<Self, String> {
        let dir = match cache_dir {
            Some(base) => base.join(REMOTE_SUBDIR),
            None => std::env::temp_dir()
                .join("minicode-video-previews")
                .join(REMOTE_SUBDIR),
        };
        fs::create_dir_all(&dir).map_err(|error| not_saved(&dir, &error))?;
        sweep_budget(&dir, expected_bytes, REMOTE_PREVIEW_DISK_BUDGET_BYTES);
        let id = uuid::Uuid::new_v4();
        let ext = extension(mime);
        let final_path = dir.join(format!("{id}.{ext}"));
        let part_path = dir.join(format!("{id}.{ext}.part"));
        let file = File::create(&part_path).map_err(|error| not_saved(&part_path, &error))?;
        Ok(Self {
            part_path,
            final_path,
            file: Some(file),
            written: 0,
            delete_on_drop,
        })
    }

    pub fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), String> {
        let Some(file) = self.file.as_mut() else {
            return Err("Remote video writer is closed".to_owned());
        };
        file.write_all(bytes)
            .map_err(|error| not_saved(&self.part_path, &error))?;
        self.written = self.written.saturating_add(bytes.len() as u64);
        Ok(())
    }

    pub fn commit(mut self) -> Result<(Arc<TempVideoFile>, u64), String> {
        if let Some(mut file) = self.file.take() {
            file.flush()
                .map_err(|error| not_saved(&self.part_path, &error))?;
        }
        fs::rename(&self.part_path, &self.final_path)
            .map_err(|error| not_saved(&self.final_path, &error))?;
        let final_path = self.final_path.clone();
        let written = self.written;
        let delete_on_drop = self.delete_on_drop;
        self.part_path = PathBuf::new();
        Ok((
            Arc::new(TempVideoFile {
                path: final_path,
                delete_on_drop,
            }),
            written,
        ))
    }
}

impl Drop for RemoteClipWriter {
    fn drop(&mut self) {
        self.file = None;
        if !self.part_path.as_os_str().is_empty() {
            let _gone = fs::remove_file(&self.part_path);
        }
    }
}

fn sweep_budget(dir: &Path, reserve_bytes: u64, budget_bytes: u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total = reserve_bytes;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) == Some("part") {
            continue;
        }
        let size = meta.len();
        total = total.saturating_add(size);
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        files.push((path, size, modified));
    }
    if total <= budget_bytes {
        return;
    }
    files.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
    for (path, size, _) in files {
        if total <= budget_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

struct ClipsForgottenOnQuit;

impl Global for ClipsForgottenOnQuit {}

pub fn forget_on_quit(dir: PathBuf, cx: &mut App) {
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
    match &video.source {
        super::VideoSource::LocalFile { path, .. } => {
            open(path, cx);
            return;
        }
        super::VideoSource::TempFile { file, .. } => {
            forget_on_quit(dir, cx);
            open(file.path(), cx);
            return;
        }
        super::VideoSource::Memory(_) => {}
    }
    let super::VideoSource::Memory(bytes) = &video.source else {
        return;
    };
    let bytes = bytes.clone();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_clip_writer_sweeps_oldest_files_past_budget_and_cleans_up_on_drop() {
        let dir = tempfile::tempdir().expect("temp dir");
        let remote_dir = dir.path().join(REMOTE_SUBDIR);
        fs::create_dir_all(&remote_dir).expect("remote dir");
        let old_a = remote_dir.join("a.mov");
        let old_b = remote_dir.join("b.mov");
        fs::write(&old_a, vec![1u8; 60]).expect("old a");
        fs::write(&old_b, vec![2u8; 60]).expect("old b");
        sweep_budget(&remote_dir, 50, 110);
        assert!(
            !(old_a.exists() && old_b.exists()),
            "sweeping removes older files to stay within budget"
        );

        let mut writer =
            RemoteClipWriter::create(Some(dir.path()), "video/quicktime", 16, true).expect("open");
        writer.write_chunk(b"0123456789abcdef").expect("write");
        let (temp, len) = writer.commit().expect("commit");
        assert_eq!(len, 16);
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
            RemoteClipWriter::create(Some(dir.path()), "video/mp4", 16, true).expect("open");
        writer.write_chunk(b"partial").expect("write");
        let part = writer.part_path.clone();
        assert!(part.exists());
        drop(writer);
        assert!(!part.exists(), "aborted partial file must be deleted");
    }
}

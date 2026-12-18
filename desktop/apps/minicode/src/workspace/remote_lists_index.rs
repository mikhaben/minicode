use std::collections::HashMap;
use std::hash::{DefaultHasher, Hasher};
use std::io::Write;
#[cfg(target_os = "macos")]
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use gpui::Global;

use crate::device::WriteFailure;

pub(super) const INITIAL_ENCODE_CAPACITY: usize = 4_096;
const ENCODE_HEADROOM: usize = 1_024;
#[cfg(target_os = "macos")]
const CLONE_PATCH_MIN_BYTES: usize = 16 * 1024;
#[cfg(target_os = "macos")]
const CLONE_PATCH_CHUNK: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::workspace) struct Fingerprint {
    a: u64,
    b: u64,
    len: usize,
}

pub(in crate::workspace) fn fingerprint(bytes: &[u8]) -> Fingerprint {
    let mut first = DefaultHasher::new();
    first.write(bytes);
    let mut second = DefaultHasher::new();
    second.write_u8(0xff);
    second.write(bytes);
    Fingerprint {
        a: first.finish(),
        b: second.finish(),
        len: bytes.len(),
    }
}

pub(super) struct HashingWriter {
    bytes: Vec<u8>,
    first: DefaultHasher,
    second: DefaultHasher,
}

impl HashingWriter {
    pub(super) fn with_capacity(capacity: usize) -> Self {
        let mut second = DefaultHasher::new();
        second.write_u8(0xff);
        Self {
            bytes: Vec::with_capacity(capacity),
            first: DefaultHasher::new(),
            second,
        }
    }

    pub(super) fn finish(self) -> (Vec<u8>, Fingerprint) {
        let fp = Fingerprint {
            a: self.first.finish(),
            b: self.second.finish(),
            len: self.bytes.len(),
        };
        (self.bytes, fp)
    }
}

impl Write for HashingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(buf);
        self.first.write(buf);
        self.second.write(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Default)]
struct PathState {
    last_written: Option<Fingerprint>,
    last_len: usize,
    in_flight: Option<u64>,
}

pub(super) enum SlotClaim {
    DeferOtherInFlight,
    Claimed {
        write_id: u64,
        last_written: Option<Fingerprint>,
        capacity: usize,
    },
}

#[derive(Default)]
pub(in crate::workspace) struct SavedListsIndex {
    next_id: u64,
    paths: HashMap<PathBuf, PathState>,
}

impl Global for SavedListsIndex {}

impl SavedListsIndex {
    pub(in crate::workspace) fn note_read(&mut self, path: PathBuf, fp: Fingerprint) {
        let entry = self.paths.entry(path).or_default();
        if entry.last_written.is_none() && entry.in_flight.is_none() {
            entry.last_written = Some(fp);
            entry.last_len = fp.len;
        }
    }

    pub(super) fn claim_slot(&mut self, path: PathBuf) -> SlotClaim {
        if let Some(state) = self.paths.get(&path)
            && state.in_flight.is_some()
        {
            return SlotClaim::DeferOtherInFlight;
        }
        self.next_id = self.next_id.wrapping_add(1);
        let write_id = self.next_id;
        let entry = self.paths.entry(path).or_default();
        entry.in_flight = Some(write_id);
        let capacity = if entry.last_len > 0 {
            entry.last_len.saturating_add(ENCODE_HEADROOM)
        } else {
            INITIAL_ENCODE_CAPACITY
        };
        SlotClaim::Claimed {
            write_id,
            last_written: entry.last_written,
            capacity,
        }
    }

    pub(super) fn finish_write(
        &mut self,
        path: &Path,
        write_id: u64,
        fp: Option<Fingerprint>,
        ok: bool,
    ) -> bool {
        let Some(entry) = self.paths.get_mut(path) else {
            return false;
        };
        if entry.in_flight != Some(write_id) {
            return false;
        }
        entry.in_flight = None;
        if ok && let Some(fp) = fp {
            entry.last_written = Some(fp);
            entry.last_len = fp.len;
        } else if !ok {
            entry.last_written = None;
        }
        true
    }

    pub(super) fn forget(&mut self, path: &Path) {
        self.paths.remove(path);
    }

    #[cfg(test)]
    pub(super) fn has_entry(&self, path: &Path) -> bool {
        self.paths.contains_key(path)
    }

    #[cfg(test)]
    pub(super) fn has_in_flight(&self, path: &Path) -> bool {
        self.paths
            .get(path)
            .is_some_and(|state| state.in_flight.is_some())
    }
}

#[cfg(target_os = "macos")]
enum PatchPlan {
    Fallback,
    Unchanged,
    Patched(usize),
}

#[cfg(target_os = "macos")]
fn try_clone_patch_temp(
    path: &Path,
    temporary: &Path,
    text: &[u8],
) -> Result<PatchPlan, std::io::Error> {
    if text.len() < CLONE_PATCH_MIN_BYTES {
        return Ok(PatchPlan::Fallback);
    }
    if !std::fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.len() >= CLONE_PATCH_MIN_BYTES as u64)
    {
        return Ok(PatchPlan::Fallback);
    }
    std::fs::copy(path, temporary)?;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(temporary)?;
    let old_len = file.metadata()?.len() as usize;
    let mut buf = [0u8; CLONE_PATCH_CHUNK];
    let mut offset = 0usize;
    let mut file_pos = 0usize;
    let mut patched_bytes = 0usize;
    while offset < text.len() {
        let end = (offset + CLONE_PATCH_CHUNK).min(text.len());
        let want = &text[offset..end];
        if offset < old_len {
            let to_read = (old_len - offset).min(want.len());
            if file_pos != offset {
                file.seek(SeekFrom::Start(offset as u64))?;
                file_pos = offset;
            }
            file.read_exact(&mut buf[..to_read])?;
            file_pos += to_read;
            let existing = &buf[..to_read];
            if existing == want {
                offset = end;
                continue;
            }
            let first_diff = existing
                .iter()
                .zip(want.iter())
                .position(|(a, b)| a != b)
                .unwrap_or(to_read);
            let last_diff = if to_read == want.len() {
                existing
                    .iter()
                    .zip(want.iter())
                    .rposition(|(a, b)| a != b)
                    .map_or(want.len(), |pos| pos + 1)
            } else {
                want.len()
            };
            let write_start = offset + first_diff;
            file.seek(SeekFrom::Start(write_start as u64))?;
            file.write_all(&want[first_diff..last_diff])?;
            file_pos = offset + last_diff;
            patched_bytes += last_diff - first_diff;
        } else {
            if file_pos != offset {
                file.seek(SeekFrom::Start(offset as u64))?;
                file_pos = offset;
            }
            file.write_all(want)?;
            file_pos += want.len();
            patched_bytes += want.len();
        }
        offset = end;
    }
    let truncated = old_len > text.len();
    if truncated {
        file.set_len(text.len() as u64)?;
    }
    drop(file);
    if patched_bytes == 0 && !truncated {
        return Ok(PatchPlan::Unchanged);
    }
    Ok(PatchPlan::Patched(patched_bytes))
}

fn write_full(
    directory: &Path,
    path: &Path,
    temporary: &Path,
    text: &[u8],
) -> Result<usize, WriteFailure> {
    let first = std::fs::write(temporary, text);
    let wrote = match first {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(directory)?;
            std::fs::write(temporary, text)
        }
        Err(error) => Err(error),
    };
    let written = wrote.and_then(|()| std::fs::rename(temporary, path));
    if let Err(error) = written {
        let _ = std::fs::remove_file(temporary);
        return Err(error.into());
    }
    Ok(text.len())
}

pub(super) fn write_bytes(
    directory: &Path,
    path: &Path,
    text: &[u8],
) -> Result<usize, WriteFailure> {
    let temporary = path.with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4()));
    #[cfg(target_os = "macos")]
    match try_clone_patch_temp(path, &temporary, text) {
        Ok(PatchPlan::Unchanged) => {
            let _ = std::fs::remove_file(&temporary);
            return Ok(0);
        }
        Ok(PatchPlan::Patched(patched)) => {
            if let Err(error) = std::fs::rename(&temporary, path) {
                let _ = std::fs::remove_file(&temporary);
                return Err(error.into());
            }
            return Ok(patched);
        }
        Ok(PatchPlan::Fallback) => {}
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded
            ) =>
        {
            let _ = std::fs::remove_file(&temporary);
            return Err(error.into());
        }
        Err(_) => {
            let _ = std::fs::remove_file(&temporary);
        }
    }
    write_full(directory, path, &temporary, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashing_writer_matches_full_slice_fingerprint() {
        let payload = b"synthetic-saved-lists-payload-across-multiple-chunk-boundaries-0123456789";
        let mut writer = HashingWriter::with_capacity(16);
        for chunk in payload.chunks(7) {
            writer.write_all(chunk).expect("write chunk");
        }
        let (written, fp) = writer.finish();
        assert_eq!(written, payload);
        assert_eq!(fp, fingerprint(payload));
    }

    #[test]
    fn clone_patch_write_produces_byte_identical_files_across_same_len_grow_shrink_and_symlink_fallback()
     {
        let root = tempfile::tempdir().expect("scratch");
        let dir = root.path().join("remote-lists");
        let path = dir.join(".local.json");
        let make = |rev: u64, count: usize| -> Vec<u8> {
            let mut out = Vec::with_capacity(count * 512);
            out.extend_from_slice(br#"{"version":1,"rows":["#);
            for i in 0..count {
                if i > 0 {
                    out.push(b',');
                }
                let r = if i == 0 { rev } else { 1 };
                let row = format!(
                    r#"{{"id":"s-{i:03}","revision":{r},"updatedAt":{},"title":"synthetic-session-row-padding-for-realistic-size-{i:03}"}}"#,
                    1_765_500_000_000_i64 + (r as i64) * 1_000
                );
                out.extend_from_slice(row.as_bytes());
            }
            out.extend_from_slice(b"]}");
            out
        };

        let base = make(100, 400);
        assert!(base.len() > 32 * 1024);
        write_bytes(&dir, &path, &base).expect("initial write");
        assert_eq!(std::fs::read(&path).expect("read"), base);

        let same_len = make(101, 400);
        assert_eq!(same_len.len(), base.len());
        let patched = write_bytes(&dir, &path, &same_len).expect("same-len patch");
        assert_eq!(std::fs::read(&path).expect("read"), same_len);
        #[cfg(target_os = "macos")]
        assert!(
            patched < 256,
            "same-length update must patch only differing bytes, patched {patched} of {}",
            same_len.len()
        );
        let _ = patched;

        let unchanged = write_bytes(&dir, &path, &same_len).expect("unchanged");
        #[cfg(target_os = "macos")]
        assert_eq!(unchanged, 0);
        let _ = unchanged;

        let grown = make(102, 460);
        assert!(grown.len() > same_len.len());
        write_bytes(&dir, &path, &grown).expect("grow");
        assert_eq!(std::fs::read(&path).expect("read"), grown);

        let shrunk = make(103, 300);
        assert!(shrunk.len() < grown.len());
        write_bytes(&dir, &path, &shrunk).expect("shrink");
        assert_eq!(std::fs::read(&path).expect("read"), shrunk);

        let target = root.path().join("outside-target.json");
        std::fs::write(&target, &base).expect("target");
        let link = dir.join("symlink.json");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        write_bytes(&dir, &link, &same_len).expect("replace symlink atomically");
        assert!(
            !std::fs::symlink_metadata(&link)
                .expect("meta")
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(&link).expect("link"), same_len);
        assert_eq!(
            std::fs::read(&target).expect("outside target untouched"),
            base
        );
        assert_eq!(
            std::fs::read_dir(&dir).expect("dir").count(),
            2,
            "no temporary files left behind"
        );
    }
}

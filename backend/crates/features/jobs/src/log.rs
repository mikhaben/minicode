use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::policy::{LOG_SEGMENT_BYTES, LOG_TAIL_CAP_BYTES};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct LogMeta {
    base_offset: u64,
    seg0_len: u64,
    seg1_len: u64,
    #[serde(default)]
    generation: u64,
}

impl LogMeta {
    fn total_bytes(&self) -> u64 {
        self.base_offset + self.seg0_len + self.seg1_len
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogSlice {
    pub offset: u64,
    pub dropped_before: u64,
    pub bytes: Vec<u8>,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogTail {
    pub text: String,
    pub dropped_before: u64,
    pub truncated: bool,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogAppend {
    Stored { total_bytes: u64 },
    Gap { total_bytes: u64 },
}

pub struct JobLog {
    dir: PathBuf,
    segment_limit: u64,
}

impl JobLog {
    pub fn open(dir: PathBuf) -> io::Result<JobLog> {
        Self::with_limit(dir, LOG_SEGMENT_BYTES)
    }

    pub fn with_limit(dir: PathBuf, segment_limit: u64) -> io::Result<JobLog> {
        fs::create_dir_all(&dir)?;
        Ok(JobLog {
            dir,
            segment_limit: segment_limit.max(1),
        })
    }

    fn meta_path(&self) -> PathBuf {
        self.dir.join("meta.json")
    }

    fn seg0_path(&self) -> PathBuf {
        self.dir.join("seg-0.log")
    }

    fn seg1_path(&self) -> PathBuf {
        self.dir.join("seg-1.log")
    }

    fn load_meta(&self) -> io::Result<LogMeta> {
        match fs::read_to_string(self.meta_path()) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(LogMeta::default()),
            Err(err) => Err(err),
        }
    }

    fn save_meta(&self, meta: &LogMeta) -> io::Result<()> {
        let encoded = serde_json::to_string(meta)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let tmp = self.dir.join("meta.json.tmp");
        fs::write(&tmp, encoded)?;
        fs::rename(&tmp, self.meta_path())
    }

    pub fn total_bytes(&self) -> io::Result<u64> {
        Ok(self.load_meta()?.total_bytes())
    }

    pub fn append_at(&self, offset: u64, data: &[u8]) -> io::Result<LogAppend> {
        let total_bytes = self.total_bytes()?;
        let Some(stored) = total_bytes.checked_sub(offset) else {
            return Ok(LogAppend::Gap { total_bytes });
        };
        let stored = usize::try_from(stored).map_or(data.len(), |known| known.min(data.len()));
        let total_bytes = self.append(&data[stored..])?;
        Ok(LogAppend::Stored { total_bytes })
    }

    pub fn append(&self, mut data: &[u8]) -> io::Result<u64> {
        if data.is_empty() {
            return self.total_bytes();
        }
        let mut meta = self.load_meta()?;
        while !data.is_empty() {
            if meta.seg1_len >= self.segment_limit {
                self.rotate(&mut meta)?;
            }
            let room = (self.segment_limit - meta.seg1_len) as usize;
            let take = data.len().min(room);
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.seg1_path())?;
            file.set_len(meta.seg1_len)?;
            file.write_all(&data[..take])?;
            meta.seg1_len += take as u64;
            data = &data[take..];
        }
        self.save_meta(&meta)?;
        Ok(meta.total_bytes())
    }

    pub fn record_remote_dropped(&self, dropped: u64) -> io::Result<u64> {
        if dropped == 0 {
            return self.total_bytes();
        }
        let mut meta = self.load_meta()?;
        meta.base_offset = meta.base_offset.saturating_add(dropped);
        meta.generation = meta.generation.saturating_add(1);
        self.save_meta(&meta)?;
        Ok(meta.total_bytes())
    }

    pub fn truncate_to(&self, target_total: u64) -> io::Result<()> {
        let mut meta = self.load_meta()?;
        if meta.total_bytes() <= target_total {
            return Ok(());
        }
        let seg1_start = meta.base_offset + meta.seg0_len;
        if target_total >= seg1_start {
            let keep = target_total - seg1_start;
            let seg1 = self.seg1_path();
            if seg1.exists() {
                let file = OpenOptions::new().write(true).open(&seg1)?;
                file.set_len(keep)?;
            }
            meta.seg1_len = keep;
        } else if target_total >= meta.base_offset {
            let keep = target_total - meta.base_offset;
            let seg1 = self.seg1_path();
            if seg1.exists() {
                let _ = fs::remove_file(&seg1);
            }
            meta.seg1_len = 0;
            let seg0 = self.seg0_path();
            if seg0.exists() {
                let file = OpenOptions::new().write(true).open(&seg0)?;
                file.set_len(keep)?;
            }
            meta.seg0_len = keep;
        } else {
            let _ = fs::remove_file(self.seg0_path());
            let _ = fs::remove_file(self.seg1_path());
            meta.base_offset = target_total;
            meta.seg0_len = 0;
            meta.seg1_len = 0;
        }
        meta.generation = meta.generation.saturating_add(1);
        self.save_meta(&meta)
    }

    fn rotate(&self, meta: &mut LogMeta) -> io::Result<()> {
        meta.base_offset += meta.seg0_len;
        let seg0 = self.seg0_path();
        let seg1 = self.seg1_path();
        if seg0.exists() {
            let _ = fs::remove_file(&seg0);
        }
        if seg1.exists() {
            fs::rename(&seg1, &seg0)?;
        }
        meta.seg0_len = meta.seg1_len;
        meta.seg1_len = 0;
        meta.generation = meta.generation.saturating_add(1);
        self.save_meta(meta)
    }

    pub fn read_from(&self, requested_offset: u64, max_bytes: usize) -> io::Result<LogSlice> {
        for _attempt in 0..4 {
            let meta = self.load_meta()?;
            let total_bytes = meta.total_bytes();
            let (actual_offset, dropped_before) = if requested_offset < meta.base_offset {
                (meta.base_offset, meta.base_offset - requested_offset)
            } else {
                (requested_offset.min(total_bytes), 0)
            };
            let mut out = Vec::new();
            let mut cursor = actual_offset;
            let seg1_start = meta.base_offset + meta.seg0_len;
            let read_res: io::Result<()> = (|| {
                if cursor < seg1_start && out.len() < max_bytes {
                    let rel = cursor - meta.base_offset;
                    let take = ((seg1_start - cursor) as usize).min(max_bytes - out.len());
                    read_range(&self.seg0_path(), rel, take, &mut out)?;
                    cursor += take as u64;
                }
                if cursor >= seg1_start && cursor < total_bytes && out.len() < max_bytes {
                    let rel = cursor - seg1_start;
                    let take = ((total_bytes - cursor) as usize).min(max_bytes - out.len());
                    read_range(&self.seg1_path(), rel, take, &mut out)?;
                }
                Ok(())
            })();
            let after = self.load_meta()?;
            if read_res.is_ok() && after.generation == meta.generation {
                return Ok(LogSlice {
                    offset: actual_offset,
                    dropped_before,
                    bytes: out,
                    total_bytes,
                });
            }
            if let Err(error) = read_res
                && after.generation == meta.generation
            {
                return Err(error);
            }
        }
        let meta = self.load_meta()?;
        let total_bytes = meta.total_bytes();
        let (actual_offset, dropped_before) = if requested_offset < meta.base_offset {
            (meta.base_offset, meta.base_offset - requested_offset)
        } else {
            (requested_offset.min(total_bytes), 0)
        };
        Ok(LogSlice {
            offset: actual_offset,
            dropped_before,
            bytes: Vec::new(),
            total_bytes,
        })
    }

    pub fn read_tail(&self, tail_lines: usize, max_bytes: usize) -> io::Result<LogTail> {
        let cap = max_bytes.min(LOG_TAIL_CAP_BYTES);
        let meta = self.load_meta()?;
        let total = meta.total_bytes();
        let start = total.saturating_sub(cap as u64).max(meta.base_offset);
        let slice = self.read_from(start, cap)?;
        let raw = String::from_utf8_lossy(&slice.bytes);
        let lines: Vec<&str> = raw.lines().collect();
        let omitted_lines = tail_lines > 0 && lines.len() > tail_lines;
        let selected = if omitted_lines {
            lines[lines.len() - tail_lines..].join("\n")
        } else {
            raw.into_owned()
        };
        let truncated = omitted_lines || start > meta.base_offset || slice.dropped_before > 0;
        Ok(LogTail {
            text: selected,
            dropped_before: meta.base_offset,
            truncated,
            total_bytes: total,
        })
    }
}

fn read_range(path: &Path, start: u64, len: usize, out: &mut Vec<u8>) -> io::Result<()> {
    if len == 0 {
        return Ok(());
    }
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0_u8; len];
    let mut read_total = 0;
    while read_total < len {
        match file.read(&mut buf[read_total..]) {
            Ok(0) => break,
            Ok(n) => read_total += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    buf.truncate(read_total);
    out.extend_from_slice(&buf);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_limit_reports_a_partial_tail_even_below_the_byte_cap() {
        let dir = tempfile::tempdir().unwrap();
        let log = JobLog::open(dir.path().to_path_buf()).unwrap();
        log.append(&b"x\n".repeat(201)).unwrap();
        let tail = log.read_tail(200, LOG_TAIL_CAP_BYTES).unwrap();
        assert_eq!(tail.text.lines().count(), 200);
        assert!(tail.truncated);
        assert!(!log.read_tail(201, LOG_TAIL_CAP_BYTES).unwrap().truncated);
    }

    #[test]
    fn a_chunk_sent_again_is_stored_once_and_a_gap_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let log = JobLog::with_limit(dir.path().to_path_buf(), 16).unwrap();
        let stored = |total_bytes| LogAppend::Stored { total_bytes };
        assert_eq!(log.append_at(0, b"first ").unwrap(), stored(6));
        assert_eq!(log.append_at(0, b"first ").unwrap(), stored(6));
        assert_eq!(log.append_at(6, b"second").unwrap(), stored(12));
        assert_eq!(
            log.append_at(20, b"third").unwrap(),
            LogAppend::Gap { total_bytes: 12 }
        );
        assert_eq!(log.read_from(0, 64).unwrap().bytes, b"first second");
    }

    #[test]
    fn bytes_left_by_an_unfinished_append_never_reach_a_reader() {
        let dir = tempfile::tempdir().unwrap();
        let log = JobLog::with_limit(dir.path().to_path_buf(), 64).unwrap();
        log.append(b"kept ").unwrap();
        OpenOptions::new()
            .append(true)
            .open(log.seg1_path())
            .unwrap()
            .write_all(b"torn")
            .unwrap();
        log.append(b"next").unwrap();
        assert_eq!(log.read_from(0, 64).unwrap().bytes, b"kept next");
    }

    #[test]
    fn rotating_two_segments_reports_dropped_bytes_and_caps_tail() {
        let dir = tempfile::tempdir().unwrap();
        let log = JobLog::with_limit(dir.path().to_path_buf(), 16).unwrap();
        log.append(b"0123456789abcdef").unwrap();
        log.append(b"ghijklmnopqrstuv").unwrap();
        log.append(b"wxyz").unwrap();

        let slow = log.read_from(0, 64).unwrap();
        assert_eq!(slow.offset, 16);
        assert_eq!(slow.dropped_before, 16);
        assert_eq!(slow.bytes, b"ghijklmnopqrstuvwxyz");
        assert_eq!(slow.total_bytes, 36);

        let tail = log.read_tail(10, 8).unwrap();
        assert!(tail.truncated);
        assert_eq!(tail.text.len(), 8);

        let remote_dir = tempfile::tempdir().unwrap();
        let remote_log = JobLog::with_limit(remote_dir.path().to_path_buf(), 16).unwrap();
        remote_log.record_remote_dropped(1024).unwrap();
        remote_log.append(b"hello").unwrap();
        let chunk = remote_log.read_from(0, 64).unwrap();
        assert_eq!(chunk.dropped_before, 1024);
        assert_eq!(chunk.bytes, b"hello");

        let trunc_dir = tempfile::tempdir().unwrap();
        let trunc_log = JobLog::with_limit(trunc_dir.path().to_path_buf(), 16).unwrap();
        trunc_log.append(b"0123456789abcdef").unwrap();
        trunc_log.append(b"ghijkl").unwrap();
        trunc_log.truncate_to(18).unwrap();
        let after = trunc_log.read_from(0, 64).unwrap();
        assert_eq!(after.bytes, b"0123456789abcdefgh");
        assert_eq!(after.total_bytes, 18);
    }
}

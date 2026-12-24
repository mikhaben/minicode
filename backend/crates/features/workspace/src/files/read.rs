use std::fs::{File, Metadata};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use super::{file_name, text};
use crate::error::FilesError;
use minicode_kernel::LimitExceeded;
use minicode_platform::user_files::mtime_ms;
use minicode_protocol::workspace::{FileBytes, FileTime, PathInfo};

pub(super) struct SizeLimit {
    name: &'static str,
    pub(super) max: u64,
    used_for: &'static str,
}

pub(super) const TEXT: SizeLimit = SizeLimit {
    name: "max_text_file_bytes",
    max: 8 * 1024 * 1024,
    used_for: "edit",
};

pub(super) const PREVIEW: SizeLimit = SizeLimit {
    name: "max_preview_bytes",
    max: 25 * 1024 * 1024,
    used_for: "preview",
};

pub(super) const ATTACH: SizeLimit = SizeLimit {
    name: "max_attachment_embed_bytes",
    max: 20 * 1024 * 1024,
    used_for: "attach inline",
};

pub(super) const MEDIA: SizeLimit = SizeLimit {
    name: "max_media_bytes",
    max: 256 * 1024 * 1024,
    used_for: "preview",
};

const CHUNK_BYTES: u64 = 512 * 1024;

const MAX_STAT_FILES: usize = 64;

pub(super) fn too_large(limit: &SizeLimit, actual: u64, used_for: &str) -> FilesError {
    FilesError::Limit {
        limit: LimitExceeded {
            name: limit.name,
            limit: limit.max,
            actual,
        },
        sentence: format!(
            "File is too large to {used_for} (maximum {} MB).",
            limit.max / (1024 * 1024)
        ),
    }
}

fn regular_file(path: &Path) -> Result<Metadata, FilesError> {
    let meta = std::fs::metadata(path).map_err(|source| FilesError::io("read", path, source))?;
    if meta.is_file() {
        Ok(meta)
    } else {
        Err(FilesError::refused("not_a_file", "Not a file"))
    }
}

fn open(path: &Path) -> Result<File, FilesError> {
    File::open(path).map_err(|source| FilesError::io("read", path, source))
}

pub(super) fn read_text(path: &Path) -> Result<String, FilesError> {
    let meta = regular_file(path)?;
    if meta.len() > TEXT.max {
        return Err(too_large(&TEXT, meta.len(), TEXT.used_for));
    }
    let mut bytes = Vec::new();
    open(path)?
        .take(TEXT.max + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| FilesError::io("read", path, source))?;
    let read = bytes.len() as u64;
    if read > TEXT.max {
        return Err(too_large(&TEXT, read, TEXT.used_for));
    }
    if bytes.contains(&0) {
        return Err(FilesError::refused(
            "binary_file",
            "Binary files cannot be edited.",
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| FilesError::refused("not_utf8", "File is not valid UTF-8."))
}

pub(super) fn inside(path: &Path, folder: &Path) -> Result<PathBuf, FilesError> {
    let real = |path: &Path| {
        std::fs::canonicalize(path).map_err(|source| FilesError::io("read", path, source))
    };
    let (file, root) = (real(path)?, real(folder)?);
    if file.starts_with(&root) {
        Ok(file)
    } else {
        Err(FilesError::refused(
            "outside_folder",
            format!("{} is outside {}", path.display(), folder.display()),
        ))
    }
}

pub(super) fn read_bytes(
    path: &Path,
    limit: &SizeLimit,
    offset: u64,
) -> Result<FileBytes, FilesError> {
    let meta = regular_file(path)?;
    let size = meta.len();
    if size > limit.max {
        return Err(too_large(limit, size, limit.used_for));
    }
    let Some(remaining) = size.checked_sub(offset) else {
        return Err(FilesError::refused(
            "offset_past_end",
            format!("offset {offset} is past the file's {size} bytes"),
        ));
    };
    let wanted = if remaining <= CHUNK_BYTES {
        remaining
    } else {
        CHUNK_BYTES - CHUNK_BYTES % 3
    };
    let failed = |source| FilesError::io("read", path, source);
    let mut file = open(path)?;
    file.seek(SeekFrom::Start(offset)).map_err(failed)?;
    let mut data = Vec::new();
    file.take(wanted).read_to_end(&mut data).map_err(failed)?;
    let filled = data.len();
    let next = offset + filled as u64;
    Ok(FileBytes {
        data: STANDARD.encode(&data),
        offset: next,
        size,
        eof: next >= size || (filled as u64) < wanted,
    })
}

pub(super) fn check_stat_count(count: usize) -> Result<(), FilesError> {
    if count > MAX_STAT_FILES {
        return Err(FilesError::Limit {
            limit: LimitExceeded {
                name: "max_stat_files",
                limit: MAX_STAT_FILES as u64,
                actual: count as u64,
            },
            sentence: "Too many files to check at once.".to_owned(),
        });
    }
    Ok(())
}

pub(super) fn stat(paths: Vec<String>, resolved: &[PathBuf]) -> Vec<FileTime> {
    paths
        .into_iter()
        .zip(resolved)
        .map(|(path, resolved)| FileTime {
            path,
            mtime_ms: std::fs::metadata(resolved)
                .ok()
                .filter(Metadata::is_file)
                .map(|meta| mtime_ms(&meta)),
        })
        .collect()
}

pub(super) fn inspect(paths: &[PathBuf]) -> Vec<PathInfo> {
    paths
        .iter()
        .filter_map(|path| {
            let meta = std::fs::metadata(path).ok()?;
            let name = file_name(path);
            Some(PathInfo {
                path: text(path),
                name: if name.is_empty() {
                    "attachment".to_owned()
                } else {
                    name.to_string_lossy().into_owned()
                },
                size: meta.len(),
                is_dir: meta.is_dir(),
            })
        })
        .collect()
}

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::jobs::JobFileEntry;

use crate::policy::{JOB_FILES_BYTES, JOB_FILES_COUNT, REMOTE_FILE_CHUNK_BYTES};
use crate::snapshot::{is_secret_path, sha256_file};

pub fn validate_relative_path(raw: &str) -> Result<PathBuf, BackendError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "path must not be empty",
        ));
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!("path {trimmed:?} must be relative to the workspace"),
        )
        .with_reason("collect_path_escape"));
    }
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    format!("path {trimmed:?} escapes the workspace"),
                )
                .with_reason("collect_path_escape"));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!("path {trimmed:?} must name a file or pattern inside the workspace"),
        )
        .with_reason("collect_path_escape"));
    }
    Ok(clean)
}

pub fn validate_collect_patterns(patterns: &[String]) -> Result<(), BackendError> {
    for pattern in patterns {
        let _ = validate_relative_path(pattern)?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedOutputs {
    pub entries: Vec<JobFileEntry>,
    pub unmatched_patterns: Vec<String>,
}

pub fn validate_collected_manifest(entries: &[JobFileEntry]) -> Result<(), BackendError> {
    if entries.len() > JOB_FILES_COUNT {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "job_files_count",
                limit: JOB_FILES_COUNT as u64,
                actual: entries.len() as u64,
            },
            "too many collected files:",
        ));
    }
    let mut total_bytes: u64 = 0;
    for entry in entries {
        let _ = validate_relative_path(&entry.path)?;
        total_bytes = total_bytes.saturating_add(entry.size);
        if total_bytes > JOB_FILES_BYTES {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "job_files_bytes",
                    limit: JOB_FILES_BYTES,
                    actual: total_bytes,
                },
                "collected files exceed size limit:",
            ));
        }
    }
    Ok(())
}

pub fn collect_outputs(
    workspace_root: &Path,
    patterns: &[String],
    dest_dir: &Path,
) -> Result<CollectedOutputs, BackendError> {
    if patterns.is_empty() {
        return Ok(CollectedOutputs {
            entries: Vec::new(),
            unmatched_patterns: Vec::new(),
        });
    }
    validate_collect_patterns(patterns)?;
    let norm_patterns: Vec<String> = patterns
        .iter()
        .map(|p| {
            let trimmed = p.trim().trim_start_matches("./").trim_end_matches('/');
            trimmed.to_owned()
        })
        .collect();

    let mut matched_files: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut refused_special: Vec<String> = Vec::new();
    let mut refused_secrets: Vec<String> = Vec::new();
    let mut pattern_hits = vec![false; norm_patterns.len()];

    walk_workspace(
        workspace_root,
        workspace_root,
        &norm_patterns,
        &mut pattern_hits,
        &mut matched_files,
        &mut refused_special,
        &mut refused_secrets,
    )?;

    if !refused_special.is_empty() {
        refused_special.sort();
        refused_special.dedup();
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "refusing non-regular file(s) in --collect: {}",
                refused_special.join(", ")
            ),
        )
        .with_reason("collect_unsupported_file"));
    }
    if !refused_secrets.is_empty() {
        refused_secrets.sort();
        refused_secrets.dedup();
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "refusing secret-looking file(s) in --collect: {}",
                refused_secrets.join(", ")
            ),
        )
        .with_reason("secret_file_refused"));
    }

    if matched_files.len() > JOB_FILES_COUNT {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "job_files_count",
                limit: JOB_FILES_COUNT as u64,
                actual: matched_files.len() as u64,
            },
            "too many collected files:",
        ));
    }

    matched_files.sort_by(|a, b| a.1.cmp(&b.1));
    fs::create_dir_all(dest_dir).map_err(io_failed)?;

    let mut total_bytes: u64 = 0;
    let mut entries = Vec::with_capacity(matched_files.len());
    for (src, rel) in matched_files {
        let meta = fs::symlink_metadata(&src).map_err(io_failed)?;
        if !meta.is_file() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!("refusing non-regular file in --collect: {}", rel.display()),
            )
            .with_reason("collect_unsupported_file"));
        }
        total_bytes = total_bytes.saturating_add(meta.len());
        if total_bytes > JOB_FILES_BYTES {
            let _ = fs::remove_dir_all(dest_dir);
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "job_files_bytes",
                    limit: JOB_FILES_BYTES,
                    actual: total_bytes,
                },
                "collected files exceed size limit:",
            ));
        }
        let target = dest_dir.join(&rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(io_failed)?;
        }
        fs::copy(&src, &target).map_err(io_failed)?;
        let sha256 = sha256_file(&target)?;
        entries.push(JobFileEntry {
            path: rel.to_string_lossy().into_owned(),
            size: meta.len(),
            sha256,
        });
    }
    let unmatched_patterns = patterns
        .iter()
        .zip(pattern_hits.iter())
        .filter(|(_, hit)| !**hit)
        .map(|(pat, _)| pat.clone())
        .collect();
    Ok(CollectedOutputs {
        entries,
        unmatched_patterns,
    })
}

fn path_or_ancestor_matches(pattern: &str, rel: &Path) -> bool {
    let mut current: Option<&Path> = Some(rel);
    while let Some(path) = current {
        let text = path.to_string_lossy();
        if !text.is_empty() && glob_matches(pattern, &text) {
            return true;
        }
        current = path.parent().filter(|p| !p.as_os_str().is_empty());
    }
    false
}

fn walk_workspace(
    root: &Path,
    dir: &Path,
    patterns: &[String],
    pattern_hits: &mut [bool],
    matched_files: &mut Vec<(PathBuf, PathBuf)>,
    refused_special: &mut Vec<String>,
    refused_secrets: &mut Vec<String>,
) -> Result<(), BackendError> {
    let entries = fs::read_dir(dir).map_err(io_failed)?;
    for entry in entries {
        let entry = entry.map_err(io_failed)?;
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        let full = entry.path();
        let rel = full
            .strip_prefix(root)
            .map_err(|_| BackendError::new(ErrorCode::Internal, "workspace walk escaped root"))?;
        let rel_str = rel.to_string_lossy();
        let meta = fs::symlink_metadata(&full).map_err(io_failed)?;
        let mut matched_any = false;
        for (idx, pat) in patterns.iter().enumerate() {
            if path_or_ancestor_matches(pat, rel) {
                matched_any = true;
                if !meta.is_dir() {
                    pattern_hits[idx] = true;
                }
            }
        }
        if meta.file_type().is_symlink() {
            if matched_any {
                refused_special.push(rel_str.into_owned());
            }
            continue;
        }
        if meta.is_dir() {
            walk_workspace(
                root,
                &full,
                patterns,
                pattern_hits,
                matched_files,
                refused_special,
                refused_secrets,
            )?;
            continue;
        }
        if !matched_any {
            continue;
        }
        if !meta.is_file() {
            refused_special.push(rel_str.into_owned());
            continue;
        }
        if is_secret_path(&full) {
            refused_secrets.push(rel_str.into_owned());
            continue;
        }
        let rel_owned = rel.to_path_buf();
        matched_files.push((full, rel_owned));
    }
    Ok(())
}

pub fn read_file_chunk(
    base_dir: &Path,
    rel_path: &str,
    offset: u64,
    max_bytes: Option<u32>,
) -> Result<(Vec<u8>, bool, u64), BackendError> {
    let rel = validate_relative_path(rel_path)?;
    let full = base_dir.join(&rel);
    let meta = fs::symlink_metadata(&full).map_err(|_| {
        BackendError::new(
            ErrorCode::NotFound,
            format!("collected file {rel_path:?} was not found"),
        )
    })?;
    if !meta.is_file() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!("collected file {rel_path:?} is not a regular file"),
        ));
    }
    let size = meta.len();
    let cap = max_bytes
        .map(|n| (n as usize).clamp(1, REMOTE_FILE_CHUNK_BYTES))
        .unwrap_or(REMOTE_FILE_CHUNK_BYTES);
    let mut file = File::open(&full).map_err(io_failed)?;
    let start = offset.min(size);
    file.seek(SeekFrom::Start(start)).map_err(io_failed)?;
    let mut buf = vec![0_u8; cap];
    let n = file.read(&mut buf).map_err(io_failed)?;
    buf.truncate(n);
    let eof = start + (n as u64) >= size;
    Ok((buf, eof, size))
}

pub fn glob_matches(pattern: &str, text: &str) -> bool {
    let pat_parts: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let txt_parts: Vec<&str> = text.split('/').filter(|s| !s.is_empty()).collect();
    match_segments(&pat_parts, &txt_parts)
}

fn match_segments(pat: &[&str], txt: &[&str]) -> bool {
    match (pat.first(), txt.first()) {
        (None, None) => true,
        (Some(&"**"), _) => {
            match_segments(&pat[1..], txt) || (!txt.is_empty() && match_segments(pat, &txt[1..]))
        }
        (Some(p), Some(t)) => segment_matches(p, t) && match_segments(&pat[1..], &txt[1..]),
        _ => false,
    }
}

fn segment_matches(pat: &str, txt: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = txt.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut match_ti) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            match_ti = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            match_ti += 1;
            ti = match_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn io_failed(error: std::io::Error) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("file I/O error: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matches_single_and_recursive_patterns() {
        assert!(glob_matches("out/*.png", "out/shot.png"));
        assert!(!glob_matches("out/*.png", "out/nested/shot.png"));
        assert!(glob_matches("out/**/*.png", "out/a/b/shot.png"));
        assert!(glob_matches("Test.xcresult", "Test.xcresult"));
    }

    #[test]
    fn collect_outputs_copies_regular_files_and_refuses_symlinks_escapes_and_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        let dest = dir.path().join("collected");
        fs::create_dir_all(ws.join("build/Test.xcresult")).unwrap();
        fs::write(ws.join("build/Test.xcresult/info.plist"), "plist").unwrap();
        fs::write(ws.join("build/shot.png"), "pngdata").unwrap();

        let collected = collect_outputs(
            &ws,
            &[
                "build/shot.png".to_owned(),
                "build/*.xcresult".to_owned(),
                "build/missing-*.log".to_owned(),
            ],
            &dest,
        )
        .unwrap();
        assert_eq!(collected.entries.len(), 2);
        assert_eq!(collected.unmatched_patterns, vec!["build/missing-*.log"]);
        assert!(dest.join("build/shot.png").is_file());
        assert!(dest.join("build/Test.xcresult/info.plist").is_file());

        let escape_err = collect_outputs(&ws, &["../outside.txt".to_owned()], &dest).unwrap_err();
        assert_eq!(escape_err.reason.as_deref(), Some("collect_path_escape"));

        let outside = dir.path().join("outside.txt");
        fs::write(&outside, "secret").unwrap();
        std::os::unix::fs::symlink(&outside, ws.join("build/link.png")).unwrap();
        let link_err = collect_outputs(&ws, &["build/link.png".to_owned()], &dest).unwrap_err();
        assert_eq!(link_err.reason.as_deref(), Some("collect_unsupported_file"));

        fs::write(ws.join("build/.env"), "TOKEN=1").unwrap();
        let secret_err = collect_outputs(&ws, &["build/.env".to_owned()], &dest).unwrap_err();
        assert_eq!(secret_err.reason.as_deref(), Some("secret_file_refused"));
    }
}

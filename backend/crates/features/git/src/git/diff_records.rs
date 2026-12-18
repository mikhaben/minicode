use super::*;

pub(super) fn numstat_records(text: &str) -> Vec<(String, u64, u64)> {
    text.split('\0')
        .filter_map(|record| {
            let mut fields = record.splitn(3, '\t');
            let (added, deleted, path) = (fields.next()?, fields.next()?, fields.next()?);
            let count = |field: &str| -> Option<u64> {
                if field == "-" {
                    Some(0)
                } else if !field.is_empty() && field.bytes().all(|byte| byte.is_ascii_digit()) {
                    Some(field.parse().unwrap_or(0))
                } else {
                    None
                }
            };
            let (added, deleted) = (count(added)?, count(deleted)?);
            (!path.is_empty()).then(|| (path.to_owned(), added, deleted))
        })
        .collect()
}

pub(super) fn name_status_records(text: &str) -> Vec<(String, String)> {
    let fields: Vec<&str> = text.split('\0').collect();
    let mut records = Vec::new();
    let mut index = 0;
    while index + 1 < fields.len() && !fields[index].is_empty() {
        records.push((fields[index].to_owned(), fields[index + 1].to_owned()));
        index += 2;
    }
    records
}

pub(super) fn nul_paths(text: &str) -> Vec<String> {
    text.split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(super) fn add_stats(files: &mut BTreeMap<String, Acc>, text: &str) {
    for (path, additions, deletions) in numstat_records(text) {
        let value = files.entry(path).or_default();
        value.additions += additions;
        value.deletions += deletions;
    }
}

pub(super) fn add_names(files: &mut BTreeMap<String, Acc>, text: &str) {
    for (code, path) in name_status_records(text) {
        let status = match code.as_str() {
            "A" => GitFileStatus::Added,
            "D" => GitFileStatus::Deleted,
            "M" | "T" => GitFileStatus::Modified,
            _ => continue,
        };
        files.entry(path).or_default().status = Some(status);
    }
}

pub(super) async fn untracked_lines(path: &Path) -> Option<u64> {
    let meta = tokio::fs::symlink_metadata(path).await.ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_UNTRACKED_BYTES {
        return None;
    }
    let bytes = tokio::fs::read(path).await.ok()?;
    if bytes.is_empty() || bytes.contains(&0) {
        return None;
    }
    let newlines = bytes.iter().filter(|byte| **byte == b'\n').count() as u64;
    Some(newlines + 1 - u64::from(bytes.last() == Some(&b'\n')))
}

pub(super) async fn working_side(root: &Path, relative: &str) -> Result<Side, GitServiceError> {
    let root = root.to_owned();
    let relative = relative.to_owned();
    let path = root.join(&relative);
    let read = tokio::task::spawn_blocking(move || {
        minicode_platform::fs::read_repository_file(&root, &relative, MAX_TEXT_BYTES)
    })
    .await
    .map_err(|error| GitServiceError::Failed(error.to_string()))?
    .map_err(|error| GitServiceError::io("read diff", path, error))?;
    Ok(match read {
        None => Side::Missing,
        Some(bytes) if bytes.len() as u64 > MAX_TEXT_BYTES => Side::TooLarge,
        Some(bytes) => Side::Bytes(bytes),
    })
}

pub(super) fn diff_sides(
    root: &Path,
    relative: String,
    original: Side,
    current: Side,
    staged: bool,
    historical: bool,
) -> GitFileDiff {
    let present = |side: &Side| !matches!(side, Side::Missing);
    let filled = |side: &Side| match side {
        Side::Missing => false,
        Side::Bytes(bytes) => !bytes.is_empty(),
        Side::TooLarge => true,
    };
    let added = if historical {
        !filled(&original) && filled(&current)
    } else {
        !present(&original) && present(&current)
    };
    let deleted = if historical {
        filled(&original) && !filled(&current)
    } else {
        present(&original) && !present(&current)
    };
    let nul = |side: &Side| matches!(side, Side::Bytes(bytes) if bytes.contains(&0));
    let binary = nul(&original) || nul(&current);
    let large = |side: &Side| {
        matches!(side, Side::TooLarge)
            || matches!(side, Side::Bytes(bytes) if bytes.len() as u64 > MAX_TEXT_BYTES)
    };
    let too_large = large(&original) || large(&current);
    let shown = |side: Side| match side {
        Side::Bytes(bytes) if !binary && !too_large => String::from_utf8_lossy(&bytes).into_owned(),
        _ => String::new(),
    };
    GitFileDiff {
        path: text(&root.join(&relative)),
        status: if added {
            if staged || historical {
                GitFileStatus::Added
            } else {
                GitFileStatus::Untracked
            }
        } else if deleted {
            GitFileStatus::Deleted
        } else {
            GitFileStatus::Modified
        },
        original: shown(original),
        current: shown(current),
        binary,
        too_large,
        relative,
    }
}

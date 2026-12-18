use std::io::Read;
use std::path::Path;

use tokio_util::sync::CancellationToken;

use super::matching::{glob_match, glob_tokens, match_column};
use super::{MAX_MATCHES, MAX_SEARCH_FILE_BYTES, SCAN_AFTER_PROGRESS, SearchResult};
use crate::error::FilesError;
use minicode_kernel::testing;
use minicode_platform::fs::paths::text;
use minicode_platform::process::command::CommandError;
use minicode_protocol::search::{SearchMatch, SearchOptions};

pub(super) fn scan_files(
    root: &Path,
    listed: &[String],
    query: &str,
    options: &SearchOptions,
    truncated: bool,
    cancel: &CancellationToken,
    progress: &dyn Fn(&SearchResult),
) -> Result<SearchResult, FilesError> {
    let includes: Vec<&str> = glob_tokens(options.include.as_deref()).collect();
    let excludes: Vec<&str> = glob_tokens(options.exclude.as_deref()).collect();
    let mut result = SearchResult {
        matches: Vec::new(),
        truncated,
    };
    for relative in listed {
        if cancel.is_cancelled() {
            return Err(CommandError::Cancelled.into());
        }
        if (!includes.is_empty() && !includes.iter().any(|glob| glob_match(glob, relative)))
            || excludes.iter().any(|glob| glob_match(glob, relative))
        {
            continue;
        }
        let path = root.join(relative);
        let Some(content) = read_text(&path) else {
            continue;
        };
        let before = result.matches.len();
        for (index, preview) in lines(&content).into_iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(CommandError::Cancelled.into());
            }
            let column = match_column(preview, query, options);
            if column == 0 {
                continue;
            }
            result.matches.push(SearchMatch {
                path: text(&path),
                relative: relative.clone(),
                line: index as u64 + 1,
                column,
                preview: preview.to_owned(),
            });
            if result.matches.len() >= MAX_MATCHES {
                result.truncated = true;
                progress(&result);
                return Ok(result);
            }
        }
        if result.matches.len() > before {
            progress(&result);
            testing::pause(SCAN_AFTER_PROGRESS);
        }
    }
    if cancel.is_cancelled() {
        return Err(CommandError::Cancelled.into());
    }
    Ok(result)
}

fn read_text(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_SEARCH_FILE_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_SEARCH_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_SEARCH_FILE_BYTES || bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

pub(super) fn lines(content: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = content.split('\n').collect();
    let last = lines.len() - 1;
    for line in &mut lines[..last] {
        let whole = *line;
        *line = whole.strip_suffix('\r').unwrap_or(whole);
    }
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

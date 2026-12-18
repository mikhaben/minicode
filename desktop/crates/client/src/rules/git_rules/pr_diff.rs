use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::rules::unified_line::{UnifiedLine, UnifiedLineKind};
use minicode_kernel::{js_space, js_trim};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrDiffStatus {
    Added,
    Deleted,
    Renamed,
    Modified,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrDiffFile {
    pub path: String,
    pub previous_path: Option<String>,
    pub status: PrDiffStatus,
    pub binary: bool,
    pub additions: u64,
    pub deletions: u64,
    pub lines: Vec<UnifiedLine>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrDiffMetaFile {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
}

const DIFF_GIT: &str = "diff --git ";

pub fn parse_pr_patch(patch: &str) -> Vec<PrDiffFile> {
    let text = patch.replace("\r\n", "\n");
    if js_trim(&text).is_empty() {
        return Vec::new();
    }
    split_at_diff_headers(&text)
        .into_iter()
        .filter(|part| !js_trim(part).is_empty())
        .filter_map(|part| parse_pr_file(&format!("{DIFF_GIT}{part}")))
        .collect()
}

fn split_at_diff_headers(text: &str) -> Vec<&str> {
    let line_starts = std::iter::once(0).chain(
        text.char_indices()
            .filter(|&(_, c)| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
            .map(|(at, c)| at + c.len_utf8()),
    );
    let mut parts = Vec::new();
    let mut from = 0;
    for start in line_starts {
        if start >= from && text[start..].starts_with(DIFF_GIT) {
            parts.push(&text[from..start]);
            from = start + DIFF_GIT.len();
        }
    }
    parts.push(&text[from..]);
    parts
}

fn placeholder(meta: &PrDiffMetaFile) -> PrDiffFile {
    PrDiffFile {
        path: meta.path.clone(),
        previous_path: None,
        status: PrDiffStatus::Modified,
        binary: false,
        additions: meta.additions,
        deletions: meta.deletions,
        lines: Vec::new(),
    }
}

pub fn merge_pr_diff(meta: &[PrDiffMetaFile], parsed: &[PrDiffFile]) -> Vec<PrDiffFile> {
    if parsed.is_empty() {
        return meta.iter().map(placeholder).collect();
    }
    if meta.is_empty() {
        return parsed.to_vec();
    }
    let by_path: HashMap<&str, &PrDiffFile> = parsed
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    let mut used = HashSet::new();
    let mut out: Vec<PrDiffFile> = meta
        .iter()
        .map(|file| match by_path.get(file.path.as_str()) {
            Some(hit) => {
                used.insert(file.path.as_str());
                PrDiffFile {
                    additions: file.additions,
                    deletions: file.deletions,
                    ..(*hit).clone()
                }
            }
            None => placeholder(file),
        })
        .collect();
    out.extend(
        parsed
            .iter()
            .filter(|file| !used.contains(file.path.as_str()))
            .cloned(),
    );
    out
}

fn hunk_start(line: &str) -> Option<(u64, u64)> {
    let spaced = line.strip_prefix("@@")?;
    let rest = spaced.trim_start_matches(js_space);
    if rest.len() == spaced.len() {
        return None;
    }
    let (old, rest) = leading_number(rest.strip_prefix('-')?)?;
    let rest = match rest.strip_prefix(',') {
        Some(count) => leading_number(count)?.1,
        None => rest,
    };
    let after = rest.trim_start_matches(js_space);
    if after.len() == rest.len() {
        return None;
    }
    let (new, _) = leading_number(after.strip_prefix('+')?)?;
    Some((old, new))
}

fn leading_number(text: &str) -> Option<(u64, &str)> {
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 {
        return None;
    }
    Some((text[..digits].parse().ok()?, &text[digits..]))
}

fn parse_pr_file(block: &str) -> Option<PrDiffFile> {
    let mut path = String::new();
    let mut previous_path: Option<String> = None;
    let mut status = PrDiffStatus::Modified;
    let mut binary = false;
    let mut additions = 0;
    let mut deletions = 0;
    let mut lines = Vec::new();
    let mut old_number = 0;
    let mut new_number = 0;
    let mut in_hunk = false;
    let line = |kind, text: &str, old: Option<u64>, new: Option<u64>| UnifiedLine {
        kind,
        text: text.to_owned(),
        old_number: old,
        new_number: new,
        pos: None,
    };
    for raw in block.split('\n') {
        if raw.starts_with(DIFF_GIT) {
            if let Some((from, to)) = parse_git_paths(raw) {
                previous_path = (from != to).then_some(from);
                path = to;
            }
            continue;
        }
        if raw.starts_with("new file mode") {
            status = PrDiffStatus::Added;
            continue;
        }
        if raw.starts_with("deleted file mode") {
            status = PrDiffStatus::Deleted;
            continue;
        }
        if let Some(from) = raw.strip_prefix("rename from ") {
            previous_path = Some(unquote_diff_path(from));
            status = PrDiffStatus::Renamed;
            continue;
        }
        if let Some(to) = raw.strip_prefix("rename to ") {
            path = unquote_diff_path(to);
            status = PrDiffStatus::Renamed;
            continue;
        }
        if raw.starts_with("Binary files ") || raw.starts_with("GIT binary patch") {
            binary = true;
            continue;
        }
        if !in_hunk && let Some(rest) = raw.strip_prefix("--- ") {
            let next = strip_diff_path(rest);
            if next == "/dev/null" {
                if status == PrDiffStatus::Modified {
                    status = PrDiffStatus::Added;
                }
            } else if !next.is_empty() && previous_path.is_none() && next != path {
                previous_path = Some(next);
            }
            continue;
        }
        if !in_hunk && let Some(rest) = raw.strip_prefix("+++ ") {
            let next = strip_diff_path(rest);
            if next == "/dev/null" {
                status = PrDiffStatus::Deleted;
            } else if !next.is_empty() {
                path = next;
            }
            continue;
        }
        if let Some((old, new)) = hunk_start(raw) {
            in_hunk = true;
            old_number = old;
            new_number = new;
            lines.push(line(UnifiedLineKind::Hunk, raw, None, None));
            continue;
        }
        if !in_hunk {
            continue;
        }
        if let Some(text) = raw.strip_prefix('+') {
            additions += 1;
            lines.push(line(UnifiedLineKind::Add, text, None, Some(new_number)));
            new_number += 1;
        } else if let Some(text) = raw.strip_prefix('-') {
            deletions += 1;
            lines.push(line(UnifiedLineKind::Del, text, Some(old_number), None));
            old_number += 1;
        } else if raw.starts_with('\\') {
            continue;
        } else {
            let text = raw.strip_prefix(' ').unwrap_or(raw);
            lines.push(line(
                UnifiedLineKind::Context,
                text,
                Some(old_number),
                Some(new_number),
            ));
            old_number += 1;
            new_number += 1;
        }
    }
    if path.is_empty() {
        return None;
    }
    if status != PrDiffStatus::Renamed || previous_path.as_deref() == Some(path.as_str()) {
        previous_path = None;
    }
    Some(PrDiffFile {
        path,
        previous_path,
        status,
        binary,
        additions,
        deletions,
        lines,
    })
}

fn parse_git_paths(line: &str) -> Option<(String, String)> {
    let rest = js_trim(&line[DIFF_GIT.len()..]);
    if let Some(inner) = rest
        .strip_prefix("\"a/")
        .and_then(|inner| inner.strip_suffix('"'))
    {
        let split = inner
            .match_indices("\" \"b/")
            .map(|(at, _)| at)
            .filter(|&at| at > 0 && at + 5 < inner.len())
            .last();
        if let Some(at) = split {
            return Some((
                unquote_diff_path(&inner[..at]),
                unquote_diff_path(&inner[at + 5..]),
            ));
        }
    }
    let inner = rest.strip_prefix("a/")?;
    let at = inner.rfind(" b/")?;
    Some((inner[..at].to_owned(), inner[at + 3..].to_owned()))
}

fn strip_diff_path(raw: &str) -> String {
    let mut value = js_trim(raw);
    if let Some(tab) = value.find('\t') {
        value = &value[..tab];
    }
    let quoted = value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')));
    let value = if quoted {
        unquote_diff_path(&value[1..value.len() - 1])
    } else {
        value.to_owned()
    };
    if value == "/dev/null" {
        return value;
    }
    match value
        .strip_prefix("a/")
        .or_else(|| value.strip_prefix("b/"))
    {
        Some(stripped) => stripped.to_owned(),
        None => value,
    }
}

fn unquote_diff_path(value: &str) -> String {
    value.replace("\\\"", "\"").replace("\\\\", "\\")
}

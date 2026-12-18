use super::*;

pub(super) struct Diff {
    pub(super) path: Option<String>,
    pub(super) old_text: Option<String>,
    pub(super) new_text: Option<String>,
    pub(super) lines: Option<Vec<PreviewLine>>,
    pub(super) additions: Option<u32>,
    pub(super) deletions: Option<u32>,
}

pub(super) fn extract_diff(content: Option<&Value>) -> Option<Diff> {
    let block = content_blocks(content).into_iter().find(|block| {
        coerce_string(block.get("type")).is_some_and(|kind| kind.eq_ignore_ascii_case("diff"))
    })?;
    let path = coerce_string(block.get("path"))
        .or_else(|| coerce_string(first_change(block)?.get("path")));
    let patch_text = coerce_string(
        block
            .get("patch")
            .and_then(|patch| patch.as_object()?.get("text")),
    )
    .or_else(|| coerce_string(block.get("patch")));
    if let Some(patch_text) = patch_text.filter(|text| {
        let text = text.trim();
        text.starts_with("diff --git") || text.starts_with("@@ ")
    }) {
        let parsed = parse_git_patch(&patch_text);
        return Some(Diff {
            path: parsed.path.or(path),
            old_text: None,
            new_text: None,
            lines: Some(parsed.lines),
            additions: Some(parsed.additions),
            deletions: Some(parsed.deletions),
        });
    }
    let text = |keys: [&str; 2]| {
        keys.iter()
            .find_map(|key| block.get(*key).and_then(Value::as_str).map(str::to_owned))
    };
    Some(Diff {
        path,
        old_text: text(["oldText", "old_text"]),
        new_text: text(["newText", "new_text"]),
        lines: None,
        additions: None,
        deletions: None,
    })
}

pub(super) fn first_change(block: &Record) -> Option<&Record> {
    block.get("changes")?.as_array()?.first()?.as_object()
}

pub(super) fn content_blocks(content: Option<&Value>) -> Vec<&Record> {
    let items = match content {
        Some(Value::Array(items)) => items.as_slice(),
        Some(content) => std::slice::from_ref(content),
        None => &[],
    };
    let mut blocks = Vec::new();
    for record in items.iter().filter_map(Value::as_object) {
        if let Some(nested) = record.get("content").and_then(Value::as_object) {
            blocks.push(nested);
        }
        blocks.push(record);
    }
    blocks
}

pub(super) struct ParsedPatch {
    pub(super) path: Option<String>,
    pub(super) lines: Vec<PreviewLine>,
    pub(super) additions: u32,
    pub(super) deletions: u32,
}

pub(super) fn parse_git_patch(text: &str) -> ParsedPatch {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let path = lines
        .iter()
        .find_map(|line| plus_header_path(line))
        .or_else(|| lines.iter().find_map(|line| git_header_path(line)))
        .map(|path| path.strip_prefix("b/").unwrap_or(path).trim())
        .filter(|path| !path.is_empty() && *path != "/dev/null")
        .map(|path| {
            if looks_like_path(path) {
                normalize_path(path)
            } else {
                path.to_owned()
            }
        });

    let mut hunks = Vec::new();
    let (mut additions, mut deletions, mut new_number) = (0_u32, 0_u32, 0_u32);
    for line in &lines {
        if let Some(start) = hunk_new_start(line) {
            new_number = start;
            continue;
        }
        if ["diff ", "index ", "--- ", "+++ "]
            .iter()
            .any(|prefix| line.starts_with(prefix))
        {
            continue;
        }
        let (kind, text) = if let Some(text) = line.strip_prefix('+') {
            additions = additions.saturating_add(1);
            (PreviewLineKind::Add, text)
        } else if let Some(text) = line.strip_prefix('-') {
            deletions = deletions.saturating_add(1);
            (PreviewLineKind::Del, text)
        } else if line.starts_with('\\') {
            continue;
        } else {
            (
                PreviewLineKind::Context,
                line.strip_prefix(' ').unwrap_or(line),
            )
        };
        hunks.push(PreviewLine {
            number: Some(new_number),
            kind,
            text: text.to_owned(),
        });
        if kind != PreviewLineKind::Del {
            new_number = new_number.saturating_add(1);
        }
    }
    ParsedPatch {
        path,
        lines: window(hunks),
        additions,
        deletions,
    }
}

pub(super) fn plus_header_path(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("+++")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    match rest.strip_prefix("b/") {
        Some(path) if !path.is_empty() => Some(path),
        _ => Some(rest).filter(|rest| !rest.is_empty()),
    }
}

pub(super) fn git_header_path(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("diff --git")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    rest.split_whitespace().nth(1)
}

pub(super) fn hunk_new_start(line: &str) -> Option<u32> {
    let rest = line.strip_prefix("@@")?;
    let rest = rest.strip_prefix(char::is_whitespace)?.trim_start();
    let rest = rest.strip_prefix('-')?;
    let old = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    if old.len() == rest.len() {
        return None;
    }
    let old = match old.strip_prefix(',') {
        Some(count) => {
            let after = count.trim_start_matches(|c: char| c.is_ascii_digit());
            if after.len() == count.len() {
                return None;
            }
            after
        }
        None => old,
    };
    let new = old
        .strip_prefix(char::is_whitespace)?
        .trim_start()
        .strip_prefix('+')?;
    let digits = &new[..new.len() - new.trim_start_matches(|c: char| c.is_ascii_digit()).len()];
    digits.parse().ok()
}

pub(super) struct BuiltDiff {
    pub(super) lines: Vec<PreviewLine>,
    pub(super) additions: u32,
    pub(super) deletions: u32,
}

impl BuiltDiff {
    pub(super) fn into_preview(self, base: ToolPreview) -> ToolPreview {
        ToolPreview {
            lines: Some(self.lines),
            additions: Some(self.additions),
            deletions: Some(self.deletions),
            ..base
        }
    }
}

pub(super) fn compact_diff(old: Option<&str>, new: &str) -> BuiltDiff {
    let new_lines = text_lines(new);
    let hunks = match old.filter(|old| !old.is_empty()) {
        None => new_lines
            .iter()
            .zip(1..)
            .map(|(text, number)| PreviewLine {
                number: Some(number),
                kind: PreviewLineKind::Add,
                text: (*text).to_owned(),
            })
            .collect(),
        Some(old) => greedy_diff(&text_lines(old), &new_lines),
    };
    let count = |kind: PreviewLineKind| {
        u32::try_from(hunks.iter().filter(|line| line.kind == kind).count()).unwrap_or(u32::MAX)
    };
    BuiltDiff {
        additions: count(PreviewLineKind::Add),
        deletions: count(PreviewLineKind::Del),
        lines: window(hunks),
    }
}

pub(super) fn window(hunks: Vec<PreviewLine>) -> Vec<PreviewLine> {
    let first = hunks
        .iter()
        .position(|line| line.kind != PreviewLineKind::Context)
        .unwrap_or(0);
    hunks
        .into_iter()
        .skip(first.saturating_sub(1))
        .take(MAX_PREVIEW_LINES)
        .map(|line| PreviewLine {
            text: cap_line(&line.text),
            ..line
        })
        .collect()
}

pub(super) fn text_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

pub(super) fn greedy_diff(old: &[&str], new: &[&str]) -> Vec<PreviewLine> {
    let line = |number: usize, kind, text: &str| PreviewLine {
        number: u32::try_from(number + 1).ok(),
        kind,
        text: text.to_owned(),
    };
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i] == new[j] {
            out.push(line(j, PreviewLineKind::Context, old[i]));
            i += 1;
            j += 1;
            continue;
        }
        if let Some((sync_i, sync_j)) = find_sync(old, new, i, j) {
            for (index, text) in old.iter().enumerate().take(sync_i).skip(i) {
                out.push(line(index, PreviewLineKind::Del, text));
            }
            for (index, text) in new.iter().enumerate().take(sync_j).skip(j) {
                out.push(line(index, PreviewLineKind::Add, text));
            }
            (i, j) = (sync_i, sync_j);
            continue;
        }
        if i < old.len() {
            out.push(line(i, PreviewLineKind::Del, old[i]));
            i += 1;
        } else {
            out.push(line(j, PreviewLineKind::Add, new[j]));
            j += 1;
        }
    }
    out
}

pub(super) fn find_sync(old: &[&str], new: &[&str], i: usize, j: usize) -> Option<(usize, usize)> {
    const WINDOW: usize = 8;
    (0..=WINDOW)
        .flat_map(|di| (0..=WINDOW).map(move |dj| (i + di, j + dj)))
        .skip(1)
        .find(|&(oi, nj)| oi < old.len() && nj < new.len() && old[oi] == new[nj])
}

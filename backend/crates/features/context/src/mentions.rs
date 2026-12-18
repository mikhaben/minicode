use std::collections::HashSet;

use minicode_display::mentions::{MentionIndex, ProjectFile};

pub(crate) fn listed_file(root: &str, relative: &str) -> ProjectFile {
    ProjectFile {
        name: relative.rsplit('/').next().unwrap_or(relative).to_owned(),
        relative: relative.to_owned(),
        path: format!("{}/{relative}", root.trim_end_matches('/')),
        is_dir: false,
    }
}

pub(crate) fn expand_file_mentions(text: &str, files: &[ProjectFile]) -> String {
    let labels = MentionIndex::new(files);
    let mut lines = Vec::new();
    let mut seen = HashSet::new();
    for (at, token) in mentions(text) {
        if quoted(text, at) {
            continue;
        }
        let mut label = token;
        while !label.is_empty()
            && labels.file(label).is_none()
            && label.ends_with([',', ';', ':', '!', '?', ')', ']', '}', '"', '\'', '/'])
        {
            label = &label[..label.len() - 1];
        }
        let Some(file) = labels.file(label) else {
            continue;
        };
        if !seen.insert(file.path.as_str()) {
            continue;
        }
        if label != file.relative {
            lines.push(format!("- @{label} → {}", file.relative));
        }
    }
    if lines.is_empty() {
        return text.to_owned();
    }
    let mut parts = vec![text, "", "---", "Referenced with @ above:"];
    parts.extend(lines.iter().map(String::as_str));
    parts.join("\n")
}

pub(crate) fn has_mention(text: &str) -> bool {
    mentions(text).next().is_some()
}

pub(crate) fn quoted(text: &str, position: usize) -> bool {
    let start = text[..position]
        .rfind('\n')
        .map_or(0, |newline| newline + 1);
    let before = &text[start..position];
    let spaces = before.len() - before.trim_start_matches(' ').len();
    spaces <= 3 && before[spaces..].starts_with('>')
}

pub(crate) use minicode_harness::shared::mcp::{js_space, js_trim};

fn mentions(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut from = 0;
    std::iter::from_fn(move || {
        while let Some(found) = text[from..].find('@') {
            let at = from + found;
            let starts = text[..at].chars().next_back().is_none_or(js_space);
            let end = text[at + 1..]
                .find(js_space)
                .map_or(text.len(), |offset| at + 1 + offset);
            from = at + 1;
            if starts && end > at + 1 {
                from = end;
                return Some((at, &text[at + 1..end]));
            }
        }
        None
    })
}

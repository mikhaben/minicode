use minicode_harness::api::{EditReceipt, PatchRule, Written};

use super::store::{MAX_SNAPSHOT_BYTES, State};

const BOM: &str = "\u{feff}";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Repr {
    bom: bool,
    crlf: bool,
}

fn text_of(state: &State) -> Option<(String, Repr)> {
    match state {
        State::Missing => Some((String::new(), Repr::default())),
        State::Skipped => None,
        State::Contents { bytes, .. } => {
            let text = String::from_utf8(bytes.clone()).ok()?;
            let repr = Repr {
                bom: text.starts_with(BOM),
                crlf: text.contains("\r\n"),
            };
            Some((text, repr))
        }
    }
}

fn decode(raw: &str, rule: PatchRule) -> String {
    match rule {
        PatchRule::Exact => raw.to_owned(),
        PatchRule::OpenCodeNormalized => raw.strip_prefix(BOM).unwrap_or(raw).to_owned(),
        PatchRule::ClaudeNormalized => raw.replace("\r\n", "\n"),
        PatchRule::PiNormalized => raw.strip_prefix(BOM).unwrap_or(raw).replace("\r\n", "\n"),
    }
}

fn encode(text: &str, rule: PatchRule, repr: Repr) -> Vec<u8> {
    match rule {
        PatchRule::Exact => text.as_bytes().to_vec(),
        PatchRule::OpenCodeNormalized => {
            let body = text.strip_prefix(BOM).unwrap_or(text);
            let mut out = String::with_capacity(body.len() + 3);
            if repr.bom {
                out.push_str(BOM);
            }
            out.push_str(body);
            out.into_bytes()
        }
        PatchRule::ClaudeNormalized => {
            let lf = text.replace("\r\n", "\n");
            let out = if repr.crlf {
                lf.replace('\n', "\r\n")
            } else {
                lf
            };
            out.into_bytes()
        }
        PatchRule::PiNormalized => {
            let body = text.strip_prefix(BOM).unwrap_or(text).replace("\r\n", "\n");
            let body = if repr.crlf {
                body.replace('\n', "\r\n")
            } else {
                body
            };
            let mut out = String::with_capacity(body.len() + 3);
            if repr.bom {
                out.push_str(BOM);
            }
            out.push_str(&body);
            out.into_bytes()
        }
    }
}

pub(crate) fn expected(receipt: &EditReceipt, pre: &State) -> Option<State> {
    let mode = match pre {
        State::Contents { mode, .. } => *mode,
        _ => None,
    };
    let contents = |bytes: Vec<u8>| sized(bytes, mode);
    match &receipt.written {
        Written::Deleted => Some(State::Missing),
        Written::Nothing => Some(pre.clone()),
        Written::Unknown | Written::DisplayDiff { .. } => None,
        Written::Text { content, rule } => {
            let (_, repr) = text_of(pre)?;
            Some(contents(encode(content, *rule, repr)))
        }
        Written::Patch { patch, rule } => {
            let (raw, repr) = text_of(pre)?;
            let decoded = decode(&raw, *rule);
            let next = apply_patch(&decoded, patch)?;
            Some(contents(encode(&next, *rule, repr)))
        }
        Written::TurnDiff { diff } => {
            if diff.lines().any(|line| line == "+++ /dev/null") {
                return Some(State::Missing);
            }
            let (raw, _) = text_of(pre)?;
            let next = apply_patch(&raw, diff)?;
            Some(contents(next.into_bytes()))
        }
    }
}

pub(crate) fn original(receipt: &EditReceipt, pre: &State) -> Option<State> {
    let text = receipt.original.as_ref()?;
    let rule = match &receipt.written {
        Written::Text { rule, .. } | Written::Patch { rule, .. } => *rule,
        _ => PatchRule::Exact,
    };
    let (raw, repr) = text_of(pre)?;
    if matches!(pre, State::Contents { .. }) && decode(&raw, rule) == decode(text, rule) {
        return Some(pre.clone());
    }
    let mode = match pre {
        State::Contents { mode, .. } => *mode,
        _ => None,
    };
    Some(sized(encode(text, rule, repr), mode))
}

fn sized(bytes: Vec<u8>, mode: Option<u32>) -> State {
    if bytes.len() as u64 > MAX_SNAPSHOT_BYTES {
        State::Skipped
    } else {
        State::Contents { bytes, mode }
    }
}

pub(crate) fn display_diff_matches(diff: &str, pre: &State, live: &State) -> bool {
    let (Some((old, _)), Some((new, _))) = (text_of(pre), text_of(live)) else {
        return false;
    };
    let claimed: Vec<(char, String)> = hunk_lines(diff)
        .filter(|(tag, _)| *tag != ' ')
        .map(|(tag, line)| (tag, line.trim().to_owned()))
        .collect();
    let actual: Vec<(char, String)> = similar::TextDiff::from_lines(&old, &new)
        .iter_all_changes()
        .filter_map(|change| {
            let tag = match change.tag() {
                similar::ChangeTag::Delete => '-',
                similar::ChangeTag::Insert => '+',
                similar::ChangeTag::Equal => return None,
            };
            Some((tag, change.value().trim().to_owned()))
        })
        .collect();
    claimed == actual
}

fn hunk_lines(patch: &str) -> impl Iterator<Item = (char, &str)> {
    let mut in_hunk = false;
    patch.lines().filter_map(move |line| {
        if line.starts_with("@@") {
            in_hunk = true;
            return None;
        }
        if !in_hunk {
            return None;
        }
        let mut chars = line.chars();
        match chars.next() {
            Some(tag @ (' ' | '-' | '+')) => Some((tag, chars.as_str())),
            None => Some((' ', "")),
            _ => None,
        }
    })
}

struct Hunk<'a> {
    old_start: usize,
    lines: Vec<(char, &'a str, bool)>,
}

fn hunks(patch: &str) -> Option<Vec<Hunk<'_>>> {
    let mut hunks: Vec<Hunk<'_>> = Vec::new();
    for line in patch.split_terminator('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(header) = line.strip_prefix("@@ -") {
            let old = header.split(' ').next()?;
            let start = old.split(',').next()?.parse::<usize>().ok()?;
            hunks.push(Hunk {
                old_start: start,
                lines: Vec::new(),
            });
            continue;
        }
        let Some(hunk) = hunks.last_mut() else {
            continue;
        };
        if line.starts_with('\\') {
            if let Some(last) = hunk.lines.last_mut() {
                last.2 = true;
            }
            continue;
        }
        let mut chars = line.chars();
        match chars.next() {
            Some(tag @ (' ' | '-' | '+')) => hunk.lines.push((tag, chars.as_str(), false)),
            None => hunk.lines.push((' ', "", false)),
            _ => break,
        }
    }
    Some(hunks)
}

pub(crate) fn apply_patch(text: &str, patch: &str) -> Option<String> {
    let mut old: Vec<&str> = text.split('\n').collect();
    let mut old_eol = true;
    if old.last() == Some(&"") {
        old.pop();
    } else {
        old_eol = text.is_empty();
    }
    if text.is_empty() {
        old.clear();
    }
    let mut out: Vec<&str> = Vec::with_capacity(old.len());
    let mut cursor = 0usize;
    let mut new_eol = old_eol;
    for hunk in hunks(patch)? {
        let start = hunk.old_start.saturating_sub(1);
        let start = if hunk.lines.iter().all(|(tag, ..)| *tag == '+') {
            hunk.old_start
        } else {
            start
        };
        if start < cursor || start > old.len() {
            return None;
        }
        out.extend_from_slice(&old[cursor..start]);
        cursor = start;
        let mut last_new_marked = None;
        for (tag, line, marked) in hunk.lines {
            match tag {
                ' ' => {
                    if old.get(cursor) != Some(&line) {
                        return None;
                    }
                    out.push(line);
                    cursor += 1;
                    last_new_marked = Some(marked);
                }
                '-' => {
                    if old.get(cursor) != Some(&line) {
                        return None;
                    }
                    cursor += 1;
                }
                _ => {
                    out.push(line);
                    last_new_marked = Some(marked);
                }
            }
        }
        if cursor == old.len() {
            new_eol = match last_new_marked {
                Some(marked) => !marked,
                None => old_eol,
            };
        }
    }
    out.extend_from_slice(&old[cursor..]);
    if out.is_empty() {
        return Some(String::new());
    }
    let mut joined = out.join("\n");
    if new_eol {
        joined.push('\n');
    }
    Some(joined)
}

#[cfg(test)]
mod tests {
    use super::apply_patch;

    #[test]
    fn terminating_newline_is_not_context_but_interior_blank_lines_are() {
        for (old, patch, expected) in [
            ("old\n", "@@ -1,1 +1,1 @@\n-old\n+new\n", "new\n"),
            ("a\nb\nc\nd\n", "@@ -2,1 +2,1 @@\n-b\n+B\n", "a\nB\nc\nd\n"),
            ("a\n\nb\n", "@@ -1,3 +1,3 @@\n a\n \n-b\n+B\n", "a\n\nB\n"),
            ("a\n\nb\n", "@@ -1,3 +1,3 @@\n a\n\n-b\n+B\n", "a\n\nB\n"),
            (
                "old",
                "@@ -1,1 +1,1 @@\n-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n",
                "new",
            ),
        ] {
            assert_eq!(
                apply_patch(old, patch).as_deref(),
                Some(expected),
                "{patch:?}"
            );
        }
        assert_eq!(
            apply_patch("other\n", "@@ -1,1 +1,1 @@\n-old\n+new\n"),
            None
        );
    }
}

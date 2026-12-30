use minicode_harness::api::{DiffHunk, EditReceipt, PatchRule, Written};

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
        Written::Unknown | Written::DisplayDiff { .. } | Written::AcpDiff { .. } => None,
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

pub(crate) struct AcpDiffResolution {
    pub(crate) before: State,
    pub(crate) after: State,
    pub(crate) changed_outside: bool,
    pub(crate) no_receipt: bool,
}

fn state_mode(primary: &State, fallback: &State) -> Option<u32> {
    match primary {
        State::Contents { mode, .. } => *mode,
        _ => match fallback {
            State::Contents { mode, .. } => *mode,
            _ => None,
        },
    }
}

fn is_missing_or_empty(state: &State) -> bool {
    match state {
        State::Missing => true,
        State::Contents { bytes, .. } => bytes.is_empty(),
        State::Skipped => false,
    }
}

fn rebuild_from_hunks(diffs: &[DiffHunk], live: &State, mode: Option<u32>) -> Option<State> {
    let State::Contents { bytes, .. } = live else {
        return None;
    };
    let live_text = std::str::from_utf8(bytes).ok()?;
    let mut spans: Vec<(usize, usize, &str)> = Vec::with_capacity(diffs.len());
    for hunk in diffs {
        let old = hunk.old.as_deref()?;
        if hunk.new.is_empty() {
            return None;
        }
        let mut matches = live_text.match_indices(&hunk.new);
        let (start, _) = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        spans.push((start, start + hunk.new.len(), old));
    }
    spans.sort_by_key(|(start, _, _)| *start);
    if spans.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return None;
    }
    let mut rebuilt = String::with_capacity(live_text.len());
    let mut cursor = 0;
    for (start, end, old) in spans {
        rebuilt.push_str(&live_text[cursor..start]);
        rebuilt.push_str(old);
        cursor = end;
    }
    rebuilt.push_str(&live_text[cursor..]);
    Some(sized(rebuilt.into_bytes(), mode))
}

pub(crate) fn resolve_acp_diff(
    diffs: &[DiffHunk],
    pre: &State,
    live: &State,
    known_prior: Option<&State>,
) -> AcpDiffResolution {
    let Some(last) = diffs.last() else {
        return AcpDiffResolution {
            before: pre.clone(),
            after: live.clone(),
            changed_outside: false,
            no_receipt: true,
        };
    };
    let mode = state_mode(live, pre);
    let expected = sized(last.new.as_bytes().to_vec(), mode);
    let chain_valid = diffs
        .windows(2)
        .all(|pair| pair[1].old.as_deref() == Some(pair[0].new.as_str()));
    if expected.same(live) && chain_valid {
        return match &diffs[0].old {
            Some(old) => AcpDiffResolution {
                before: sized(old.as_bytes().to_vec(), mode),
                after: live.clone(),
                changed_outside: false,
                no_receipt: false,
            },
            None => {
                if is_missing_or_empty(pre) {
                    AcpDiffResolution {
                        before: pre.clone(),
                        after: live.clone(),
                        changed_outside: false,
                        no_receipt: false,
                    }
                } else if pre.same(live) {
                    match known_prior {
                        Some(prior) if is_missing_or_empty(prior) => AcpDiffResolution {
                            before: prior.clone(),
                            after: live.clone(),
                            changed_outside: false,
                            no_receipt: false,
                        },
                        Some(prior) => AcpDiffResolution {
                            before: prior.clone(),
                            after: live.clone(),
                            changed_outside: false,
                            no_receipt: true,
                        },
                        None => AcpDiffResolution {
                            before: State::Missing,
                            after: live.clone(),
                            changed_outside: false,
                            no_receipt: false,
                        },
                    }
                } else {
                    AcpDiffResolution {
                        before: pre.clone(),
                        after: live.clone(),
                        changed_outside: false,
                        no_receipt: false,
                    }
                }
            }
        };
    }
    if let Some(rebuilt) = rebuild_from_hunks(diffs, live, mode) {
        if !pre.same(live) && !pre.same(&rebuilt) {
            return AcpDiffResolution {
                before: pre.clone(),
                after: live.clone(),
                changed_outside: true,
                no_receipt: true,
            };
        }
        return AcpDiffResolution {
            before: rebuilt,
            after: live.clone(),
            changed_outside: false,
            no_receipt: false,
        };
    }
    let before = if pre.same(live) {
        known_prior.cloned().unwrap_or(State::Skipped)
    } else {
        pre.clone()
    };
    AcpDiffResolution {
        before,
        after: live.clone(),
        changed_outside: false,
        no_receipt: true,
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
    use minicode_harness::api::DiffHunk;

    use super::{State, apply_patch, resolve_acp_diff};

    fn bytes(text: &str) -> State {
        State::Contents {
            bytes: text.as_bytes().to_vec(),
            mode: None,
        }
    }

    #[test]
    fn acp_diff_rebuilds_exact_and_hunk_originals_and_refuses_ambiguous_hunks() {
        let before_create = resolve_acp_diff(
            &[DiffHunk {
                old: None,
                new: "alpha\nbeta".into(),
            }],
            &State::Missing,
            &bytes("alpha\nbeta"),
            None,
        );
        assert_eq!(before_create.before, State::Missing);
        assert!(!before_create.no_receipt);

        let late_proven_new = resolve_acp_diff(
            &[DiffHunk {
                old: None,
                new: "alpha\nbeta".into(),
            }],
            &bytes("alpha\nbeta"),
            &bytes("alpha\nbeta"),
            Some(&State::Missing),
        );
        assert_eq!(late_proven_new.before, State::Missing);
        assert!(!late_proven_new.no_receipt);

        let late_proven_empty = resolve_acp_diff(
            &[DiffHunk {
                old: None,
                new: "alpha\nbeta".into(),
            }],
            &bytes("alpha\nbeta"),
            &bytes("alpha\nbeta"),
            Some(&bytes("")),
        );
        assert_eq!(late_proven_empty.before, bytes(""));
        assert!(!late_proven_empty.no_receipt);

        let late_unproven = resolve_acp_diff(
            &[DiffHunk {
                old: None,
                new: "alpha\nbeta".into(),
            }],
            &bytes("alpha\nbeta"),
            &bytes("alpha\nbeta"),
            None,
        );
        assert!(late_unproven.no_receipt);
        assert_eq!(late_unproven.before, State::Skipped);

        let mid_write_unproven = resolve_acp_diff(
            &[DiffHunk {
                old: None,
                new: "hello".into(),
            }],
            &bytes("hel"),
            &bytes("hello"),
            None,
        );
        assert!(mid_write_unproven.no_receipt);
        assert_eq!(mid_write_unproven.before, State::Skipped);

        let mid_write_proven_new = resolve_acp_diff(
            &[DiffHunk {
                old: None,
                new: "hello".into(),
            }],
            &bytes("hel"),
            &bytes("hello"),
            Some(&State::Missing),
        );
        assert!(!mid_write_proven_new.no_receipt);
        assert_eq!(mid_write_proven_new.before, State::Missing);

        let empty_snap_unproven = resolve_acp_diff(
            &[DiffHunk {
                old: None,
                new: "hello".into(),
            }],
            &bytes(""),
            &bytes("hello"),
            None,
        );
        assert!(empty_snap_unproven.no_receipt);
        assert_eq!(empty_snap_unproven.before, State::Skipped);

        let empty_snap_proven_new = resolve_acp_diff(
            &[DiffHunk {
                old: None,
                new: "hello".into(),
            }],
            &bytes(""),
            &bytes("hello"),
            Some(&State::Missing),
        );
        assert!(!empty_snap_proven_new.no_receipt);
        assert_eq!(empty_snap_proven_new.before, State::Missing);

        let empty_snap_proven_empty = resolve_acp_diff(
            &[DiffHunk {
                old: None,
                new: "hello".into(),
            }],
            &bytes(""),
            &bytes("hello"),
            Some(&bytes("")),
        );
        assert!(!empty_snap_proven_empty.no_receipt);
        assert_eq!(empty_snap_proven_empty.before, bytes(""));

        let late_with_prior = resolve_acp_diff(
            &[DiffHunk {
                old: None,
                new: "alpha\nbeta".into(),
            }],
            &bytes("alpha\nbeta"),
            &bytes("alpha\nbeta"),
            Some(&bytes("existing")),
        );
        assert!(late_with_prior.no_receipt);
        assert_eq!(late_with_prior.before, State::Skipped);

        let ambig = resolve_acp_diff(
            &[DiffHunk {
                old: Some("dup".into()),
                new: "DUP".into(),
            }],
            &bytes("DUP\nDUP\n"),
            &bytes("DUP\nDUP\n"),
            None,
        );
        assert!(ambig.no_receipt);
        assert_eq!(ambig.before, State::Skipped);

        let hunk_late = resolve_acp_diff(
            &[
                DiffHunk {
                    old: Some("one".into()),
                    new: "ONE".into(),
                },
                DiffHunk {
                    old: Some("two".into()),
                    new: "TWO".into(),
                },
            ],
            &bytes("a\nONE\nb\nTWO"),
            &bytes("a\nONE\nb\nTWO"),
            None,
        );
        assert!(hunk_late.no_receipt);
        assert_eq!(hunk_late.before, State::Skipped);

        let hunk_early = resolve_acp_diff(
            &[
                DiffHunk {
                    old: Some("one".into()),
                    new: "ONE".into(),
                },
                DiffHunk {
                    old: Some("two".into()),
                    new: "TWO".into(),
                },
            ],
            &bytes("a\none\nb\ntwo"),
            &bytes("a\nONE\nb\nTWO"),
            None,
        );
        assert!(!hunk_early.no_receipt);
        assert_eq!(hunk_early.before, bytes("a\none\nb\ntwo"));

        let user_edit_late = resolve_acp_diff(
            &[DiffHunk {
                old: Some("old".into()),
                new: "new".into(),
            }],
            &bytes("my new text"),
            &bytes("my new text"),
            None,
        );
        assert!(user_edit_late.no_receipt);
        assert_eq!(user_edit_late.before, State::Skipped);

        let overlapping_late = resolve_acp_diff(
            &[DiffHunk {
                old: Some("ab".into()),
                new: "aa".into(),
            }],
            &bytes("aaa"),
            &bytes("aaa"),
            None,
        );
        assert!(overlapping_late.no_receipt);
        assert_eq!(overlapping_late.before, State::Skipped);

        let overlapping_early = resolve_acp_diff(
            &[DiffHunk {
                old: Some("ab".into()),
                new: "aa".into(),
            }],
            &bytes("aab"),
            &bytes("aaa"),
            None,
        );
        assert!(overlapping_early.no_receipt);
    }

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

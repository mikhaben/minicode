use std::collections::HashMap;

use minicode_protocol::context::Note;

use super::subagents::utf16_prefix;
use minicode_kernel::{js_space, js_trim};

pub const NOTE_TITLE_UNITS: usize = 200;
pub const UNTITLED: &str = "Untitled";
const HEADING_INDENT: usize = 3;
const HEADING_LEVELS: usize = 6;
const FENCE: &str = "```";
const RULE: &str = "---";

fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn bracketed(chars: &[char], open: usize, shortest: usize) -> Option<(usize, usize)> {
    if chars.get(open) != Some(&'[') {
        return None;
    }
    let close = (open + 1..chars.len()).find(|&at| chars[at] == ']')?;
    if close - open - 1 < shortest || chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let end = (close + 2..chars.len()).find(|&at| chars[at] == ')')?;
    Some((close, end + 1))
}

pub fn unwrap_markdown(value: &str) -> String {
    let chars = value.chars().collect::<Vec<_>>();
    let mut without_images = Vec::with_capacity(chars.len());
    let mut at = 0;
    while at < chars.len() {
        match (chars[at] == '!')
            .then(|| bracketed(&chars, at + 1, 0))
            .flatten()
        {
            Some((_, end)) => at = end,
            None => {
                without_images.push(chars[at]);
                at += 1;
            }
        }
    }
    let mut unlinked = String::with_capacity(value.len());
    let mut at = 0;
    while at < without_images.len() {
        match bracketed(&without_images, at, 1) {
            Some((close, end)) => {
                unlinked.extend(&without_images[at + 1..close]);
                at = end;
            }
            None => {
                unlinked.push(without_images[at]);
                at += 1;
            }
        }
    }
    let plain = unlinked
        .chars()
        .filter(|c| !matches!(c, '*' | '_' | '`'))
        .collect::<String>();
    js_trim(&plain).to_owned()
}

fn heading_at(chars: &[char], start: usize) -> Option<String> {
    let mut at = start;
    while at < chars.len() && at - start < HEADING_INDENT && js_space(chars[at]) {
        at += 1;
    }
    let hashes = chars[at..].iter().take_while(|c| **c == '#').count();
    if hashes == 0 || hashes > HEADING_LEVELS {
        return None;
    }
    at += hashes;
    let spaces = chars[at..].iter().take_while(|c| js_space(**c)).count();
    if spaces == 0 {
        return None;
    }
    at += spaces;
    if at == chars.len() {
        return None;
    }
    let end = (at..chars.len())
        .find(|&end| is_line_terminator(chars[end]))
        .unwrap_or(chars.len());
    Some(chars[at..end].iter().collect())
}

fn first_heading(text: &str) -> Option<String> {
    let chars = text.chars().collect::<Vec<_>>();
    let starts = std::iter::once(0).chain(
        (0..chars.len())
            .filter(|&at| is_line_terminator(chars[at]))
            .map(|at| at + 1),
    );
    for start in starts {
        if let Some(heading) = heading_at(&chars, start) {
            return Some(heading);
        }
    }
    None
}

pub fn note_title(text: &str) -> String {
    if let Some(heading) = first_heading(text) {
        let title = unwrap_markdown(&heading);
        let title = utf16_prefix(&title, NOTE_TITLE_UNITS);
        if !title.is_empty() {
            return title.to_owned();
        }
    }
    let mut in_fence = false;
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim_start_matches(js_space).starts_with(FENCE) {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let trimmed = js_trim(line);
        if trimmed.is_empty() || trimmed == RULE {
            continue;
        }
        let title = unwrap_markdown(trimmed);
        let title = utf16_prefix(&title, NOTE_TITLE_UNITS);
        if !title.is_empty() {
            return title.to_owned();
        }
    }
    UNTITLED.to_owned()
}

pub fn note_source_map(notes: &[Note]) -> HashMap<String, String> {
    notes
        .iter()
        .filter_map(|note| {
            note.source_block_id
                .clone()
                .map(|block| (block, note.id.clone()))
        })
        .collect()
}

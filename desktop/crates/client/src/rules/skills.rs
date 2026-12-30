use std::collections::HashMap;
use std::ops::Range;

use minicode_kernel::js_space;
use minicode_protocol::HarnessId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub start: usize,
    pub end: usize,
    pub query: String,
}

pub fn has_native_commands(harness: &HarnessId) -> bool {
    matches!(harness.as_str(), "pi" | "antigravity")
}

pub(crate) fn is_space(unit: u16) -> bool {
    matches!(unit, 0x20 | 0x0a | 0x09 | 0x0d)
}

pub fn is_markdown_blockquote_position(text: &str, position: isize) -> bool {
    let units = text.encode_utf16().collect::<Vec<_>>();
    let position = usize::try_from(position.max(0))
        .unwrap_or(0)
        .min(units.len());
    is_blockquote_at(&units, position)
}

pub(crate) fn is_blockquote_at(units: &[u16], position: usize) -> bool {
    let index = position.min(units.len());
    let searched = (index.saturating_sub(1) + 1).min(units.len());
    let line_start = units[..searched]
        .iter()
        .rposition(|unit| *unit == u16::from(b'\n'))
        .map_or(0, |newline| newline + 1);
    let line = &units[line_start.min(index)..index];
    let spaces = line
        .iter()
        .take_while(|unit| **unit == u16::from(b' '))
        .count();
    spaces <= 3 && line.get(spaces) == Some(&u16::from(b'>'))
}

pub(crate) fn token_at(units: &[u16], cursor: usize, sigil: u8) -> Option<(usize, usize, &[u16])> {
    let cursor = cursor.min(units.len());
    let mut start = cursor;
    while start > 0 && !is_space(units[start - 1]) {
        start -= 1;
    }
    if units.get(start) != Some(&u16::from(sigil)) || is_blockquote_at(units, start) {
        return None;
    }
    let mut end = start + 1;
    while end < units.len() && !is_space(units[end]) {
        end += 1;
    }
    let typed = &units[(start + 1).min(cursor)..cursor];
    Some((start, end, typed))
}

fn is_skill_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn is_slash_query(query: &str, native: bool) -> bool {
    if native {
        return query
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte));
    }
    match query.split_once(':') {
        _ if query.is_empty() => true,
        None => is_skill_word(query),
        Some((skill, rest)) => is_skill_word(skill) && (rest.is_empty() || is_skill_word(rest)),
    }
}

pub fn slash_token_at(text: &str, cursor: usize, native: bool) -> Option<Token> {
    let units = text.encode_utf16().collect::<Vec<_>>();
    let (start, end, typed) = token_at(&units, cursor, b'/')?;
    let query = String::from_utf16_lossy(typed);
    if query.contains(['/', '\\']) || !is_slash_query(&query, native) {
        return None;
    }
    Some(Token { start, end, query })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlashKind {
    Command,
    Skill,
}

pub(crate) fn is_js_space(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(js_space)
}

pub(crate) fn replace_token(text: &str, token: &Token, sigil: char, name: &str) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let start = token.start.min(units.len());
    let end = token.end.clamp(start, units.len());
    let rest = String::from_utf16_lossy(&units[end..]);
    let spacer = if rest.starts_with(' ') { "" } else { " " };
    format!(
        "{}{sigil}{name}{spacer}{rest}",
        String::from_utf16_lossy(&units[..start])
    )
}

pub fn replace_slash_token(text: &str, token: &Token, name: &str) -> String {
    replace_token(text, token, '/', name)
}

pub(crate) fn word_end(units: &[u16], from: usize) -> usize {
    units[from..]
        .iter()
        .position(|unit| is_js_space(*unit))
        .map_or(units.len(), |offset| from + offset)
}

pub(crate) fn starts_word(units: &[u16], at: usize, sigil: u8) -> bool {
    units[at] == u16::from(sigil) && (at == 0 || is_js_space(units[at - 1]))
}

fn is_slash_segment(segment: &str) -> bool {
    segment.split('-').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}

fn is_slash_name(name: &str) -> bool {
    match name.split_once(':') {
        None => is_slash_segment(name),
        Some((skill, rest)) => is_slash_segment(skill) && is_slash_segment(rest),
    }
}

pub fn slash_spans(
    text: &str,
    kinds: &HashMap<String, SlashKind>,
) -> Vec<(Range<usize>, SlashKind)> {
    if kinds.is_empty() {
        return Vec::new();
    }
    let units = text.encode_utf16().collect::<Vec<_>>();
    let mut spans = Vec::new();
    let mut at = 0;
    while at < units.len() {
        if starts_word(&units, at, b'/') {
            let end = word_end(&units, at + 1);
            let name = String::from_utf16_lossy(&units[at + 1..end]);
            if is_slash_name(&name) {
                if let Some(kind) = kinds.get(&name)
                    && !is_blockquote_at(&units, at)
                {
                    spans.push((at..end, *kind));
                }
                at = end;
                continue;
            }
        }
        at += 1;
    }
    spans
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlashTextPart {
    pub text: String,
    pub kind: Option<SlashKind>,
}

pub fn slash_text_parts(text: &str, kinds: &HashMap<String, SlashKind>) -> Vec<SlashTextPart> {
    let units = text.encode_utf16().collect::<Vec<_>>();
    let mut parts: Vec<SlashTextPart> = Vec::new();
    let mut push = |range: Range<usize>, kind: Option<SlashKind>| {
        if range.is_empty() {
            return;
        }
        let piece = String::from_utf16_lossy(&units[range]);
        match parts.last_mut() {
            Some(last) if last.kind == kind => last.text.push_str(&piece),
            _ => parts.push(SlashTextPart { text: piece, kind }),
        }
    };
    let mut cursor = 0;
    for (span, kind) in slash_spans(text, kinds) {
        push(cursor..span.start, None);
        cursor = span.end;
        push(span, Some(kind));
    }
    push(cursor..units.len(), None);
    parts
}

#[cfg(test)]
mod tests {
    use minicode_protocol::HarnessId;

    use super::*;

    fn token(start: usize, end: usize, query: &str) -> Option<Token> {
        Some(Token {
            start,
            end,
            query: query.into(),
        })
    }

    fn kinds() -> HashMap<String, SlashKind> {
        [
            ("compact", SlashKind::Command),
            ("review-pr", SlashKind::Skill),
            ("write-docs", SlashKind::Skill),
            ("skill:architect", SlashKind::Skill),
        ]
        .into_iter()
        .map(|(name, kind)| (name.to_owned(), kind))
        .collect()
    }

    fn texts(text: &str, spans: &[(Range<usize>, SlashKind)]) -> Vec<(String, SlashKind)> {
        let units = text.encode_utf16().collect::<Vec<_>>();
        spans
            .iter()
            .map(|(range, kind)| (String::from_utf16_lossy(&units[range.clone()]), *kind))
            .collect()
    }

    #[test]
    fn slash_reads_the_token_the_cursor_is_in() {
        assert_eq!(slash_token_at("/cre", 4, false), token(0, 4, "cre"));
        assert_eq!(
            slash_token_at("please /rev", 11, false),
            token(7, 11, "rev")
        );
        assert_eq!(
            slash_token_at("/skill:arch", 11, false),
            token(0, 11, "skill:arch")
        );
    }

    #[test]
    fn slash_ignores_urls_paths_and_a_closed_token() {
        assert_eq!(slash_token_at("https://example.com", 12, false), None);
        assert_eq!(slash_token_at("/Users/me", 4, false), None);
        assert_eq!(slash_token_at("foo/bar", 4, false), None);
        assert_eq!(slash_token_at("/review-pr now", 14, false), None);
    }

    #[test]
    fn native_commands_allow_capitals_and_underscores() {
        assert_eq!(
            slash_token_at("/Review_Code", 12, true).map(|token| token.query),
            Some("Review_Code".into())
        );
        assert_eq!(slash_token_at("/Review_Code", 12, false), None);
        assert!(has_native_commands(&HarnessId::new("pi")));
        assert!(has_native_commands(&HarnessId::new("antigravity")));
        assert!(!has_native_commands(&HarnessId::new("claude")));
    }

    #[test]
    fn slash_ignores_markdown_blockquotes() {
        let text = "/review-pr\n> /write-docs\n  > /review-pr";
        let at = text.find("/write-docs").expect("token") + 3;
        assert_eq!(slash_token_at(text, at, false), None);
    }

    #[test]
    fn slash_spans_colour_commands_apart_from_skills() {
        let text = "/compact then /review-pr and /skill:architect";
        assert_eq!(
            texts(text, &slash_spans(text, &kinds())),
            [
                ("/compact".to_owned(), SlashKind::Command),
                ("/review-pr".to_owned(), SlashKind::Skill),
                ("/skill:architect".to_owned(), SlashKind::Skill),
            ]
        );
    }

    #[test]
    fn slash_spans_leave_unlisted_words_paths_urls_and_partial_words_plain() {
        let plain = "see /not-a-skill in /usr/bin and https://x.dev/compact";
        assert!(slash_spans(plain, &kinds()).is_empty());
        let text = "/compacted /compact/ /compact";
        assert_eq!(
            texts(text, &slash_spans(text, &kinds())),
            [("/compact".to_owned(), SlashKind::Command)]
        );
        assert!(slash_spans("/compact", &HashMap::new()).is_empty());
    }

    #[test]
    fn slash_spans_skip_blockquotes() {
        let text = "/review-pr\n> /write-docs\n  > /review-pr";
        assert_eq!(slash_spans(text, &kinds()), [(0..10, SlashKind::Skill)]);
    }
}

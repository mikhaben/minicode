use std::ops::Range;

use crate::rules::skills::Token;

pub const AUTOMATION_SIGIL: &str = "@@";
const LINK_OPEN: &str = "[@@";
const LINK_TARGET: &str = "](automation:";
const MAX_QUERY: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutomationMention {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MentionPart {
    Text(String),
    Automation(AutomationMention),
}

fn escaped(name: &str) -> String {
    name.chars()
        .flat_map(|ch| match ch {
            '\\' | ']' => vec!['\\', ch],
            '\n' | '\r' => vec![' '],
            ch => vec![ch],
        })
        .collect()
}

pub fn automation_mention_text(mention: &AutomationMention) -> String {
    format!(
        "{LINK_OPEN}{}{LINK_TARGET}{})",
        escaped(&mention.name),
        mention.id
    )
}

fn is_id_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'
}

fn mention_at(rest: &str) -> Option<(AutomationMention, usize)> {
    let body = rest.strip_prefix(LINK_OPEN)?;
    let mut name = String::new();
    let mut chars = body.char_indices();
    let close = loop {
        let (at, ch) = chars.next()?;
        match ch {
            '\\' => name.push(chars.next()?.1),
            ']' => break at,
            '\n' => return None,
            ch => name.push(ch),
        }
    };
    let target = body[close..].strip_prefix(LINK_TARGET)?;
    let id_len = target.find(|ch: char| !is_id_char(ch))?;
    if id_len == 0 || !target[id_len..].starts_with(')') {
        return None;
    }
    let name = name.trim().to_owned();
    if name.is_empty() {
        return None;
    }
    let consumed = LINK_OPEN.len() + close + LINK_TARGET.len() + id_len + 1;
    Some((
        AutomationMention {
            id: target[..id_len].to_owned(),
            name,
        },
        consumed,
    ))
}

pub fn automation_mention_parts(text: &str) -> Vec<MentionPart> {
    let mut parts = Vec::new();
    let mut plain = String::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        if let Some((mention, consumed)) = mention_at(rest) {
            if !plain.is_empty() {
                parts.push(MentionPart::Text(std::mem::take(&mut plain)));
            }
            parts.push(MentionPart::Automation(mention));
            at += consumed;
            continue;
        }
        let ch = rest.chars().next().expect("a character remains");
        plain.push(ch);
        at += ch.len_utf8();
    }
    if !plain.is_empty() {
        parts.push(MentionPart::Text(plain));
    }
    parts
}

pub fn mentioned_automations(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for part in automation_mention_parts(text) {
        if let MentionPart::Automation(mention) = part
            && !ids.contains(&mention.id)
        {
            ids.push(mention.id);
        }
    }
    ids
}

pub fn readable_text(text: &str) -> String {
    automation_mention_parts(text)
        .into_iter()
        .map(|part| match part {
            MentionPart::Text(text) => text,
            MentionPart::Automation(mention) => mention.name,
        })
        .collect()
}

pub fn composer_text(text: &str) -> (String, Vec<AutomationMention>) {
    let mut out = String::new();
    let mut picks = Vec::new();
    for part in automation_mention_parts(text) {
        match part {
            MentionPart::Text(text) => out.push_str(&text),
            MentionPart::Automation(mention) => {
                out.push_str(AUTOMATION_SIGIL);
                out.push_str(&mention.name);
                picks.push(mention);
            }
        }
    }
    (out, picks)
}

fn is_space(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(char::is_whitespace)
}

fn starts_mention(units: &[u16], at: usize) -> bool {
    units.get(at) == Some(&u16::from(b'@'))
        && units.get(at + 1) == Some(&u16::from(b'@'))
        && (at == 0 || is_space(units[at - 1]))
}

pub fn automation_spans(text: &str, picks: &[AutomationMention]) -> Vec<(Range<usize>, usize)> {
    if picks.is_empty() {
        return Vec::new();
    }
    let units = text.encode_utf16().collect::<Vec<_>>();
    let mut longest: Vec<(usize, Vec<u16>)> = picks
        .iter()
        .enumerate()
        .map(|(index, pick)| (index, pick.name.encode_utf16().collect()))
        .collect();
    longest.sort_by_key(|(_, name)| std::cmp::Reverse(name.len()));
    let mut used = vec![false; picks.len()];
    let mut spans = Vec::new();
    let mut at = 0;
    while at + 1 < units.len() {
        if !starts_mention(&units, at) {
            at += 1;
            continue;
        }
        let after = at + 2;
        let ends_word = |end: usize| end == units.len() || !is_id_unit(units[end]);
        let fits = |name: &Vec<u16>| {
            units.get(after..after + name.len()) == Some(name.as_slice())
                && ends_word(after + name.len())
        };
        let candidates: Vec<&(usize, Vec<u16>)> =
            longest.iter().filter(|(_, name)| fits(name)).collect();
        let Some(length) = candidates.first().map(|(_, name)| name.len()) else {
            at += 2;
            continue;
        };
        let same = candidates
            .iter()
            .filter(|(_, name)| name.len() == length)
            .map(|(index, _)| *index)
            .collect::<Vec<_>>();
        let index = same
            .iter()
            .copied()
            .filter(|index| !used[*index])
            .min()
            .or_else(|| same.iter().copied().min())
            .expect("a candidate fits");
        used[index] = true;
        spans.push((at..after + length, index));
        at = after + length;
    }
    spans
}

fn is_id_unit(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
}

pub fn outgoing_text(text: &str, picks: &[AutomationMention]) -> String {
    let spans = automation_spans(text, picks);
    if spans.is_empty() {
        return text.to_owned();
    }
    let units = text.encode_utf16().collect::<Vec<_>>();
    let mut out = String::new();
    let mut from = 0;
    for (range, index) in spans {
        out.push_str(&String::from_utf16_lossy(&units[from..range.start]));
        out.push_str(&automation_mention_text(&picks[index]));
        from = range.end;
    }
    out.push_str(&String::from_utf16_lossy(&units[from..]));
    out
}

pub fn automation_token_at(text: &str, cursor: usize) -> Option<Token> {
    let units = text.encode_utf16().collect::<Vec<_>>();
    let cursor = cursor.min(units.len());
    let mut at = cursor;
    while at >= 2 {
        at -= 1;
        let unit = units[at];
        if unit == u16::from(b'\n') {
            return None;
        }
        if unit == u16::from(b'@') {
            let start = at.checked_sub(1)?;
            if !starts_mention(&units, start) || cursor - (start + 2) > MAX_QUERY {
                return None;
            }
            return Some(Token {
                start,
                end: cursor,
                query: String::from_utf16_lossy(&units[start + 2..cursor]),
            });
        }
    }
    None
}

pub fn pick_automation(text: &str, token: &Token, name: &str) -> (String, usize) {
    let units = text.encode_utf16().collect::<Vec<_>>();
    let start = token.start.min(units.len());
    let end = token.end.clamp(start, units.len());
    let rest = String::from_utf16_lossy(&units[end..]);
    let spacer = if rest.starts_with(' ') { "" } else { " " };
    let inserted = format!("{AUTOMATION_SIGIL}{name}");
    let caret = start + inserted.encode_utf16().count() + 1;
    (
        format!(
            "{}{inserted}{spacer}{rest}",
            String::from_utf16_lossy(&units[..start])
        ),
        caret,
    )
}

pub fn rank_automations<'a, T>(
    rows: &'a [T],
    name: impl Fn(&T) -> &str,
    query: &str,
) -> Vec<&'a T> {
    let needle = query.trim().to_lowercase();
    rows.iter()
        .filter(|row| name(row).to_lowercase().contains(&needle))
        .collect()
}

#[cfg(test)]
mod tests;

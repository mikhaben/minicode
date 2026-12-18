use super::markdown_frontmatter::split_markdown_frontmatter;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Value {
    Text(String),
    List(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub key: String,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Header {
    Parsed {
        description: String,
        tags: Vec<String>,
    },
    Source {
        source: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SkillDocument {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<Header>,
    pub body: String,
}

fn indent(line: &str) -> usize {
    line.bytes()
        .take_while(|c| matches!(c, b' ' | b'\t'))
        .count()
}
fn comment(line: &str) -> bool {
    line.trim_start_matches([' ', '\t']).starts_with('#')
}
fn list_key(key: &str) -> bool {
    matches!(key, "allowed-tools" | "disallowed-tools" | "tools" | "tags")
}

fn key(line: &str) -> Option<(&str, &str)> {
    let (key, rest) = line.split_once(':')?;
    let key = key.trim_end_matches([' ', '\t']);
    if key.is_empty()
        || !key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
        || matches!(key.as_bytes()[0], b'.' | b'-')
    {
        return None;
    }
    if rest.is_empty() {
        Some((key, ""))
    } else {
        rest.strip_prefix([' ', '\t']).map(|rest| (key, rest))
    }
}

fn without_comment(text: &str) -> &str {
    for (at, c) in text.char_indices() {
        if c == '#'
            && (at == 0 || text.as_bytes()[at - 1] == b' ' || text.as_bytes()[at - 1] == b'\t')
        {
            return text[..at].trim_end_matches([' ', '\t']);
        }
    }
    text
}

fn scalar(text: &str) -> Option<String> {
    let value = text.trim();
    let quote = match value.chars().next() {
        Some('"') => '"',
        Some('\'') => '\'',
        _ => return Some(without_comment(value).to_owned()),
    };
    let mut chars = value[1..].char_indices().peekable();
    let mut result = String::new();
    while let Some((at, c)) = chars.next() {
        if c == quote {
            if quote == '\'' && chars.peek().is_some_and(|(_, c)| *c == '\'') {
                chars.next();
                result.push('\'');
                continue;
            }
            let rest = value[at + 2..].trim_start_matches([' ', '\t']);
            if !rest.is_empty() && !rest.starts_with('#') {
                return None;
            }
            return Some(if quote == '"' {
                result.replace("\\n", "\n").replace("\\t", "\t")
            } else {
                result
            });
        }
        if quote == '"' && c == '\\' {
            let (_, escaped) = chars.next()?;
            if !matches!(escaped, '"' | '\\' | '/') {
                result.push('\\');
            }
            result.push(escaped);
        } else {
            result.push(c);
        }
    }
    None
}

fn split(text: &str, comma: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (at, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if comma && depth == 0 => {
                out.push(text[start..at].trim().to_owned());
                start = at + 1;
            }
            ' ' | '\t' if !comma && depth == 0 => {
                out.push(text[start..at].trim().to_owned());
                start = at + 1;
            }
            _ => {}
        }
    }
    out.push(text[start..].trim().to_owned());
    out.retain(|item| !item.is_empty());
    out
}

fn items(text: &str) -> Vec<String> {
    let list = split(text, true);
    if list.len() > 1 {
        list
    } else {
        split(text, false)
    }
}

fn block_style(text: &str) -> Option<char> {
    let mut chars = text.chars().peekable();
    let style = chars.next()?;
    if !matches!(style, '|' | '>') {
        return None;
    }
    if chars.peek().is_some_and(|c| matches!(c, '+' | '-')) {
        chars.next();
    }
    if chars.peek().is_some_and(|c| c.is_ascii_digit()) {
        chars.next();
    }
    if chars.peek().is_some_and(|c| matches!(c, '+' | '-')) {
        chars.next();
    }
    let rest: String = chars.collect();
    let rest = rest.trim_start_matches([' ', '\t']);
    (rest.is_empty() || rest.starts_with('#')).then_some(style)
}

fn block(style: char, lines: &[&str]) -> String {
    let margin = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| indent(line))
        .min()
        .unwrap_or(0);
    let kept: Vec<_> = lines
        .iter()
        .map(|line| {
            if line.trim().is_empty() {
                ""
            } else {
                &line[margin..]
            }
        })
        .collect();
    if style == '|' {
        return kept.join("\n").trim_end().to_owned();
    }
    let mut text = String::new();
    for line in kept {
        if line.is_empty() {
            text.push('\n');
        } else {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push(' ');
            }
            text.push_str(line);
        }
    }
    text.trim().to_owned()
}

enum Parsed {
    One(Value),
    Nested(Vec<Entry>),
}

fn sequence_line(line: &str) -> Option<(usize, &str)> {
    let margin = indent(line);
    let rest = line[margin..].strip_prefix('-')?;
    if rest.is_empty() {
        Some((margin, ""))
    } else {
        rest.strip_prefix([' ', '\t']).map(|rest| (margin, rest))
    }
}

fn parse_value(key_name: &str, rest: &str, lines: &[&str]) -> Option<Parsed> {
    let head = rest.trim();
    if let Some(style) = block_style(head) {
        return Some(Parsed::One(Value::Text(block(style, lines))));
    }
    let content: Vec<_> = lines
        .iter()
        .copied()
        .filter(|line| !line.trim().is_empty() && !comment(line))
        .collect();
    if head.starts_with('{') {
        return None;
    }
    if head.starts_with('[') {
        let flow = std::iter::once(head)
            .chain(content.iter().map(|line| line.trim()))
            .collect::<Vec<_>>()
            .join(" ");
        let flow = without_comment(&flow);
        let inner = flow.strip_prefix('[')?.strip_suffix(']')?;
        return Some(Parsed::One(Value::List(
            split(inner, true)
                .iter()
                .map(|item| scalar(item))
                .collect::<Option<_>>()?,
        )));
    }
    if head.starts_with(['"', '\'']) {
        return Some(Parsed::One(Value::Text(scalar(
            &std::iter::once(head)
                .chain(content.iter().map(|line| line.trim()))
                .collect::<Vec<_>>()
                .join(" "),
        )?)));
    }
    let text = scalar(head)?;
    if !text.is_empty() {
        let whole = std::iter::once(text.as_str())
            .chain(content.iter().map(|line| line.trim()))
            .collect::<Vec<_>>()
            .join(" ");
        return Some(Parsed::One(if list_key(key_name) {
            Value::List(items(&whole))
        } else {
            Value::Text(whole)
        }));
    }
    if content.is_empty() {
        return Some(Parsed::One(Value::Text(String::new())));
    }
    let sequence: Option<Vec<_>> = content.iter().map(|line| sequence_line(line)).collect();
    if let Some(sequence) = sequence
        && sequence.iter().all(|(margin, _)| *margin == sequence[0].0)
    {
        return Some(Parsed::One(Value::List(
            sequence
                .iter()
                .map(|(_, value)| scalar(value))
                .collect::<Option<_>>()?,
        )));
    }
    let margin = indent(content[0]);
    let mut entries = Vec::new();
    for line in content {
        if indent(line) != margin {
            return None;
        }
        let (key, rest) = key(&line[margin..])?;
        let text = scalar(rest)?;
        if block_style(&text).is_some() || text.starts_with(['[', '{']) {
            return None;
        }
        entries.push(Entry {
            key: key.into(),
            value: if list_key(key) {
                Value::List(items(&text))
            } else {
                Value::Text(text)
            },
        });
    }
    Some(Parsed::Nested(entries))
}

pub fn parse_frontmatter(source: &str) -> Option<Vec<Entry>> {
    let lines: Vec<_> = source
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let mut entries = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        at += 1;
        if line.trim().is_empty() || comment(line) {
            continue;
        }
        let (key, rest) = key(line)?;
        let start = at;
        while at < lines.len()
            && (lines[at].trim().is_empty()
                || lines[at].starts_with([' ', '\t'])
                || sequence_line(lines[at]).is_some())
        {
            at += 1;
        }
        match parse_value(key, rest, &lines[start..at])? {
            Parsed::One(value) => entries.push(Entry {
                key: key.into(),
                value,
            }),
            Parsed::Nested(nested) => entries.extend(nested),
        }
    }
    Some(entries)
}

pub fn skill_document(text: &str) -> SkillDocument {
    let parts = split_markdown_frontmatter(text);
    let body = parts.body.to_owned();
    let Some(source) = parts.metadata else {
        return SkillDocument { header: None, body };
    };
    let Some(entries) = parse_frontmatter(&source) else {
        return SkillDocument {
            header: Some(Header::Source { source }),
            body,
        };
    };
    let mut description = String::new();
    let mut tags = Vec::new();
    for Entry { key, value } in entries {
        if key == "name" {
            continue;
        }
        if key == "description" {
            description = match value {
                Value::Text(text) => text,
                Value::List(list) => list.join(", "),
            };
        } else {
            match value {
                Value::Text(text) if !text.is_empty() => tags.push(format!("{key}: {text}")),
                Value::List(list) => tags.extend(list.into_iter().map(|item| {
                    if key == "allowed-tools" {
                        item
                    } else {
                        format!("{key}: {item}")
                    }
                })),
                _ => {}
            }
        }
    }
    SkillDocument {
        header: Some(Header::Parsed { description, tags }),
        body,
    }
}

pub fn unread_header_markdown(source: &str, body: &str) -> String {
    let longest = source.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}yaml\n{source}\n{fence}\n\n{body}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skill_documents_follow_the_shared_typescript_vectors() {
        let cases: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/core/vectors/skill-document/document.json"
        )))
        .expect("shared skill document vectors");
        for case in cases.as_array().expect("cases") {
            let text = case["input"]["text"].as_str().expect("text");
            assert_eq!(
                serde_json::to_value(skill_document(text)).expect("document"),
                case["output"],
                "{text}"
            );
        }
        let cases: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/core/vectors/skill-document/frontmatter.json"
        )))
        .expect("shared frontmatter vectors");
        for case in cases.as_array().expect("cases") {
            let source = case["input"]["source"].as_str().expect("source");
            assert_eq!(
                serde_json::to_value(parse_frontmatter(source)).expect("frontmatter"),
                case["output"],
                "{source}"
            );
        }
        let cases: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/core/vectors/skill-document/unread-header.json"
        )))
        .expect("shared unread header vectors");
        for case in cases.as_array().expect("cases") {
            let source = case["input"]["source"].as_str().expect("source");
            let body = case["input"]["body"].as_str().expect("body");
            assert_eq!(
                serde_json::to_value(unread_header_markdown(source, body)).expect("unread header"),
                case["output"],
                "{source}"
            );
        }
    }
}

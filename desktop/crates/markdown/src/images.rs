use std::collections::HashMap;

use crate::{Inline, InlineImage, InlineStyle};

fn entities(value: &str) -> String {
    let mut result = String::new();
    let mut tail = value;
    while let Some(at) = tail.find('&') {
        result.push_str(&tail[..at]);
        tail = &tail[at..];
        let Some(end) = tail.find(';') else {
            break;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|value| u32::from_str_radix(value, 16).ok())
                .or_else(|| {
                    entity
                        .strip_prefix('#')
                        .and_then(|value| value.parse::<u32>().ok())
                })
                .and_then(char::from_u32),
        };
        match decoded {
            Some(character) => {
                result.push(character);
                tail = &tail[end + 1..];
            }
            None => {
                result.push('&');
                tail = &tail[1..];
            }
        }
    }
    result.push_str(tail);
    result
}

fn attributes(mut value: &str) -> HashMap<String, String> {
    let mut attributes = HashMap::new();
    loop {
        value = value.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        let end = value
            .find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '>')
            .unwrap_or(value.len());
        if end == 0 {
            break;
        }
        let name = value[..end].to_ascii_lowercase();
        value = value[end..].trim_start();
        if !value.starts_with('=') {
            continue;
        }
        value = value[1..].trim_start();
        let (content, rest) = match value.chars().next() {
            Some(quote @ ('\'' | '"')) => {
                let rest = &value[1..];
                let end = rest.find(quote).unwrap_or(rest.len());
                (&rest[..end], rest.get(end + 1..).unwrap_or(""))
            }
            _ => {
                let end = value
                    .find(|c: char| c.is_ascii_whitespace() || c == '>')
                    .unwrap_or(value.len());
                (&value[..end], &value[end..])
            }
        };
        attributes.entry(name).or_insert_with(|| entities(content));
        value = rest;
    }
    attributes
}

pub(crate) fn html_images(
    html: &str,
    style: InlineStyle,
    link: &Option<String>,
) -> Option<Vec<Inline>> {
    let mut inlines = Vec::new();
    let mut tail = html;
    let mut align = None;
    let mut target = link.clone();
    let mut found = false;
    while let Some(at) = tail.find('<') {
        let text = entities(&tail[..at]);
        if !text.is_empty() {
            inlines.push(Inline {
                text,
                style,
                link: target.clone(),
                image: None,
            });
        }
        tail = &tail[at + 1..];
        let mut quote = None;
        let end = tail.char_indices().find_map(|(at, c)| {
            if quote == Some(c) {
                quote = None;
            } else if quote.is_none() && matches!(c, '\'' | '"') {
                quote = Some(c);
            } else if quote.is_none() && c == '>' {
                return Some(at);
            }
            None
        })?;
        let tag = tail[..end].trim();
        tail = &tail[end + 1..];
        let name_end = tag
            .find(|c: char| c.is_ascii_whitespace() || c == '>')
            .unwrap_or(tag.len());
        let name = tag[..name_end].trim_end_matches('/').to_ascii_lowercase();
        let mut attrs = attributes(&tag[name_end..]);
        match name.as_str() {
            "p" | "div" => align = attrs.remove("align"),
            "/p" | "/div" => align = None,
            "a" => target = attrs.remove("href"),
            "/a" => target = link.clone(),
            "img" => {
                found = true;
                inlines.push(Inline {
                    text: attrs.remove("alt").unwrap_or_default(),
                    style,
                    link: target.clone(),
                    image: Some(InlineImage {
                        source: attrs.remove("src").unwrap_or_default(),
                        title: attrs.remove("title"),
                        width: attrs.remove("width"),
                        height: attrs.remove("height"),
                        align: attrs.remove("align").or_else(|| align.clone()),
                    }),
                });
            }
            _ => {}
        }
    }
    if !tail.is_empty() {
        inlines.push(Inline {
            text: entities(tail),
            style,
            link: target,
            image: None,
        });
    }
    found.then_some(inlines)
}

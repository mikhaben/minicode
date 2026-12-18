use std::fmt;
use std::ops::Range;

use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::Value;
use serde_json::value::RawValue;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the text is not a JSON object")]
pub struct InvalidJson;

#[derive(Clone, PartialEq, Eq)]
pub struct JsonObjectText {
    text: String,
    open: usize,
    close: usize,
    members: Vec<Member>,
}

#[derive(Clone, PartialEq, Eq)]
struct Member {
    key: String,
    start: usize,
    key_end: usize,
    value: Range<usize>,
}

impl fmt::Debug for JsonObjectText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonObjectText")
            .field("keys", &self.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl JsonObjectText {
    pub fn parse(text: impl Into<String>) -> Result<JsonObjectText, InvalidJson> {
        let text = text.into();
        let (open, close, members) = spans(&text).ok_or(InvalidJson)?;
        Ok(JsonObjectText {
            text,
            open,
            close,
            members,
        })
    }

    pub fn empty_pretty() -> JsonObjectText {
        JsonObjectText {
            text: "{\n}\n".to_owned(),
            open: 0,
            close: 2,
            members: Vec::new(),
        }
    }

    pub fn empty_compact() -> JsonObjectText {
        JsonObjectText {
            text: "{}".to_owned(),
            open: 0,
            close: 1,
            members: Vec::new(),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn into_string(self) -> String {
        self.text
    }

    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.members.iter().map(|member| member.key.as_str())
    }

    pub fn has(&self, key: &str) -> bool {
        self.members.iter().any(|member| member.key == key)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.members
            .iter()
            .rev()
            .find(|member| member.key == key)
            .map(|member| &self.text[member.value.clone()])
    }

    pub fn string(&self, key: &str) -> Option<String> {
        serde_json::from_str(self.get(key)?).ok()
    }

    pub fn object(&self, key: &str) -> Option<JsonObjectText> {
        JsonObjectText::parse(self.get(key)?).ok()
    }

    pub fn is_null_or_missing(&self, key: &str) -> bool {
        self.get(key).is_none_or(|raw| raw == "null")
    }

    pub fn set_raw(&mut self, key: &str, raw: &str) -> Result<(), InvalidJson> {
        let raw = serde_json::from_str::<&RawValue>(raw)
            .map_err(|_| InvalidJson)?
            .get();
        let mut text = self.text.clone();
        let occurrences: Vec<Range<usize>> = self
            .members
            .iter()
            .filter(|member| member.key == key)
            .map(|member| member.value.clone())
            .collect();
        if occurrences.is_empty() {
            let at = self.insertion();
            let name = serde_json::to_string(key).map_err(|_| InvalidJson)?;
            text.insert_str(
                at.offset,
                &format!("{}{name}{}{raw}", at.before, at.separator),
            );
        } else {
            for value in occurrences.into_iter().rev() {
                text.replace_range(value, raw);
            }
        }
        *self = JsonObjectText::parse(text)?;
        Ok(())
    }

    pub fn set_value(&mut self, key: &str, value: &Value) -> Result<(), InvalidJson> {
        let raw = match self.indent(key) {
            Some(indent) => serde_json::to_string_pretty(value)
                .map_err(|_| InvalidJson)?
                .replace('\n', &format!("\n{indent}")),
            None => serde_json::to_string(value).map_err(|_| InvalidJson)?,
        };
        self.set_raw(key, &raw)
    }

    pub fn remove(&mut self, key: &str) -> bool {
        let mut removed = false;
        while let Some(index) = self.members.iter().position(|member| member.key == key) {
            let range = self.removal(index);
            let mut text = self.text.clone();
            text.replace_range(range, "");
            match JsonObjectText::parse(text) {
                Ok(edited) => *self = edited,
                Err(InvalidJson) => return removed,
            }
            removed = true;
        }
        removed
    }

    fn removal(&self, index: usize) -> Range<usize> {
        let member = &self.members[index];
        if self.members.len() == 1 {
            self.open + 1..member.value.end
        } else if index == 0 {
            member.start..self.members[1].start
        } else {
            self.members[index - 1].value.end..member.value.end
        }
    }

    fn insertion(&self) -> Insertion {
        match self.members.last() {
            Some(last) => {
                let lead = self.lead(self.members.len() - 1);
                Insertion {
                    offset: last.value.end,
                    before: format!(",{lead}"),
                    separator: self.text[last.key_end..last.value.start].to_owned(),
                }
            }
            None => {
                let inner = &self.text[self.open + 1..self.close];
                match inner.rfind('\n') {
                    Some(newline) => Insertion {
                        offset: self.open + 1,
                        before: format!("\n{}  ", &inner[newline + 1..]),
                        separator: ": ".to_owned(),
                    },
                    None => Insertion {
                        offset: self.open + 1,
                        before: String::new(),
                        separator: ":".to_owned(),
                    },
                }
            }
        }
    }

    fn lead(&self, index: usize) -> &str {
        let from = match index {
            0 => self.open + 1,
            _ => self.members[index - 1].value.end,
        };
        let between = &self.text[from..self.members[index].start];
        between
            .find(',')
            .map_or(between, |comma| &between[comma + 1..])
    }

    fn indent(&self, key: &str) -> Option<String> {
        let line_indent = |lead: &str| {
            lead.rfind('\n')
                .map(|newline| lead[newline + 1..].to_owned())
        };
        match self.members.iter().rposition(|member| member.key == key) {
            Some(index) => line_indent(self.lead(index)),
            None => line_indent(&self.insertion().before),
        }
    }
}

struct Insertion {
    offset: usize,
    before: String,
    separator: String,
}

fn spans(text: &str) -> Option<(usize, usize, Vec<Member>)> {
    let Entries(entries) = serde_json::from_str::<Entries<'_>>(text).ok()?;
    let bytes = text.as_bytes();
    let open = skip_whitespace(bytes, 0);
    if bytes.get(open) != Some(&b'{') {
        return None;
    }
    let mut cursor = open + 1;
    let mut members = Vec::with_capacity(entries.len());
    for (index, (key, raw)) in entries.into_iter().enumerate() {
        let mut at = skip_whitespace(bytes, cursor);
        if index > 0 {
            if bytes.get(at) != Some(&b',') {
                return None;
            }
            at = skip_whitespace(bytes, at + 1);
        }
        if bytes.get(at) != Some(&b'"') {
            return None;
        }
        let key_end = string_end(bytes, at)?;
        let value = offset_in(text, raw.get())?;
        if value.start < key_end {
            return None;
        }
        cursor = value.end;
        members.push(Member {
            key,
            start: at,
            key_end,
            value,
        });
    }
    let close = skip_whitespace(bytes, cursor);
    (bytes.get(close) == Some(&b'}')).then_some((open, close, members))
}

fn offset_in(text: &str, part: &str) -> Option<Range<usize>> {
    let start = (part.as_ptr() as usize).checked_sub(text.as_ptr() as usize)?;
    let end = start.checked_add(part.len())?;
    (end <= text.len()).then_some(start..end)
}

fn skip_whitespace(bytes: &[u8], from: usize) -> usize {
    let mut at = from;
    while matches!(bytes.get(at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        at += 1;
    }
    at
}

fn string_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut at = start + 1;
    loop {
        match bytes.get(at)? {
            b'\\' => at += 2,
            b'"' => return Some(at + 1),
            _ => at += 1,
        }
    }
}

struct Entries<'a>(Vec<(String, &'a RawValue)>);

impl<'de> Deserialize<'de> for Entries<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Members;

        impl<'de> Visitor<'de> for Members {
            type Value = Entries<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entries<'de>, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry::<String, &'de RawValue>()? {
                    entries.push(entry);
                }
                Ok(Entries(entries))
            }
        }

        deserializer.deserialize_map(Members)
    }
}

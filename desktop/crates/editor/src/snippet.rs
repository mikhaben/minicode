use crate::history::EditKind;
use crate::model::{EditorModel, INDENT_UNIT};
use crate::selection::Selection;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snippet {
    pub template: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Parsed {
    text: String,
    fields: Vec<Vec<Range<usize>>>,
}

fn parse(template: &str, indent: &str) -> Parsed {
    let mut text = String::new();
    let mut named: Vec<(String, Vec<Range<usize>>, Option<u32>)> = Vec::new();
    let mut rest = template;
    while let Some(ch) = rest.chars().next() {
        if (ch == '$' || ch == '#')
            && rest[1..].starts_with('{')
            && let Some(close) = rest.find('}')
        {
            let inner = &rest[2..close];
            let (number, name) = match inner.split_once(':') {
                Some((digits, name)) if digits.chars().all(|c| c.is_ascii_digit()) => {
                    (digits.parse::<u32>().ok(), name)
                }
                _ if inner.chars().all(|c| c.is_ascii_digit()) && !inner.is_empty() => {
                    (inner.parse::<u32>().ok(), "")
                }
                _ => (None, inner),
            };
            let start = text.len();
            text.push_str(name);
            let range = start..text.len();
            let key = if name.is_empty() {
                number.map(|n| n.to_string()).unwrap_or_default()
            } else {
                name.to_owned()
            };
            match named
                .iter_mut()
                .find(|(existing, _, _)| !key.is_empty() && *existing == key)
            {
                Some((_, ranges, _)) => ranges.push(range),
                None => named.push((key, vec![range], number)),
            }
            rest = &rest[close + 1..];
            continue;
        }
        match ch {
            '\t' => text.push_str(INDENT_UNIT),
            '\n' => {
                text.push('\n');
                text.push_str(indent);
            }
            '\\' if rest[1..].starts_with(['{', '}', '$', '#', '\\']) => {
                rest = &rest[1..];
                if let Some(next) = rest.chars().next() {
                    text.push(next);
                }
            }
            other => text.push(other),
        }
        rest = &rest[ch.len_utf8()..];
    }
    let mut order: Vec<usize> = (0..named.len()).collect();
    order.sort_by_key(|index| {
        let (key, _, number) = &named[*index];
        (key.is_empty(), number.unwrap_or(u32::MAX), *index)
    });
    let fields = order
        .into_iter()
        .map(|index| named[index].1.clone())
        .collect();
    Parsed { text, fields }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetSession {
    fields: Vec<Vec<Range<usize>>>,
    active: usize,
}

impl SnippetSession {
    pub fn start(
        model: &mut EditorModel,
        from: usize,
        to: usize,
        snippet: &Snippet,
    ) -> Option<Self> {
        let doc = model.doc();
        let line = doc.line_of(from);
        let line_text = doc.line_text(line);
        let indent: String = line_text
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let parsed = parse(&snippet.template, &indent);
        let fields: Vec<Vec<Range<usize>>> = parsed
            .fields
            .iter()
            .map(|ranges| {
                ranges
                    .iter()
                    .map(|r| r.start + from..r.end + from)
                    .collect()
            })
            .collect();
        let first = fields.first().and_then(|ranges| ranges.first()).cloned();
        let after = first
            .clone()
            .map_or(Selection::cursor(from + parsed.text.len()), |r| {
                Selection::new(r.start, r.end)
            });
        model.edit(vec![(from..to, parsed.text)], after, EditKind::Other);
        let session = Self { fields, active: 0 };
        (session.fields.len() > 1 || first.is_some_and(|r| !r.is_empty())).then_some(session)
    }

    pub fn active_ranges(&self) -> &[Range<usize>] {
        self.fields.get(self.active).map_or(&[], Vec::as_slice)
    }

    pub fn fields(&self) -> &[Vec<Range<usize>>] {
        &self.fields
    }

    fn select_active(&self, model: &mut EditorModel) {
        if let Some(range) = self.active_ranges().first() {
            model.set_selection(Selection::new(range.start, range.end));
        }
    }

    pub fn next(&mut self, model: &mut EditorModel) -> bool {
        if self.active + 1 >= self.fields.len() {
            return false;
        }
        self.active += 1;
        self.select_active(model);
        self.active + 1 < self.fields.len() || !self.active_ranges().iter().all(Range::is_empty)
    }

    pub fn prev(&mut self, model: &mut EditorModel) -> bool {
        if self.active == 0 {
            return true;
        }
        self.active -= 1;
        self.select_active(model);
        true
    }

    pub fn replace_selection(&mut self, model: &mut EditorModel, text: &str) -> bool {
        let selection = model.selection().range();
        let Some(primary) = self.active_ranges().first().cloned() else {
            return false;
        };
        if selection.start < primary.start || selection.end > primary.end {
            return false;
        }
        let relative = selection.start - primary.start..selection.end - primary.start;
        let removed = relative.end - relative.start;
        let delta = text.len() as isize - removed as isize;
        let edits: Vec<(Range<usize>, String)> = self.fields[self.active]
            .iter()
            .map(|range| {
                (
                    range.start + relative.start..range.start + relative.end,
                    text.to_owned(),
                )
            })
            .collect();
        let mut points: Vec<usize> = edits.iter().map(|(range, _)| range.start).collect();
        points.sort_unstable();
        let shift = |at: usize, inclusive: bool| {
            let count = points
                .iter()
                .filter(|point| {
                    if inclusive {
                        **point <= at
                    } else {
                        **point < at
                    }
                })
                .count() as isize;
            (at as isize + count * delta) as usize
        };
        let active = self.active;
        for (index, ranges) in self.fields.iter_mut().enumerate() {
            for range in ranges.iter_mut() {
                if index == active {
                    let start = shift(range.start, false);
                    let end = (range.end as isize
                        + points.iter().filter(|p| **p <= range.end).count() as isize * delta)
                        as usize;
                    *range = start..end.max(start);
                } else {
                    *range = shift(range.start, false)..shift(range.end, false);
                }
            }
        }
        let caret = shift(selection.start, false) + text.len();
        model.edit(edits, Selection::cursor(caret), EditKind::Input);
        true
    }
}

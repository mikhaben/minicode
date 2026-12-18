use crate::buffer::Document;
use crate::history::EditKind;
use crate::model::EditorModel;
use crate::selection::Selection;
use fancy_regex::{Regex, RegexBuilder};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub const MATCH_CAP: usize = 999;
pub const SCROLL_MARGIN: f32 = 24.0;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub search: String,
    pub replace: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regexp: bool,
}

pub enum Matcher {
    Literal { needle: String, fold: bool },
    Pattern(Regex),
    Invalid,
    Empty,
}

impl SearchQuery {
    pub fn matcher(&self) -> Matcher {
        if self.search.is_empty() {
            return Matcher::Empty;
        }
        if !self.regexp {
            return Matcher::Literal {
                needle: self.search.clone(),
                fold: !self.case_sensitive,
            };
        }
        RegexBuilder::new(&javascript_regex_pattern(&self.search))
            .case_insensitive(!self.case_sensitive)
            .multi_line(true)
            .build()
            .map_or(Matcher::Invalid, Matcher::Pattern)
    }

    pub fn is_valid(&self) -> bool {
        !matches!(self.matcher(), Matcher::Invalid)
    }
}

fn javascript_regex_pattern(source: &str) -> String {
    let mut pattern = String::new();
    let mut chars = source.chars().peekable();
    let mut class = false;
    let word = "A-Za-z0-9_";
    let space = "\\t-\\r \\u{a0}\\u{1680}\\u{2000}-\\u{200a}\\u{2028}\\u{2029}\\u{202f}\\u{205f}\\u{3000}\\u{feff}";
    while let Some(ch) = chars.next() {
        if ch == '[' {
            if class {
                pattern.push_str("\\[");
            } else {
                pattern.push(ch);
                class = true;
            }
        } else if ch == ']' {
            pattern.push(ch);
            class = false;
        } else if ch == '\\' {
            let Some(escaped) = chars.next() else {
                pattern.push(ch);
                break;
            };
            let part = match escaped {
                'w' | 'W' => Some(word),
                'd' | 'D' => Some("0-9"),
                's' | 'S' => Some(space),
                _ => None,
            };
            if let Some(part) = part {
                let inverse = escaped.is_ascii_uppercase();
                if !class || inverse {
                    pattern.push('[');
                    if inverse {
                        pattern.push('^');
                    }
                }
                pattern.push_str(part);
                if !class || inverse {
                    pattern.push(']');
                }
            } else if escaped == 'b' && class {
                pattern.push_str("\\x08");
            } else if matches!(escaped, 'b' | 'B') && !class {
                let (first, second) = if escaped == 'b' {
                    ("?!", "?=")
                } else {
                    ("?=", "?!")
                };
                pattern.push_str(&format!(
                    "(?:(?<=[{word}])({first}[{word}])|(?<![{word}])({second}[{word}]))"
                ));
            } else {
                pattern.push(ch);
                pattern.push(escaped);
            }
        } else {
            pattern.push(ch);
        }
    }
    pattern
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn whole_word(text: &str, range: &Range<usize>) -> bool {
    let word = |cluster: &str| cluster.chars().any(is_word);
    let before = text[..range.start].graphemes(true).next_back();
    let first = text[range.start..range.end].graphemes(true).next();
    let last = text[range.start..range.end].graphemes(true).next_back();
    let after = text[range.end..].graphemes(true).next();
    let starts = match (before, first) {
        (Some(before), Some(first)) => !(word(before) && word(first)),
        _ => true,
    };
    let ends = match (last, after) {
        (Some(last), Some(after)) => !(word(last) && word(after)),
        _ => true,
    };
    starts && ends
}

pub struct Found {
    pub ranges: Vec<Range<usize>>,
    pub capped: bool,
    imprecise: Vec<Range<usize>>,
}

pub fn find_all(query: &SearchQuery, text: &str, cap: Option<usize>) -> Found {
    let mut ranges = Vec::new();
    let full = |ranges: &Vec<Range<usize>>| cap.is_some_and(|cap| ranges.len() >= cap);
    match query.matcher() {
        Matcher::Empty | Matcher::Invalid => {}
        Matcher::Literal { needle, fold } => {
            let (matches, capped) = minicode_app_client::rules::editor_search::literal_matches(
                text,
                &needle,
                fold,
                cap,
                |range| !query.whole_word || whole_word(text, range),
            );
            return Found {
                ranges: matches
                    .iter()
                    .map(|matched| matched.range.clone())
                    .collect(),
                imprecise: matches
                    .iter()
                    .filter(|matched| !matched.precise)
                    .map(|matched| matched.range.clone())
                    .collect(),
                capped,
            };
        }
        Matcher::Pattern(regex) => {
            let mut at = 0;
            while at <= text.len() {
                let Ok(Some(found)) = regex.find_from_pos(text, at) else {
                    break;
                };
                let range = found.start()..found.end();
                at = if range.is_empty() {
                    text[range.end..]
                        .chars()
                        .next()
                        .map_or(text.len() + 1, |ch| range.end + ch.len_utf8())
                } else {
                    range.end
                };
                if (range.is_empty()
                    && ranges
                        .last()
                        .is_some_and(|previous: &Range<usize>| previous.end >= range.start))
                    || (query.whole_word && !whole_word(text, &range))
                {
                    continue;
                }
                ranges.push(range);
                if full(&ranges) {
                    return Found {
                        ranges,
                        capped: true,
                        imprecise: Vec::new(),
                    };
                }
            }
        }
    }
    Found {
        ranges,
        capped: false,
        imprecise: Vec::new(),
    }
}

pub fn match_index_at_selection(matches: &[Range<usize>], selection: Range<usize>) -> usize {
    matches
        .binary_search_by(|range| {
            range
                .start
                .cmp(&selection.start)
                .then(range.end.cmp(&selection.end))
        })
        .map_or(0, |index| index + 1)
}

pub fn counter_label(query: &SearchQuery, found: &Found, selection: Range<usize>) -> String {
    if query.search.is_empty() {
        return String::new();
    }
    if !query.is_valid() {
        return "Invalid regex".into();
    }
    let total = found.ranges.len();
    if total == 0 {
        return "No results".into();
    }
    let suffix = if found.capped { "+" } else { "" };
    match match_index_at_selection(&found.ranges, selection) {
        0 => format!("{total}{suffix}"),
        current => format!("{current} of {total}{suffix}"),
    }
}

fn replacement(query: &SearchQuery, text: &str, range: &Range<usize>) -> String {
    if !query.regexp {
        return query.replace.clone();
    }
    let Matcher::Pattern(regex) = query.matcher() else {
        return query.replace.clone();
    };
    match regex.captures_from_pos(text, range.start) {
        Ok(Some(captures)) if captures.get(0).is_some_and(|m| m.start() == range.start) => {
            let captures = (0..captures.len())
                .map(|index| captures.get(index).map(|matched| matched.as_str()))
                .collect::<Vec<_>>();
            minicode_app_client::rules::editor_search::expand_regex_replacement(
                &query.replace,
                &captures,
            )
        }
        _ => query.replace.clone(),
    }
}

pub fn find_next(
    model: &mut EditorModel,
    query: &SearchQuery,
    backwards: bool,
) -> Option<Range<usize>> {
    let text = model.text();
    let found = find_all(query, &text, None);
    let selection = model.selection().range();
    let target = if backwards {
        found
            .ranges
            .iter()
            .rev()
            .find(|range| range.end <= selection.start && *range != &selection)
            .or_else(|| found.ranges.last())
    } else {
        found
            .ranges
            .iter()
            .find(|range| range.start >= selection.end && *range != &selection)
            .or_else(|| found.ranges.first())
    }
    .cloned()?;
    model.set_selection(Selection::new(target.start, target.end));
    Some(target)
}

pub fn replace_next(model: &mut EditorModel, query: &SearchQuery) -> bool {
    let text = model.text();
    let found = find_all(query, &text, None);
    let selection = model.selection().range();
    if let Some(current) = found
        .ranges
        .iter()
        .find(|range| **range == selection && !found.imprecise.contains(range))
        .cloned()
    {
        let insert = replacement(query, &text, &current);
        let caret = current.start + insert.len();
        model.edit(
            vec![(current, insert)],
            Selection::cursor(caret),
            EditKind::Other,
        );
        find_next(model, query, false);
        return true;
    }
    find_next(model, query, false).is_some()
}

pub fn replace_all(model: &mut EditorModel, query: &SearchQuery) -> usize {
    let text = model.text();
    let found = find_all(query, &text, None);
    let ranges = found
        .ranges
        .iter()
        .filter(|range| !found.imprecise.contains(range))
        .collect::<Vec<_>>();
    let count = ranges.len();
    if count == 0 {
        return 0;
    }
    let edits: Vec<(Range<usize>, String)> = ranges
        .into_iter()
        .map(|range| (range.clone(), replacement(query, &text, range)))
        .collect();
    let mut delta = 0isize;
    let mut end = 0;
    for (range, insert) in &edits {
        end = (range.start as isize + delta) as usize + insert.len();
        delta += insert.len() as isize - range.len() as isize;
    }
    model.edit(edits, Selection::cursor(end), EditKind::Other);
    count
}

pub fn selection_matches(
    doc: &Document,
    selection: Range<usize>,
    visible: Range<usize>,
) -> Vec<Range<usize>> {
    if selection.is_empty() || doc.line_of(selection.start) != doc.line_of(selection.end) {
        return Vec::new();
    }
    let word = doc.slice(selection.clone());
    if word.chars().count() > 200 || !word.chars().all(is_word) {
        return Vec::new();
    }
    let start = doc.line_start(doc.line_of(visible.start.min(doc.len())));
    let end = doc.line_end(doc.line_of(visible.end.min(doc.len())));
    let text = doc.slice(start..end);
    let query = SearchQuery {
        search: word,
        case_sensitive: true,
        whole_word: true,
        ..SearchQuery::default()
    };
    find_all(&query, &text, None)
        .ranges
        .into_iter()
        .map(|range| range.start + start..range.end + start)
        .filter(|range| *range != selection)
        .collect()
}

pub fn scroll_for_match(match_top: f32, match_bottom: f32, scroll_top: f32, viewport: f32) -> f32 {
    let visible = match_top >= scroll_top && match_bottom <= scroll_top + viewport;
    if visible {
        if match_top < scroll_top + SCROLL_MARGIN {
            return (match_top - SCROLL_MARGIN).max(0.0);
        }
        if match_bottom > scroll_top + viewport - SCROLL_MARGIN {
            return match_bottom + SCROLL_MARGIN - viewport;
        }
        return scroll_top;
    }
    ((match_top + match_bottom) / 2.0 - viewport / 2.0).max(0.0)
}

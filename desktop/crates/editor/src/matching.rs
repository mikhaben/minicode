use crate::buffer::Document;
use minicode_syntax::editor::EditorCategory;
use std::ops::Range;

pub const MAX_SCAN_DISTANCE: usize = 10_000;
const BRACKETS: [char; 6] = ['(', ')', '[', ']', '{', '}'];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BracketMatch {
    pub start: Range<usize>,
    pub end: Option<Range<usize>>,
    pub matched: bool,
}

fn literal_at(runs: &[(Range<usize>, EditorCategory)], at: usize) -> bool {
    let index = runs.partition_point(|(range, _)| range.end <= at);
    runs.get(index).is_some_and(|(range, category)| {
        range.start <= at && matches!(category, EditorCategory::String | EditorCategory::Comment)
    })
}

fn match_from(
    doc: &Document,
    runs: &[(Range<usize>, EditorCategory)],
    at: usize,
    forward: bool,
) -> Option<BracketMatch> {
    let start = if forward {
        at
    } else {
        at.checked_sub(1).map(|_| doc.prev_char_boundary(at))?
    };
    let ch = doc.char_at(start)?;
    let bracket = BRACKETS.iter().position(|b| *b == ch)?;
    if (bracket % 2 == 0) != forward {
        return None;
    }
    let token = start..start + 1;
    let literal = literal_at(runs, start);
    let mut depth = 0usize;
    let mut distance = 0usize;
    let mut pos = start;
    loop {
        if distance > MAX_SCAN_DISTANCE {
            return None;
        }
        let Some(current) = doc.char_at(pos) else {
            break;
        };
        if let Some(found) = BRACKETS.iter().position(|b| *b == current)
            && literal_at(runs, pos) == literal
        {
            if (found % 2 == 0) == forward {
                depth += 1;
            } else if depth == 1 {
                return Some(BracketMatch {
                    start: token,
                    end: Some(pos..pos + 1),
                    matched: found / 2 == bracket / 2,
                });
            } else {
                depth -= 1;
            }
        }
        distance += 1;
        if forward {
            pos = doc.next_char_boundary(pos);
            if pos >= doc.len() {
                break;
            }
        } else {
            if pos == 0 {
                break;
            }
            pos = doc.prev_char_boundary(pos);
        }
    }
    Some(BracketMatch {
        start: token,
        end: None,
        matched: false,
    })
}

pub fn bracket_match(
    doc: &Document,
    runs: &[(Range<usize>, EditorCategory)],
    head: usize,
) -> Option<BracketMatch> {
    match_from(doc, runs, head, false)
        .or_else(|| {
            (head > 0)
                .then(|| match_from(doc, runs, doc.prev_char_boundary(head), true))
                .flatten()
        })
        .or_else(|| match_from(doc, runs, head, true))
        .or_else(|| {
            (head < doc.len())
                .then(|| match_from(doc, runs, doc.next_char_boundary(head), false))
                .flatten()
        })
}

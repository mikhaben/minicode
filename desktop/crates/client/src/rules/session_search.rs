use std::collections::{HashMap, HashSet};

use minicode_protocol::history::{SearchHitKind, SessionSearchHit, SessionSearchResult};
use unicode_general_category::{GeneralCategory, get_general_category};
use unicode_normalization::UnicodeNormalization;

use minicode_kernel::{js_space, js_trim};

pub const SESSION_SEARCH_DEBOUNCE_MS: u64 = 200;
pub const SESSION_MESSAGE_SEARCH_LIMIT_NOTE: &str = "Server search limits: 80 total / 40 message hits per word and machine. Local title matches are not limited.";

fn is_mark(c: char) -> bool {
    matches!(
        get_general_category(c),
        GeneralCategory::NonspacingMark
            | GeneralCategory::SpacingMark
            | GeneralCategory::EnclosingMark
    )
}

fn is_word_char(c: char) -> bool {
    c == '_'
        || matches!(
            get_general_category(c),
            GeneralCategory::UppercaseLetter
                | GeneralCategory::LowercaseLetter
                | GeneralCategory::TitlecaseLetter
                | GeneralCategory::ModifierLetter
                | GeneralCategory::OtherLetter
                | GeneralCategory::DecimalNumber
                | GeneralCategory::LetterNumber
                | GeneralCategory::OtherNumber
        )
}

pub fn normalize_session_search(text: &str) -> String {
    let lowered = text
        .nfd()
        .filter(|c| !is_mark(*c))
        .collect::<String>()
        .to_lowercase();
    js_trim(&lowered)
        .split(js_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchTitle {
    pub title: String,
    pub words: Vec<String>,
}

impl SearchTitle {
    pub fn new(title: &str) -> SearchTitle {
        let title = normalize_session_search(title);
        let words = title
            .split(|c: char| !is_word_char(c))
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect();
        SearchTitle { title, words }
    }
}

pub fn rank_session_search<'r, T>(
    rows: &'r [T],
    titles: &[SearchTitle],
    query: &str,
    message_match: impl Fn(&T) -> bool,
) -> Vec<&'r T> {
    let needle = normalize_session_search(query);
    if needle.is_empty() {
        return rows.iter().collect();
    }
    let words: Vec<&str> = needle.split(' ').collect();
    let mut buckets: [Vec<&T>; 5] = Default::default();
    for (row, title) in rows.iter().zip(titles) {
        let bucket = if title.title == needle {
            0
        } else if title.title.starts_with(&needle) {
            1
        } else if words
            .iter()
            .all(|word| title.words.iter().any(|part| part.starts_with(word)))
        {
            2
        } else if title.title.contains(&needle) {
            3
        } else if message_match(row) {
            4
        } else {
            continue;
        };
        buckets[bucket].push(row);
    }
    buckets.into_iter().flatten().collect()
}

pub fn message_search_terms(query: &str) -> Vec<(String, String)> {
    let mut terms: Vec<(String, String)> = Vec::new();
    for raw in js_trim(query)
        .split(js_space)
        .filter(|word| !word.is_empty())
    {
        let word = normalize_session_search(raw);
        match terms.iter_mut().find(|(known, _)| *known == word) {
            Some(term) => term.1 = raw.to_owned(),
            None => terms.push((word, raw.to_owned())),
        }
    }
    terms
}

pub fn merge_message_matches(
    terms: &[(String, String)],
    results: &[SessionSearchResult],
) -> SessionSearchResult {
    if terms.is_empty() {
        return SessionSearchResult::default();
    }
    let mut order: Vec<String> = Vec::new();
    let mut candidates: HashMap<String, (SessionSearchHit, HashSet<&str>, String)> = HashMap::new();
    for ((word, _), result) in terms.iter().zip(results) {
        for hit in &result.hits {
            if hit.kind != SearchHitKind::Message {
                continue;
            }
            let candidate = candidates.entry(hit.session_id.clone()).or_insert_with(|| {
                order.push(hit.session_id.clone());
                (
                    hit.clone(),
                    HashSet::new(),
                    normalize_session_search(&hit.title),
                )
            });
            candidate.1.insert(word.as_str());
        }
    }
    SessionSearchResult {
        hits: order
            .into_iter()
            .filter_map(|session_id| candidates.remove(&session_id))
            .filter(|(_, words, title)| {
                terms
                    .iter()
                    .all(|(word, _)| words.contains(word.as_str()) || title.contains(word.as_str()))
            })
            .map(|(hit, _, _)| hit)
            .collect(),
        truncated: results.iter().any(|result| result.truncated),
    }
}

fn fold(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(single), None) => single,
        _ => c,
    }
}

pub fn term_ranges(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    let mut words: Vec<Vec<char>> = Vec::new();
    for word in js_trim(query)
        .split(js_space)
        .filter(|word| !word.is_empty())
    {
        let word: Vec<char> = word.chars().collect();
        if !words.contains(&word) {
            words.push(word);
        }
    }
    words.sort_by_key(|word| std::cmp::Reverse(word.iter().map(|c| c.len_utf16()).sum::<usize>()));
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut ranges = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let found = words.iter().find(|word| {
            at + word.len() <= chars.len()
                && word
                    .iter()
                    .zip(&chars[at..])
                    .all(|(want, (_, have))| fold(*want) == fold(*have))
        });
        match found {
            Some(word) => {
                let end = chars
                    .get(at + word.len())
                    .map_or(text.len(), |(index, _)| *index);
                ranges.push(chars[at].0..end);
                at += word.len();
            }
            None => at += 1,
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::term_ranges;

    fn marked(text: &str, query: &str) -> Vec<String> {
        term_ranges(text, query)
            .into_iter()
            .map(|range| text[range].to_owned())
            .collect()
    }

    #[test]
    fn every_query_word_is_marked_ignoring_case_and_the_longer_overlap_wins() {
        assert_eq!(
            marked("Booked the Hotel in Paris, hotels nearby", "hotel PARIS"),
            ["Hotel", "Paris", "hotel"]
        );
        assert_eq!(marked("hotels", "hotel hotels"), ["hotels"]);
        assert_eq!(marked("Ünïcode ÜNÏ", "ünï"), ["Ünï", "ÜNÏ"]);
        assert!(marked("anything", "   ").is_empty());
    }
}

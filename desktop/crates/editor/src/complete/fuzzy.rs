use std::cmp::Ordering;
use std::collections::HashMap;

use minicode_app_client::rules::collation::locale_compare;
use serde::Deserialize;

use super::Completion;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Ranking {
    pub boost: Option<f64>,
    pub sort_text: Option<String>,
    pub section: Option<Section>,
    pub info: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Section {
    Name(String),
    Ranked {
        name: String,
        rank: Option<SectionRank>,
    },
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum SectionRank {
    Number(f64),
    Named(String),
}

impl Section {
    fn name(&self) -> &str {
        match self {
            Self::Name(name) | Self::Ranked { name, .. } => name,
        }
    }

    fn dynamic(&self) -> bool {
        matches!(self, Self::Ranked { rank: Some(SectionRank::Named(rank)), .. } if rank == "dynamic")
    }

    fn rank(&self) -> f64 {
        match self {
            Self::Ranked {
                rank: Some(SectionRank::Number(rank)),
                ..
            } => *rank,
            _ => 1e9,
        }
    }
}

#[derive(Debug, PartialEq, Deserialize)]
struct Match {
    score: i64,
    ranges: Vec<usize>,
}

struct FuzzyMatcher {
    pattern: Vec<u16>,
    chars: Vec<u32>,
    folded: Vec<u32>,
    any: Vec<usize>,
    by_word: Vec<usize>,
    astral: bool,
}

fn point_at(text: &[u16], at: usize) -> (u32, usize) {
    let first = u32::from(text[at]);
    if (0xd800..=0xdbff).contains(&first)
        && let Some(second) = text.get(at + 1).copied().map(u32::from)
        && (0xdc00..=0xdfff).contains(&second)
    {
        (0x10000 + ((first - 0xd800) << 10) + second - 0xdc00, 2)
    } else {
        (first, 1)
    }
}

fn put(positions: &mut Vec<usize>, index: usize, position: usize) {
    if index < positions.len() {
        positions[index] = position;
    } else {
        positions.push(position);
    }
}

fn character_type(point: u32) -> u8 {
    if point < 0xff {
        match point {
            48..=57 | 97..=122 => 2,
            65..=90 => 1,
            _ => 0,
        }
    } else {
        let ch = char::from_u32(point).expect("a Unicode completion character");
        let text = ch.to_string();
        if text != ch.to_lowercase().collect::<String>() {
            1
        } else if text != ch.to_uppercase().collect::<String>() {
            2
        } else {
            0
        }
    }
}

impl FuzzyMatcher {
    fn new(pattern: &str) -> Self {
        let chars = pattern.chars().map(u32::from).collect::<Vec<_>>();
        let folded = pattern
            .chars()
            .map(|ch| {
                let upper = ch.to_uppercase().collect::<String>();
                if upper == ch.to_string() {
                    u32::from(ch.to_lowercase().next().expect("lowercase character"))
                } else {
                    u32::from(upper.chars().next().expect("uppercase character"))
                }
            })
            .collect();
        let pattern = pattern.encode_utf16().collect::<Vec<_>>();
        Self {
            astral: pattern.len() != chars.len(),
            pattern,
            chars,
            folded,
            any: Vec::new(),
            by_word: Vec::new(),
        }
    }

    fn result(&self, score: i64, positions: &[usize], word: &[u16]) -> Match {
        let mut ranges = Vec::new();
        for &position in positions {
            let end = position
                + if self.astral {
                    point_at(word, position).1
                } else {
                    1
                };
            if ranges.last() == Some(&position) {
                *ranges.last_mut().expect("the adjacent range") = end;
            } else {
                ranges.extend([position, end]);
            }
        }
        Match {
            score: score - word.len() as i64,
            ranges,
        }
    }

    fn match_word(&mut self, text: &str) -> Option<Match> {
        let word = text.encode_utf16().collect::<Vec<_>>();
        let ret = |score, from, to| {
            Some(Match {
                score,
                ranges: vec![from, to],
            })
        };
        if self.pattern.is_empty() {
            return Some(Match {
                score: -100,
                ranges: Vec::new(),
            });
        }
        if word.len() < self.pattern.len() {
            return None;
        }
        if self.chars.len() == 1 {
            let (first, size) = point_at(&word, 0);
            let mut score = if size == word.len() { 0 } else { -100 };
            if first != self.chars[0] {
                if first != self.folded[0] {
                    return None;
                }
                score -= 200;
            }
            return ret(score, 0, size);
        }
        let direct = word
            .windows(self.pattern.len())
            .position(|part| part == self.pattern);
        if direct == Some(0) {
            return ret(
                if word.len() == self.pattern.len() {
                    0
                } else {
                    -100
                },
                0,
                self.pattern.len(),
            );
        }
        let len = self.chars.len();
        let end = word.len().min(200);
        if direct.is_none() {
            let (mut at, mut any_to) = (0, 0);
            while at < end && any_to < len {
                let (next, size) = point_at(&word, at);
                if next == self.chars[any_to] || next == self.folded[any_to] {
                    put(&mut self.any, any_to, at);
                    any_to += 1;
                }
                at += size;
            }
            if any_to < len {
                return None;
            }
        }
        let (mut by_word_to, mut by_word_folded) = (0, false);
        let (mut adjacent_to, mut adjacent_start, mut adjacent_end) = (0, 0, 0);
        let has_lower = text.bytes().any(|ch| ch.is_ascii_lowercase());
        let mut word_adjacent = true;
        let (mut at, mut previous_type) = (0, 0);
        while at < end && by_word_to < len {
            let (next, size) = point_at(&word, at);
            if direct.is_none() && adjacent_to < len {
                if next == self.chars[adjacent_to] || next == self.folded[adjacent_to] {
                    if adjacent_to == 0 {
                        adjacent_start = at;
                    }
                    adjacent_end = at + 1;
                    adjacent_to += 1;
                } else {
                    adjacent_to = 0;
                }
            }
            let kind = character_type(next);
            if at == 0 || kind == 1 && has_lower || previous_type == 0 && kind != 0 {
                let exact = self.chars[by_word_to] == next;
                let folded = self.folded[by_word_to] == next;
                if exact || folded {
                    if !exact {
                        by_word_folded = true;
                    }
                    put(&mut self.by_word, by_word_to, at);
                    by_word_to += 1;
                } else if !self.by_word.is_empty() {
                    word_adjacent = false;
                }
            }
            previous_type = kind;
            at += size;
        }
        let fold_penalty = if by_word_folded { -200 } else { 0 };
        if by_word_to == len && self.by_word[0] == 0 && word_adjacent {
            return Some(self.result(-100 + fold_penalty, &self.by_word, &word));
        }
        if adjacent_to == len && adjacent_start == 0 {
            return ret(
                -200 - word.len() as i64 + if adjacent_end == word.len() { 0 } else { -100 },
                0,
                adjacent_end,
            );
        }
        if let Some(direct) = direct {
            return ret(
                -700 - word.len() as i64,
                direct,
                direct + self.pattern.len(),
            );
        }
        if adjacent_to == len {
            return ret(-900 - word.len() as i64, adjacent_start, adjacent_end);
        }
        if by_word_to == len {
            return Some(self.result(
                -800 + fold_penalty + if word_adjacent { 0 } else { -1100 },
                &self.by_word,
                &word,
            ));
        }
        if len == 2 {
            None
        } else {
            Some(self.result(
                if self.any[0] != 0 { -2000 } else { -1300 },
                &self.any,
                &word,
            ))
        }
    }
}

#[derive(Debug, PartialEq, Deserialize)]
struct Ranked {
    index: usize,
    score: f64,
    ranges: Vec<usize>,
}

fn label(option: &Completion) -> &str {
    option
        .ranking
        .sort_text
        .as_deref()
        .filter(|text| !text.is_empty())
        .unwrap_or(&option.label)
}

fn section(option: &Completion) -> Option<&Section> {
    option
        .ranking
        .section
        .as_ref()
        .filter(|section| !matches!(section, Section::Name(name) if name.is_empty()))
}

fn preference(option: &Completion) -> f64 {
    let applied = option.explicit_apply
        && !matches!(&option.apply, super::Apply::Text(text) if text.is_empty());
    option.ranking.boost.unwrap_or(0.) * 100.
        + if applied { 10. } else { 0. }
        + if option.ranking.info { 5. } else { 0. }
        + if option.kind.is_empty() { 0. } else { 1. }
}

fn sort_ranked(pattern: &str, options: &[Completion]) -> Vec<Ranked> {
    let mut matcher = FuzzyMatcher::new(pattern);
    let mut sections = Vec::<Section>::new();
    let mut dynamic = HashMap::<String, f64>::new();
    let mut ranked = options
        .iter()
        .enumerate()
        .filter_map(|(index, option)| {
            let found = matcher.match_word(&option.label)?;
            let score = found.score as f64 + option.ranking.boost.unwrap_or(0.);
            if let Some(section) = section(option) {
                if !sections.iter().any(|seen| seen.name() == section.name()) {
                    sections.push(section.clone());
                }
                if section.dynamic() {
                    let previous = dynamic
                        .get(section.name())
                        .copied()
                        .filter(|score| *score != 0.)
                        .unwrap_or(-1e9);
                    dynamic.insert(section.name().to_owned(), score.max(previous));
                }
            }
            Some(Ranked {
                index,
                score,
                ranges: found.ranges,
            })
        })
        .collect::<Vec<_>>();
    sections.sort_by(|a, b| {
        let score = if a.dynamic() && b.dynamic() {
            dynamic[b.name()]
                .partial_cmp(&dynamic[a.name()])
                .unwrap_or(Ordering::Equal)
        } else {
            Ordering::Equal
        };
        score
            .then_with(|| a.rank().partial_cmp(&b.rank()).unwrap_or(Ordering::Equal))
            .then_with(|| a.name().encode_utf16().cmp(b.name().encode_utf16()))
    });
    for option in &mut ranked {
        if let Some(section) = section(&options[option.index]) {
            let position = sections
                .iter()
                .position(|entry| entry.name() == section.name())
                .expect("a matched section");
            option.score -= (position + 1) as f64 * 1e5;
        }
    }
    ranked.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| locale_compare(label(&options[a.index]), label(&options[b.index])))
    });
    let mut result: Vec<Ranked> = Vec::new();
    let mut previous: Option<usize> = None;
    for option in ranked {
        let current = &options[option.index];
        let duplicate = previous.is_some_and(|index| {
            let previous = &options[index];
            previous.label == current.label
                && previous.detail == current.detail
                && previous.explicit_detail == current.explicit_detail
                && (!previous.explicit_kind
                    || !current.explicit_kind
                    || previous.kind == current.kind)
                && previous.explicit_apply == current.explicit_apply
                && previous.apply == current.apply
                && previous.ranking.boost == current.ranking.boost
        });
        if !duplicate {
            result.push(Ranked {
                index: option.index,
                score: option.score,
                ranges: option.ranges.clone(),
            });
        } else if preference(current)
            > preference(&options[previous.expect("a duplicate predecessor")])
        {
            *result.last_mut().expect("a retained duplicate") = Ranked {
                index: option.index,
                score: option.score,
                ranges: option.ranges.clone(),
            };
        }
        previous = Some(option.index);
    }
    result
}

pub(super) fn sort_options(pattern: &str, options: Vec<Completion>) -> Vec<Completion> {
    sort_ranked(pattern, &options)
        .into_iter()
        .map(|ranked| options[ranked.index].clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::complete::Apply;

    #[derive(Deserialize)]
    struct Cases {
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Case {
        pattern: String,
        options: Vec<Input>,
        matches: Vec<Option<Match>>,
        ranked: Vec<Ranked>,
    }

    #[derive(Deserialize)]
    struct Input {
        label: String,
        #[serde(rename = "type")]
        kind: Option<String>,
        detail: Option<String>,
        apply: Option<String>,
        info: Option<String>,
        #[serde(flatten)]
        ranking: Ranking,
    }

    #[test]
    fn matching_and_ranking_replay_the_installed_codemirror_functions() {
        let cases: Cases = serde_json::from_str(include_str!("../../tests/fuzzy_cases.json"))
            .expect("fixed CodeMirror cases");
        for case in cases.cases {
            let mut matcher = FuzzyMatcher::new(&case.pattern);
            let matches = case
                .options
                .iter()
                .map(|option| matcher.match_word(&option.label))
                .collect::<Vec<_>>();
            assert_eq!(matches, case.matches, "query {:?}", case.pattern);
            let options = case
                .options
                .into_iter()
                .map(|option| {
                    let mut ranking = option.ranking;
                    ranking.info = option.info.is_some_and(|info| !info.is_empty());
                    Completion {
                        explicit_apply: option.apply.is_some(),
                        explicit_kind: option.kind.is_some(),
                        explicit_detail: option.detail.is_some(),
                        apply: Apply::Text(option.apply.unwrap_or_else(|| option.label.clone())),
                        label: option.label,
                        kind: option.kind.unwrap_or_default(),
                        detail: option.detail.unwrap_or_default(),
                        ranking,
                    }
                })
                .collect::<Vec<_>>();
            assert_eq!(
                sort_ranked(&case.pattern, &options),
                case.ranked,
                "query {:?}",
                case.pattern
            );
        }
    }
}

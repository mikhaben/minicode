use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use serde::Serialize;

use super::collation::locale_compare;
use super::paths::join_path;
use minicode_display::mentions::ProjectFile;
use minicode_kernel::{js_space, js_trim};

pub const MAX_RECENTS: usize = 30;
pub const MAX_RESULTS: usize = 80;
const NAME_BONUS: i64 = 400;
const RECENCY_WEIGHT: i64 = 8;
const CONSECUTIVE_WEIGHT: i64 = 4;
const BREAK_BONUS: i64 = 14;
const CAMEL_BONUS: i64 = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FuzzyHit {
    pub score: i64,
    pub positions: Vec<usize>,
}

fn lower_units(text: &str) -> Vec<u16> {
    text.to_lowercase().encode_utf16().collect()
}

fn is_break(unit: u16) -> bool {
    matches!(
        char::from_u32(u32::from(unit)),
        Some('/' | '\\' | '-' | '_' | '.' | ' ')
    )
}

fn is_upper(unit: u16) -> bool {
    (u16::from(b'A')..=u16::from(b'Z')).contains(&unit)
}

fn is_ascii_js_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C)
}

fn is_ascii_break(byte: u8) -> bool {
    matches!(byte, b'/' | b'\\' | b'-' | b'_' | b'.' | b' ')
}

struct AsciiTokens {
    tokens: Vec<Vec<u8>>,
}

impl AsciiTokens {
    fn parse(query: &str) -> Option<Self> {
        if !query.is_ascii() {
            return None;
        }
        let bytes = query.as_bytes();
        let mut tokens = Vec::new();
        let mut start = None;
        for (idx, &byte) in bytes.iter().enumerate() {
            if is_ascii_js_space(byte) {
                if let Some(begin) = start.take() {
                    tokens.push(
                        bytes[begin..idx]
                            .iter()
                            .map(u8::to_ascii_lowercase)
                            .collect(),
                    );
                }
            } else if start.is_none() {
                start = Some(idx);
            }
        }
        if let Some(begin) = start {
            tokens.push(bytes[begin..].iter().map(u8::to_ascii_lowercase).collect());
        }
        Some(Self { tokens })
    }
}

fn score_ascii_token(needle: &[u8], hay_lower: &[u8], hay_original: &[u8]) -> Option<i64> {
    if needle.is_empty() {
        return Some(0);
    }
    if needle.len() > hay_lower.len() {
        return None;
    }
    let mut score: i64 = 0;
    let mut consecutive: i64 = 0;
    let mut qi = 0;
    for (index, &byte) in hay_lower.iter().enumerate() {
        if qi >= needle.len() {
            break;
        }
        if byte != needle[qi] {
            consecutive = 0;
            continue;
        }
        consecutive += 1;
        score += 1 + consecutive * CONSECUTIVE_WEIGHT;
        if index == 0 || is_ascii_break(hay_original[index - 1]) {
            score += BREAK_BONUS;
        } else if hay_original[index].is_ascii_uppercase()
            && !hay_original[index - 1].is_ascii_uppercase()
        {
            score += CAMEL_BONUS;
        }
        qi += 1;
    }
    if qi != needle.len() {
        return None;
    }
    score -= i64::try_from(hay_lower.len()).unwrap_or(i64::MAX)
        - i64::try_from(needle.len()).unwrap_or(0);
    Some(score)
}

fn score_ascii_tokens(tokens: &[Vec<u8>], hay_lower: &[u8], hay_original: &[u8]) -> Option<i64> {
    match tokens {
        [] => Some(0),
        [token] => score_ascii_token(token, hay_lower, hay_original),
        tokens => {
            let mut total = 0;
            for token in tokens {
                total += score_ascii_token(token, hay_lower, hay_original)?;
            }
            Some(total)
        }
    }
}

fn score_ascii_token_in_place(needle: &[u8], hay_original: &[u8]) -> Option<i64> {
    if needle.is_empty() {
        return Some(0);
    }
    if needle.len() > hay_original.len() {
        return None;
    }
    let mut score: i64 = 0;
    let mut consecutive: i64 = 0;
    let mut qi = 0;
    for (index, &byte) in hay_original.iter().enumerate() {
        if qi >= needle.len() {
            break;
        }
        if byte.to_ascii_lowercase() != needle[qi] {
            consecutive = 0;
            continue;
        }
        consecutive += 1;
        score += 1 + consecutive * CONSECUTIVE_WEIGHT;
        if index == 0 || is_ascii_break(hay_original[index - 1]) {
            score += BREAK_BONUS;
        } else if byte.is_ascii_uppercase() && !hay_original[index - 1].is_ascii_uppercase() {
            score += CAMEL_BONUS;
        }
        qi += 1;
    }
    if qi != needle.len() {
        return None;
    }
    score -= i64::try_from(hay_original.len()).unwrap_or(i64::MAX)
        - i64::try_from(needle.len()).unwrap_or(0);
    Some(score)
}

fn match_token(query: &str, text: &str) -> Option<FuzzyHit> {
    if query.is_empty() {
        return Some(FuzzyHit {
            score: 0,
            positions: Vec::new(),
        });
    }
    if query.is_ascii() && text.is_ascii() {
        let needle = query.as_bytes();
        let hay = text.as_bytes();
        if needle.len() > hay.len() {
            return None;
        }
        let mut positions = Vec::with_capacity(needle.len());
        let mut score: i64 = 0;
        let mut consecutive: i64 = 0;
        let mut qi = 0;
        for (index, &byte) in hay.iter().enumerate() {
            if qi >= needle.len() {
                break;
            }
            if !byte.eq_ignore_ascii_case(&needle[qi]) {
                consecutive = 0;
                continue;
            }
            positions.push(index);
            consecutive += 1;
            score += 1 + consecutive * CONSECUTIVE_WEIGHT;
            if index == 0 || is_ascii_break(hay[index - 1]) {
                score += BREAK_BONUS;
            } else if byte.is_ascii_uppercase() && !hay[index - 1].is_ascii_uppercase() {
                score += CAMEL_BONUS;
            }
            qi += 1;
        }
        if qi != needle.len() {
            return None;
        }
        score -=
            i64::try_from(hay.len()).unwrap_or(i64::MAX) - i64::try_from(needle.len()).unwrap_or(0);
        return Some(FuzzyHit { score, positions });
    }
    let needle = lower_units(query);
    let hay = lower_units(text);
    let original: Vec<u16> = text.encode_utf16().collect();
    let mut positions = Vec::new();
    let mut score: i64 = 0;
    let mut consecutive: i64 = 0;
    let mut qi = 0;
    for (index, unit) in hay.iter().enumerate() {
        if qi >= needle.len() {
            break;
        }
        if *unit != needle[qi] {
            consecutive = 0;
            continue;
        }
        positions.push(index);
        consecutive += 1;
        score += 1 + consecutive * CONSECUTIVE_WEIGHT;
        let at = |i: usize| original.get(i).copied().unwrap_or(0);
        if index == 0 || is_break(at(index - 1)) {
            score += BREAK_BONUS;
        } else if is_upper(at(index)) && !is_upper(at(index - 1)) {
            score += CAMEL_BONUS;
        }
        qi += 1;
    }
    if qi != needle.len() {
        return None;
    }
    score -=
        i64::try_from(hay.len()).unwrap_or(i64::MAX) - i64::try_from(needle.len()).unwrap_or(0);
    Some(FuzzyHit { score, positions })
}

pub fn fuzzy_match(query: &str, text: &str) -> Option<FuzzyHit> {
    let tokens: Vec<&str> = query
        .split(js_space)
        .filter(|token| !token.is_empty())
        .collect();
    match tokens.as_slice() {
        [] => Some(FuzzyHit {
            score: 0,
            positions: Vec::new(),
        }),
        [token] => match_token(token, text),
        tokens => {
            let mut score = 0;
            let mut positions = Vec::new();
            for token in tokens {
                let hit = match_token(token, text)?;
                score += hit.score;
                positions.extend(hit.positions);
            }
            positions.sort_unstable();
            Some(FuzzyHit { score, positions })
        }
    }
}

pub fn fuzzy_score(query: &str, text: &str) -> Option<i64> {
    if query.is_ascii() && text.is_ascii() {
        let tokens = AsciiTokens::parse(query)?;
        let hay = text.as_bytes();
        return match tokens.tokens.as_slice() {
            [] => Some(0),
            [token] => score_ascii_token_in_place(token, hay),
            tokens => {
                let mut total = 0;
                for token in tokens {
                    total += score_ascii_token_in_place(token, hay)?;
                }
                Some(total)
            }
        };
    }
    fuzzy_match(query, text).map(|hit| hit.score)
}

pub fn score_path(query: &str, relative: &str, name: &str) -> Option<FuzzyHit> {
    let needle = js_trim(query);
    if needle.is_empty() {
        return Some(FuzzyHit {
            score: 0,
            positions: Vec::new(),
        });
    }
    let offset = relative
        .encode_utf16()
        .count()
        .saturating_sub(name.encode_utf16().count());
    if let Some(hit) = fuzzy_match(needle, name) {
        return Some(FuzzyHit {
            score: hit.score + NAME_BONUS,
            positions: hit
                .positions
                .into_iter()
                .map(|index| index + offset)
                .collect(),
        });
    }
    fuzzy_match(needle, relative)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankedFile {
    pub file: ProjectFile,
    pub score: i64,
    pub positions: Vec<usize>,
}

struct HeapEntry<'a> {
    score: i64,
    utf16_len: usize,
    relative: &'a str,
    index: usize,
}

impl PartialEq for HeapEntry<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.score == other.score
            && self.utf16_len == other.utf16_len
            && self.relative == other.relative
    }
}

impl Eq for HeapEntry<'_> {}

impl Ord for HeapEntry<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .score
            .cmp(&self.score)
            .then_with(|| self.utf16_len.cmp(&other.utf16_len))
            .then_with(|| locale_compare(self.relative, other.relative))
    }
}

impl PartialOrd for HeapEntry<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn push_top_k<'a>(
    heap: &mut BinaryHeap<HeapEntry<'a>>,
    limit: usize,
    score: i64,
    utf16_len: usize,
    relative: &'a str,
    index: usize,
) {
    if limit == 0 {
        return;
    }
    if heap.len() == limit
        && let Some(worst) = heap.peek()
    {
        if score < worst.score || (score == worst.score && utf16_len > worst.utf16_len) {
            return;
        }
        if score == worst.score
            && utf16_len == worst.utf16_len
            && locale_compare(relative, worst.relative) != Ordering::Less
        {
            return;
        }
    }
    heap.push(HeapEntry {
        score,
        utf16_len,
        relative,
        index,
    });
    if heap.len() > limit {
        heap.pop();
    }
}

fn recency_map(recents: &[String]) -> HashMap<&str, usize> {
    let mut recent_rank: HashMap<&str, usize> = HashMap::new();
    for (index, path) in recents.iter().enumerate() {
        recent_rank.insert(path.as_str(), index);
    }
    recent_rank
}

fn recency_score(recent_rank: &HashMap<&str, usize>, path: &str) -> i64 {
    recent_rank.get(path).map_or(0, |rank| {
        (i64::try_from(MAX_RECENTS).unwrap_or(0) - i64::try_from(*rank).unwrap_or(0))
            * RECENCY_WEIGHT
    })
}

pub struct IndexedFile {
    relative: String,
    name_start: usize,
    path: String,
    relative_utf16_len: usize,
    ascii_lower_relative: Option<Box<[u8]>>,
}

impl IndexedFile {
    pub fn name(&self) -> &str {
        &self.relative[self.name_start..]
    }

    pub fn relative(&self) -> &str {
        &self.relative
    }

    pub fn path(&self) -> &str {
        &self.path
    }
}

#[derive(Default)]
pub struct ProjectFileIndex {
    entries: Vec<IndexedFile>,
}

impl ProjectFileIndex {
    pub fn from_relative_paths(cwd: &str, files: Vec<String>) -> Self {
        let mut entries = Vec::with_capacity(files.len());
        for relative in files {
            let name_start = relative.rfind('/').map_or(0, |slash| slash + 1);
            let path = join_path(cwd, &relative);
            let is_ascii = relative.is_ascii();
            let relative_utf16_len = if is_ascii {
                relative.len()
            } else {
                relative.encode_utf16().count()
            };
            let ascii_lower_relative = is_ascii.then(|| {
                relative
                    .bytes()
                    .map(|byte| byte.to_ascii_lowercase())
                    .collect::<Vec<_>>()
                    .into_boxed_slice()
            });
            entries.push(IndexedFile {
                relative,
                name_start,
                path,
                relative_utf16_len,
                ascii_lower_relative,
            });
        }
        Self { entries }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[IndexedFile] {
        &self.entries
    }

    pub fn rank_indices(&self, query: &str, recents: &[String], limit: usize) -> Vec<(usize, i64)> {
        if limit == 0 {
            return Vec::new();
        }
        let needle = js_trim(query);
        if needle.is_empty() {
            let mut slots: HashMap<&str, usize> = HashMap::new();
            let mut order_len = 0usize;
            for path in recents {
                if !slots.contains_key(path.as_str()) {
                    slots.insert(path.as_str(), order_len);
                    order_len += 1;
                }
            }
            if slots.is_empty() {
                return Vec::new();
            }
            let mut found = vec![None; order_len];
            for (index, file) in self.entries.iter().enumerate() {
                if let Some(&slot) = slots.get(file.path.as_str()) {
                    found[slot] = Some(index);
                }
            }
            return found
                .into_iter()
                .flatten()
                .take(limit)
                .map(|index| (index, 0))
                .collect();
        }
        let recent_rank = recency_map(recents);
        let ascii_tokens = AsciiTokens::parse(needle);
        let mut heap: BinaryHeap<HeapEntry<'_>> = BinaryHeap::with_capacity(limit + 1);
        for (index, file) in self.entries.iter().enumerate() {
            let base_score = match (ascii_tokens.as_ref(), file.ascii_lower_relative.as_deref()) {
                (Some(tokens), Some(lower_rel)) => {
                    let lower_name = &lower_rel[file.name_start..];
                    if let Some(score) =
                        score_ascii_tokens(&tokens.tokens, lower_name, file.name().as_bytes())
                    {
                        score + NAME_BONUS
                    } else if let Some(score) =
                        score_ascii_tokens(&tokens.tokens, lower_rel, file.relative.as_bytes())
                    {
                        score
                    } else {
                        continue;
                    }
                }
                _ => match score_path(needle, &file.relative, file.name()) {
                    Some(hit) => hit.score,
                    None => continue,
                },
            };
            let score = base_score + recency_score(&recent_rank, &file.path);
            push_top_k(
                &mut heap,
                limit,
                score,
                file.relative_utf16_len,
                &file.relative,
                index,
            );
        }
        let mut ordered: Vec<HeapEntry<'_>> = heap.into_iter().collect();
        ordered.sort();
        ordered
            .into_iter()
            .map(|entry| (entry.index, entry.score))
            .collect()
    }
}

pub fn rank_project_files(
    files: &[ProjectFile],
    query: &str,
    recents: &[String],
    limit: usize,
) -> Vec<RankedFile> {
    if limit == 0 {
        return Vec::new();
    }
    let needle = js_trim(query);
    if needle.is_empty() {
        let mut slots: HashMap<&str, usize> = HashMap::new();
        let mut order_len = 0usize;
        for path in recents {
            if !slots.contains_key(path.as_str()) {
                slots.insert(path.as_str(), order_len);
                order_len += 1;
            }
        }
        if slots.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<Option<usize>> = vec![None; order_len];
        for (index, file) in files.iter().enumerate() {
            if let Some(&slot) = slots.get(file.path.as_str()) {
                found[slot] = Some(index);
            }
        }
        return found
            .into_iter()
            .flatten()
            .take(limit)
            .map(|index| RankedFile {
                file: files[index].clone(),
                score: 0,
                positions: Vec::new(),
            })
            .collect();
    }
    let recent_rank = recency_map(recents);
    let ascii_tokens = AsciiTokens::parse(needle);
    let mut heap: BinaryHeap<HeapEntry<'_>> = BinaryHeap::with_capacity(limit + 1);
    for (index, file) in files.iter().enumerate() {
        let utf16_len = if file.relative.is_ascii() {
            file.relative.len()
        } else {
            file.relative.encode_utf16().count()
        };
        let base_score = match ascii_tokens.as_ref() {
            Some(tokens) if file.relative.is_ascii() && file.name.is_ascii() => {
                let score_tokens = |bytes: &[u8]| match tokens.tokens.as_slice() {
                    [] => Some(0),
                    [token] => score_ascii_token_in_place(token, bytes),
                    list => {
                        let mut total = 0;
                        for token in list {
                            total += score_ascii_token_in_place(token, bytes)?;
                        }
                        Some(total)
                    }
                };
                if let Some(score) = score_tokens(file.name.as_bytes()) {
                    score + NAME_BONUS
                } else if let Some(score) = score_tokens(file.relative.as_bytes()) {
                    score
                } else {
                    continue;
                }
            }
            _ => match score_path(needle, &file.relative, &file.name) {
                Some(hit) => hit.score,
                None => continue,
            },
        };
        let score = base_score + recency_score(&recent_rank, &file.path);
        push_top_k(&mut heap, limit, score, utf16_len, &file.relative, index);
    }
    let mut ordered: Vec<HeapEntry<'_>> = heap.into_iter().collect();
    ordered.sort();
    ordered
        .into_iter()
        .map(|entry| {
            let file = &files[entry.index];
            let positions = score_path(needle, &file.relative, &file.name)
                .map(|hit| hit.positions)
                .unwrap_or_default();
            RankedFile {
                file: file.clone(),
                score: entry.score,
                positions,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_file_index_and_fuzzy_score_match_rank_project_files() {
        let cwd = "/repo";
        let rels = vec![
            "src/palette.rs".to_owned(),
            "src/CamelCaseWidget.tsx".to_owned(),
            "src/café_日本語.rs".to_owned(),
            "packages/core/src/alpha_target.ts".to_owned(),
            "packages/core/src/beta_target.ts".to_owned(),
            "a/b/c.rs".to_owned(),
            "a/d/c.rs".to_owned(),
        ];
        let project_files: Vec<ProjectFile> = rels
            .iter()
            .map(|relative| ProjectFile {
                name: relative.rsplit('/').next().unwrap_or(relative).to_owned(),
                path: join_path(cwd, relative),
                relative: relative.clone(),
                is_dir: false,
            })
            .collect();
        let recents = vec![
            join_path(cwd, "packages/core/src/beta_target.ts"),
            join_path(cwd, "src/café_日本語.rs"),
        ];
        let index = ProjectFileIndex::from_relative_paths(cwd, rels);
        for query in ["", "c", "src pal", "CCW", "café", "target", "a c"] {
            let expected = rank_project_files(&project_files, query, &recents, 4);
            let actual: Vec<(String, i64)> = index
                .rank_indices(query, &recents, 4)
                .into_iter()
                .map(|(idx, score)| (index.entries()[idx].relative().to_owned(), score))
                .collect();
            let expected_pairs: Vec<(String, i64)> = expected
                .iter()
                .map(|item| (item.file.relative.clone(), item.score))
                .collect();
            assert_eq!(actual, expected_pairs, "query={query:?}");
            for file in &project_files {
                assert_eq!(
                    fuzzy_score(query, &file.relative),
                    fuzzy_match(query, &file.relative).map(|hit| hit.score)
                );
                assert_eq!(
                    fuzzy_score(query, &file.name),
                    fuzzy_match(query, &file.name).map(|hit| hit.score)
                );
            }
        }
    }
}

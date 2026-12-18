use std::path::{Path, PathBuf};

use unicode_general_category::{GeneralCategory, get_general_category};

use super::{MAX_MATCHES, SearchResult};
use minicode_platform::fs::paths::text;
use minicode_protocol::search::{SearchMatch, SearchOptions};

pub(crate) fn glob_tokens(value: Option<&str>) -> impl Iterator<Item = &str> {
    value
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
}

pub(crate) fn glob_match(input: &str, path: &str) -> bool {
    let mut glob = input;
    while let Some(rest) = glob.strip_prefix("./") {
        glob = rest;
    }
    if glob.contains(['?', '*']) {
        if let Some(prefix) = glob.strip_suffix('*') {
            let prefix = prefix.trim_end_matches('/');
            return path == prefix || in_folder(path, prefix);
        }
        if let Some(suffix) = glob.strip_prefix('*') {
            let suffix = suffix.trim_start_matches('/');
            return path.ends_with(suffix) || path.contains(suffix);
        }
        return path.contains(glob.trim_matches('*'));
    }
    path == glob || in_folder(path, glob)
}

fn in_folder(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.starts_with('/'))
}

pub(crate) fn match_column(line: &str, query: &str, options: &SearchOptions) -> u64 {
    if options.regex {
        return 1;
    }
    let (haystack, needle) = if options.case_sensitive {
        (line.to_owned(), query.to_owned())
    } else {
        (line.to_lowercase(), query.to_lowercase())
    };
    let mut start = 0;
    while let Some(found) = haystack.get(start..).and_then(|rest| rest.find(&needle)) {
        let index = start + found;
        let before = haystack[..index].chars().next_back();
        let after = haystack[index + needle.len()..].chars().next();
        if !options.whole_word || !(before.is_some_and(word) || after.is_some_and(word)) {
            return index as u64 + 1;
        }
        start = index + haystack[index..].chars().next().map_or(1, char::len_utf8);
    }
    0
}

fn word(c: char) -> bool {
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

pub(crate) struct GrepParser {
    root: PathBuf,
    query: String,
    options: SearchOptions,
    pending: Vec<u8>,
    first: Option<usize>,
    second: Option<usize>,
    scanned: usize,
    result: SearchResult,
}

impl GrepParser {
    pub(crate) fn new(root: &Path, query: &str, options: &SearchOptions) -> GrepParser {
        GrepParser {
            root: root.to_owned(),
            query: query.to_owned(),
            options: options.clone(),
            pending: Vec::new(),
            first: None,
            second: None,
            scanned: 0,
            result: SearchResult::default(),
        }
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) -> bool {
        let before = self.result.matches.len();
        self.pending.extend_from_slice(chunk);
        let mut start = 0;
        loop {
            let delimiter = if self.second.is_some() { b'\n' } else { 0 };
            let Some(found) = self.pending[self.scanned..]
                .iter()
                .position(|byte| *byte == delimiter)
            else {
                self.scanned = self.pending.len();
                break;
            };
            let at = self.scanned + found;
            self.scanned = at + 1;
            match (self.first, self.second) {
                (None, _) => self.first = Some(at),
                (Some(_), None) => self.second = Some(at),
                (Some(first), Some(second)) => {
                    self.record(start, first, second, at);
                    start = at + 1;
                    self.first = None;
                    self.second = None;
                }
            }
        }
        if start > 0 {
            self.pending.drain(..start);
            self.scanned -= start;
            self.first = self.first.map(|at| at - start);
            self.second = self.second.map(|at| at - start);
        }
        self.result.matches.len() > before
    }

    fn record(&mut self, start: usize, first: usize, second: usize, end: usize) {
        let relative = String::from_utf8_lossy(&self.pending[start..first]).into_owned();
        if relative.is_empty() || self.result.matches.len() >= MAX_MATCHES {
            return;
        }
        let line = std::str::from_utf8(&self.pending[first + 1..second])
            .ok()
            .and_then(|line| line.parse::<u64>().ok())
            .filter(|line| *line > 0)
            .unwrap_or(1);
        let preview = String::from_utf8_lossy(&self.pending[second + 1..end]).into_owned();
        let column = match match_column(&preview, &self.query, &self.options) {
            0 => 1,
            column => column,
        };
        self.result.matches.push(SearchMatch {
            path: text(&self.root.join(&relative)),
            relative,
            line,
            column,
            preview,
        });
        if self.result.matches.len() >= MAX_MATCHES {
            self.result.truncated = true;
        }
    }

    pub(crate) fn result(&self) -> &SearchResult {
        &self.result
    }

    pub(crate) fn take(&mut self) -> SearchResult {
        std::mem::take(&mut self.result)
    }
}

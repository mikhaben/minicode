use std::collections::{HashMap, HashSet};

use minicode_kernel::js_space;

const MAX_LABEL_UNITS: usize = 120;
const MAX_RELATIVE_UNITS: usize = MAX_LABEL_UNITS * 4;
const LAST_SUFFIX: u32 = 1000;

const FORMAT_CHARACTERS_UNICODE_17: [(u32, u32); 21] = [
    (0xAD, 0xAD),
    (0x600, 0x605),
    (0x61C, 0x61C),
    (0x6DD, 0x6DD),
    (0x70F, 0x70F),
    (0x890, 0x891),
    (0x8E2, 0x8E2),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
    (0x110BD, 0x110BD),
    (0x110CD, 0x110CD),
    (0x13430, 0x1343F),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
];

const LINE_SEPARATOR: char = '\u{2028}';
const PARAGRAPH_SEPARATOR: char = '\u{2029}';

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectFile {
    pub name: String,
    pub path: String,
    pub relative: String,
    pub is_dir: bool,
}

#[derive(Clone, Debug, Default)]
pub struct MentionIndex {
    files: Vec<ProjectFile>,
    labels: HashMap<String, usize>,
    label_of: HashMap<String, String>,
}

impl MentionIndex {
    pub fn new(files: &[ProjectFile]) -> Self {
        let files: Vec<ProjectFile> = with_mention_directories(files)
            .into_iter()
            .filter(|file| is_mentionable_relative(&file.relative))
            .collect();
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for file in &files {
            *counts.entry(file.name.as_str()).or_default() += 1;
        }
        let mut claims = Claims::default();
        for (index, file) in files.iter().enumerate() {
            let unique =
                !file.is_dir && counts[file.name.as_str()] == 1 && is_token_safe(&file.name);
            if unique {
                claims.claim(&file.name, index, file, true);
            }
            if is_token_safe(&file.relative) {
                claims.claim(&file.relative, index, file, false);
            }
        }
        for (index, file) in files.iter().enumerate() {
            if claims.label_of.contains_key(&file.path) {
                continue;
            }
            let Some(encoded) = encode_mention_token(&file.relative) else {
                continue;
            };
            let mut label = encoded.clone();
            let mut suffix = 2;
            while claims.used.contains(&label) && suffix < LAST_SUFFIX {
                label = format!("{encoded}~{suffix}");
                suffix += 1;
            }
            claims.claim(&label, index, file, true);
        }
        Self {
            files,
            labels: claims.labels,
            label_of: claims.label_of,
        }
    }

    pub fn file(&self, label: &str) -> Option<&ProjectFile> {
        self.labels.get(label).map(|&index| &self.files[index])
    }

    pub fn label<'a>(&'a self, file: &'a ProjectFile) -> &'a str {
        self.label_of
            .get(&file.path)
            .map_or(&file.relative, String::as_str)
    }

    pub fn label_set(&self) -> HashSet<String> {
        self.labels.keys().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.labels.len()
    }

    pub fn is_empty(&self) -> bool {
        self.labels.is_empty()
    }
}

#[derive(Default)]
struct Claims {
    labels: HashMap<String, usize>,
    label_of: HashMap<String, String>,
    used: HashSet<String>,
}

impl Claims {
    fn claim(&mut self, label: &str, index: usize, file: &ProjectFile, preferred: bool) {
        if !is_token_safe(label) || !self.used.insert(label.to_owned()) {
            return;
        }
        self.labels.insert(label.to_owned(), index);
        if preferred || !self.label_of.contains_key(&file.path) {
            self.label_of.insert(file.path.clone(), label.to_owned());
        }
    }
}

#[derive(Default)]
struct Directories {
    list: Vec<ProjectFile>,
    positions: HashMap<String, usize>,
}

impl Directories {
    fn contains(&self, relative: &str) -> bool {
        self.positions.contains_key(relative)
    }

    fn set(&mut self, dir: ProjectFile) {
        match self.positions.get(&dir.relative) {
            Some(&position) => self.list[position] = dir,
            None => {
                self.positions.insert(dir.relative.clone(), self.list.len());
                self.list.push(dir);
            }
        }
    }
}

pub fn with_mention_directories(files: &[ProjectFile]) -> Vec<ProjectFile> {
    let mut dirs = Directories::default();
    for file in files {
        if file.is_dir {
            if is_safe_project_relative(&file.relative) {
                dirs.set(file.clone());
            }
            continue;
        }
        if !is_safe_project_relative(&file.relative) {
            continue;
        }
        let segments: Vec<&str> = file.relative.split('/').collect();
        let mut relative = String::new();
        for segment in &segments[..segments.len() - 1] {
            if !relative.is_empty() {
                relative.push('/');
            }
            relative.push_str(segment);
            if dirs.contains(&relative) || !is_safe_project_relative(&relative) {
                continue;
            }
            dirs.set(ProjectFile {
                name: (*segment).to_owned(),
                path: mention_dir_path(file, &relative),
                relative: relative.clone(),
                is_dir: true,
            });
        }
    }
    if dirs.list.is_empty() {
        return files.to_vec();
    }
    let seen: HashSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
    let extra: Vec<ProjectFile> = dirs
        .list
        .into_iter()
        .filter(|dir| !seen.contains(dir.path.as_str()))
        .collect();
    files.iter().cloned().chain(extra).collect()
}

fn mention_dir_path(file: &ProjectFile, relative_dir: &str) -> String {
    let trail = &file.relative[relative_dir.len()..];
    if trail.is_empty() {
        return file.path.clone();
    }
    if let Some(dir) = file.path.strip_suffix(trail) {
        return dir.to_owned();
    }
    let windows_trail = trail.replace('/', "\\");
    if let Some(dir) = file.path.strip_suffix(windows_trail.as_str()) {
        return dir.to_owned();
    }
    let units: Vec<u16> = file.path.encode_utf16().collect();
    let keep = units.len().saturating_sub(trail.encode_utf16().count());
    String::from_utf16_lossy(&units[..keep])
}

fn units(value: &str) -> usize {
    value.encode_utf16().count()
}

fn is_format_character(c: char) -> bool {
    let code = u32::from(c);
    FORMAT_CHARACTERS_UNICODE_17
        .iter()
        .any(|&(first, last)| (first..=last).contains(&code))
}

fn has_unsafe_chars(value: &str) -> bool {
    value.chars().any(|c| {
        c.is_control() || is_format_character(c) || c == LINE_SEPARATOR || c == PARAGRAPH_SEPARATOR
    })
}

fn is_safe_project_relative(relative: &str) -> bool {
    if relative.is_empty() || units(relative) > MAX_RELATIVE_UNITS || has_unsafe_chars(relative) {
        return false;
    }
    if relative.starts_with('/') || relative.starts_with('\\') || relative.contains("://") {
        return false;
    }
    relative
        .split('/')
        .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn is_token_safe(value: &str) -> bool {
    !value.is_empty()
        && units(value) <= MAX_LABEL_UNITS
        && !value.chars().any(|c| js_space(c) || c == '@' || c == '\\')
        && !has_unsafe_chars(value)
}

fn encode_mention_token(relative: &str) -> Option<String> {
    let mut encoded = String::with_capacity(relative.len());
    let mut in_space = false;
    for c in relative.chars() {
        if js_space(c) {
            if !in_space {
                encoded.push('-');
            }
            in_space = true;
        } else {
            encoded.push(c);
            in_space = false;
        }
    }
    is_token_safe(&encoded).then_some(encoded)
}

pub fn is_mentionable_relative(relative: &str) -> bool {
    is_safe_project_relative(relative)
        && (is_token_safe(relative) || encode_mention_token(relative).is_some())
}

#[cfg(test)]
mod tests {
    use super::{FORMAT_CHARACTERS_UNICODE_17, has_unsafe_chars};

    #[test]
    fn the_format_table_is_sorted_and_disjoint() {
        for pair in FORMAT_CHARACTERS_UNICODE_17.windows(2) {
            assert!(pair[0].0 <= pair[0].1 && pair[0].1 < pair[1].0, "{pair:?}");
        }
    }

    #[test]
    fn controls_format_marks_and_separators_are_unsafe_and_letters_are_not() {
        for unsafe_text in [
            "\0",
            "\u{85}",
            "\u{AD}",
            "\u{200B}",
            "\u{202E}",
            "\u{FEFF}",
            "\u{2028}",
            "\u{2029}",
            "\u{E0041}",
        ] {
            assert!(has_unsafe_chars(unsafe_text), "{unsafe_text:?}");
        }
        for safe_text in ["a", "é", "日本", "😀", "\u{2010}", "\u{E0080}"] {
            assert!(!has_unsafe_chars(safe_text), "{safe_text:?}");
        }
    }
}

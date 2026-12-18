#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CodeFence {
    pub language: String,
    pub start_line: Option<u32>,
    pub file_name: Option<String>,
    pub file_path: Option<String>,
    pub line_numbers: bool,
}

const PLAINTEXT_LANGUAGES: [&str; 4] = ["text", "plaintext", "txt", ""];

const LANGUAGE_FROM_EXTENSION: [(&str, &str); 13] = [
    ("sh", "bash"),
    ("zsh", "bash"),
    ("py", "python"),
    ("rb", "ruby"),
    ("rs", "rust"),
    ("ts", "typescript"),
    ("js", "javascript"),
    ("md", "markdown"),
    ("yml", "yaml"),
    ("cs", "csharp"),
    ("cpp", "cpp"),
    ("cc", "cpp"),
    ("cxx", "cpp"),
];

const LANGUAGE_FILE_NAMES: [(&str, &str); 33] = [
    ("bash", "code.sh"),
    ("c", "code.c"),
    ("cpp", "code.cpp"),
    ("c++", "code.cpp"),
    ("csharp", "code.cs"),
    ("css", "code.css"),
    ("go", "code.go"),
    ("html", "code.html"),
    ("java", "code.java"),
    ("javascript", "code.js"),
    ("js", "code.js"),
    ("jsx", "code.jsx"),
    ("json", "code.json"),
    ("markdown", "code.md"),
    ("md", "code.md"),
    ("php", "code.php"),
    ("python", "code.py"),
    ("py", "code.py"),
    ("ruby", "code.rb"),
    ("rust", "code.rs"),
    ("rs", "code.rs"),
    ("shell", "code.sh"),
    ("sh", "code.sh"),
    ("sql", "code.sql"),
    ("swift", "code.swift"),
    ("toml", "code.toml"),
    ("ts", "code.ts"),
    ("tsx", "code.tsx"),
    ("typescript", "code.ts"),
    ("xml", "code.xml"),
    ("yaml", "code.yaml"),
    ("yml", "code.yaml"),
    ("zsh", "code.sh"),
];

fn lookup(table: &[(&str, &'static str)], key: &str) -> Option<&'static str> {
    table
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, value)| *value)
}

fn base_name(path: &str) -> String {
    path.split(['/', '\\'])
        .rfind(|part| !part.is_empty())
        .unwrap_or(path)
        .to_owned()
}

fn meta_start_line(meta: &str) -> Option<u32> {
    meta.match_indices("startLine=").find_map(|(at, key)| {
        let starts_a_word = meta[..at]
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_alphanumeric() && before != '_');
        let digits: String = meta[at + key.len()..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        starts_a_word.then(|| digits.parse().ok()).flatten()
    })
}

fn has_word(meta: &str, word: &str) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    meta.match_indices(word).any(|(at, _)| {
        let before = meta[..at].chars().next_back();
        let after = meta[at + word.len()..].chars().next();
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

fn citation(raw: &str) -> Option<(u32, &str)> {
    let mut parts = raw.splitn(3, ':');
    let start = parts.next()?;
    let end = parts.next()?;
    let path = parts.next().filter(|path| !path.is_empty())?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    (digits(start) && digits(end)).then(|| Some((start.parse().ok()?, path)))?
}

pub fn language_from_file_name(file_name: &str) -> String {
    let lower = file_name.to_lowercase();
    if lower == "dockerfile" || lower == "makefile" {
        return lower;
    }
    let extension = lower
        .rsplit_once('.')
        .map_or(lower.as_str(), |(_, ext)| ext);
    lookup(&LANGUAGE_FROM_EXTENSION, extension).map_or_else(|| extension.to_owned(), str::to_owned)
}

pub fn file_name_for_language(language: &str) -> String {
    let key = language.to_lowercase();
    lookup(&LANGUAGE_FILE_NAMES, &key).map_or_else(|| format!("code.{key}"), str::to_owned)
}

impl CodeFence {
    pub fn parse(language: Option<&str>, meta: &str) -> Self {
        let raw = language.unwrap_or("");
        let line_numbers = !has_word(meta, "noLineNumbers");
        if let Some((start_line, path)) = citation(raw) {
            let file_name = base_name(path);
            return Self {
                language: language_from_file_name(&file_name),
                start_line: Some(start_line),
                file_name: Some(file_name),
                file_path: Some(path.to_owned()),
                line_numbers,
            };
        }
        let start_line = meta_start_line(meta);
        if raw.contains(['/', '\\']) {
            let file_name = base_name(raw);
            return Self {
                language: language_from_file_name(&file_name),
                start_line,
                file_name: Some(file_name),
                file_path: Some(raw.to_owned()),
                line_numbers,
            };
        }
        Self {
            language: raw.to_owned(),
            start_line,
            file_name: None,
            file_path: None,
            line_numbers,
        }
    }

    pub fn is_plaintext(&self) -> bool {
        PLAINTEXT_LANGUAGES.contains(&self.language.to_lowercase().as_str())
    }

    pub fn icon_file_name(&self) -> Option<String> {
        self.file_name
            .clone()
            .or_else(|| (!self.language.is_empty()).then(|| file_name_for_language(&self.language)))
    }

    pub fn first_line(&self) -> u32 {
        self.start_line.unwrap_or(1)
    }
}

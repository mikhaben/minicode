use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use minicode_syntax::editor::{EditorCategory, EditorLanguage, categories, language_for_path};
use minicode_theme::{EDITOR_HEADING_TOKEN, EDITOR_PALETTE, Rgb};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const WRITE_LEDGER: &str = "MINICODE_WRITE_EDITOR_LEDGER";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Difference {
    matching: usize,
    total: usize,
    first: String,
}

fn native() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

fn hex(rgb: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb.r, rgb.g, rgb.b)
}

fn class(category: EditorCategory) -> String {
    let palette = EDITOR_PALETTE;
    match category {
        EditorCategory::Keyword => hex(palette.keyword),
        EditorCategory::Heading => EDITOR_HEADING_TOKEN.to_owned(),
        EditorCategory::Callable => hex(palette.callable),
        EditorCategory::String => hex(palette.string),
        EditorCategory::Type => hex(palette.type_),
        EditorCategory::Number => hex(palette.number),
        EditorCategory::Comment => hex(palette.comment),
        EditorCategory::Property => hex(palette.property),
        EditorCategory::Meta => hex(palette.meta),
        EditorCategory::Invalid => hex(palette.invalid),
    }
}

fn utf16_classes(
    text: &str,
    runs: impl Iterator<Item = (usize, usize, String)>,
    utf16: bool,
) -> Vec<String> {
    let units = text.encode_utf16().count();
    let mut classes = vec![String::new(); units];
    let mut to_unit = vec![0; text.len() + 1];
    let mut unit = 0;
    for (byte, ch) in text.char_indices() {
        to_unit[byte] = unit;
        unit += ch.len_utf16();
    }
    to_unit[text.len()] = unit;
    for (start, end, class) in runs {
        let (start, end) = if utf16 {
            (start, end)
        } else {
            (to_unit[start], to_unit[end])
        };
        for slot in &mut classes[start..end.min(units)] {
            *slot = class.clone();
        }
    }
    classes
}

fn compare(file: &str, text: &str, react: &[String], ours: &[String]) -> Option<Difference> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let matching = react.iter().zip(ours).filter(|(a, b)| a == b).count();
    let index = react.iter().zip(ours).position(|(a, b)| a != b)?;
    let line = units[..index]
        .iter()
        .filter(|unit| **unit == u16::from(b'\n'))
        .count()
        + 1;
    let around = String::from_utf16_lossy(&units[index..units.len().min(index + 12)]);
    Some(Difference {
        matching,
        total: react.len(),
        first: format!(
            "{file} line {line} `{}`: React {:?} vs native {:?}",
            around.lines().next().unwrap_or_default(),
            react[index],
            ours[index]
        ),
    })
}

fn differences() -> BTreeMap<String, Difference> {
    let corpus: Value = serde_json::from_str(&read(
        &native().join("../packages/core/vectors/editor/token-corpus-synthetic.json"),
    ))
    .expect("the token corpus vector parses");
    let mut found = BTreeMap::new();
    for case in corpus.as_array().expect("a list of corpus files") {
        let output = &case["output"];
        let file = output["file"].as_str().expect("a file name");
        let text = read(&native().join("parity/corpus/editor-tokens").join(file));
        let language = language_for_path(file).unwrap_or_else(|| panic!("{file} has a language"));
        let react_runs = output["runs"].as_array().expect("runs").iter().map(|run| {
            let class = run[2].as_str().unwrap_or_default();
            (
                usize::try_from(run[0].as_u64().unwrap_or(0)).unwrap_or(0),
                usize::try_from(run[1].as_u64().unwrap_or(0)).unwrap_or(0),
                class.split(' ').next().unwrap_or_default().to_owned(),
            )
        });
        let react = utf16_classes(&text, react_runs, true);
        let ours = utf16_classes(
            &text,
            categories(language, &text)
                .into_iter()
                .map(|(range, category)| (range.start, range.end, class(category))),
            false,
        );
        if let Some(difference) = compare(file, &text, &react, &ours) {
            found.insert(file.to_owned(), difference);
        }
    }
    found
}

mod editor_tokens {
    use super::*;

    #[test]
    fn every_rule_maps_its_paths_to_reacts_language() {
        let cases: Value = serde_json::from_str(&read(
            &native().join("../packages/core/vectors/editor/languages.json"),
        ))
        .expect("the language vector parses");
        for case in cases.as_array().expect("cases") {
            let path = case["input"]["path"].as_str().expect("a path");
            let ours = language_for_path(path).map(EditorLanguage::codemirror_name);
            let expected = match path {
                "Makefile" => Some("makefile"),
                ".env" => Some("properties"),
                _ => case["output"].as_str(),
            };
            assert_eq!(ours, expected, "{path}");
        }
        assert_eq!(
            language_for_path("Dockerfile.dev"),
            Some(EditorLanguage::Dockerfile)
        );
        assert_eq!(language_for_path("notes.txt"), None);
    }

    #[test]
    fn a_markdown_heading_takes_the_heading_category() {
        let runs = categories(EditorLanguage::Markdown, "# Title\n\nbody\n");
        assert!(
            runs.iter().any(|(range, category)| range.start <= 2
                && range.end >= 7
                && *category == EditorCategory::Heading),
            "{runs:?}"
        );
    }

    #[test]
    fn category_runs_match_react_except_the_ledger() {
        let found = differences();
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/editor-known-differences.json");
        if std::env::var_os(WRITE_LEDGER).is_some() {
            let text = serde_json::to_string_pretty(&found).expect("the ledger serializes");
            std::fs::write(&path, format!("{text}\n")).expect("write the ledger");
            return;
        }
        let ledger: BTreeMap<String, Difference> =
            serde_json::from_str(&read(&path)).expect("the ledger parses");
        let mut problems = Vec::new();
        for (file, difference) in &found {
            match ledger.get(file) {
                None => problems.push(format!("new difference: {}", difference.first)),
                Some(known) if known != difference => {
                    problems.push(format!(
                        "changed difference for {file}: {}",
                        difference.first
                    ));
                }
                Some(_) => {}
            }
        }
        for file in ledger.keys().filter(|file| !found.contains_key(*file)) {
            problems.push(format!("stale ledger entry {file}: it now matches React"));
        }
        assert!(
            problems.is_empty(),
            "{}\nrerun with {WRITE_LEDGER}=1 to rewrite tests/editor-known-differences.json for review",
            problems.join("\n")
        );
    }
}

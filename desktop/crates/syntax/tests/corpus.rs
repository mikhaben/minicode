use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use minicode_syntax::{CodeTheme, highlight};
use serde::{Deserialize, Serialize};

const WRITE_LEDGER: &str = "MINICODE_WRITE_SYNTAX_LEDGER";

#[derive(Deserialize)]
struct Corpus {
    languages: Vec<CorpusLanguage>,
}

#[derive(Deserialize)]
struct CorpusLanguage {
    id: String,
    sample: String,
}

#[derive(Deserialize)]
struct ShikiTokens {
    lines: Vec<Vec<(usize, String, u8)>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Difference {
    matching: usize,
    total: usize,
    first: String,
}

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../parity/corpus")
}

fn ledger_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/known-differences.json")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

fn shiki_styles(source: &str, tokens: &ShikiTokens) -> Vec<(String, u8)> {
    let lines = source.split('\n').count();
    let mut styles = Vec::with_capacity(source.len());
    for index in 0..lines {
        let runs = tokens.lines.get(index).map_or(&[][..], Vec::as_slice);
        for (bytes, color, font) in runs {
            styles.extend(std::iter::repeat_n((color.clone(), *font), *bytes));
        }
        if index + 1 < lines {
            styles.push((String::new(), 0));
        }
    }
    styles
}

fn native_styles(id: &str, source: &str) -> Vec<(String, u8)> {
    let theme = CodeTheme::github_dark();
    let highlighted = highlight(id, source);
    assert_eq!(
        highlighted.language(),
        Some(id),
        "{id} is a Shiki language id"
    );
    let mut styles = vec![(String::new(), 0); source.len()];
    for run in theme.runs(&highlighted) {
        let style = run.style;
        let color = format!(
            "#{:02x}{:02x}{:02x}",
            style.color.r, style.color.g, style.color.b
        );
        let font = u8::from(style.italic)
            | u8::from(style.bold) << 1
            | u8::from(style.underline) << 2
            | u8::from(style.strikethrough) << 3;
        for slot in &mut styles[run.range] {
            *slot = (color.clone(), font);
        }
    }
    styles
}

fn compare(
    id: &str,
    source: &str,
    shiki: &[(String, u8)],
    native: &[(String, u8)],
) -> Option<Difference> {
    assert_eq!(
        shiki.len(),
        source.len(),
        "{id}: Shiki's runs cover {} of the sample's {} bytes",
        shiki.len(),
        source.len()
    );
    let mut matching = 0;
    let mut total = 0;
    let mut first = None;
    for (at, byte) in source.bytes().enumerate() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        total += 1;
        if shiki[at] == native[at] {
            matching += 1;
        } else if first.is_none() {
            let line = source[..at].matches('\n').count() + 1;
            let column = at - source[..at].rfind('\n').map_or(0, |newline| newline + 1) + 1;
            let end = source[at..]
                .find(char::is_whitespace)
                .map_or(source.len(), |gap| at + gap);
            let word = source.get(at..end).unwrap_or("");
            first = Some(format!(
                "line {line} column {column} `{word}`: Shiki {}/{} vs native {}/{}",
                shiki[at].0, shiki[at].1, native[at].0, native[at].1
            ));
        }
    }
    first.map(|first| Difference {
        matching,
        total,
        first,
    })
}

#[test]
fn every_bundled_language_matches_shiki_or_its_recorded_difference() {
    let root = corpus();
    let corpus: Corpus = serde_json::from_str(&read(&root.join("shiki-languages.json")))
        .expect("shiki-languages.json");
    let mut found = BTreeMap::new();
    for language in &corpus.languages {
        let source = read(&root.join(&language.sample));
        let tokens: ShikiTokens =
            serde_json::from_str(&read(&root.join(format!("shiki/{}.json", language.id))))
                .expect("Shiki tokens");
        let shiki = shiki_styles(&source, &tokens);
        let native = native_styles(&language.id, &source);
        if let Some(difference) = compare(&language.id, &source, &shiki, &native) {
            found.insert(language.id.clone(), difference);
        }
    }
    if std::env::var_os(WRITE_LEDGER).is_some() {
        let json = serde_json::to_string_pretty(&found).expect("a ledger");
        std::fs::write(ledger_path(), format!("{json}\n")).expect("the ledger is writable");
        return;
    }
    let recorded: BTreeMap<String, Difference> =
        serde_json::from_str(&read(&ledger_path())).expect("known-differences.json");
    let mut problems = Vec::new();
    for (id, difference) in &found {
        match recorded.get(id) {
            None => problems.push(format!(
                "{id} differs from Shiki ({} of {} bytes match), first at {}",
                difference.matching, difference.total, difference.first
            )),
            Some(known) if known != difference => problems.push(format!(
                "{id} changed: recorded {} of {} ({}), now {} of {} ({})",
                known.matching,
                known.total,
                known.first,
                difference.matching,
                difference.total,
                difference.first
            )),
            Some(_) => {}
        }
    }
    for id in recorded.keys().filter(|id| !found.contains_key(*id)) {
        problems.push(format!(
            "{id} now matches Shiki exactly; remove it from known-differences.json"
        ));
    }
    assert!(
        problems.is_empty(),
        "{} of {} languages disagree with the ledger (rewrite it with {WRITE_LEDGER}=1 after reviewing):\n{}",
        problems.len(),
        corpus.languages.len(),
        problems.join("\n")
    );
}

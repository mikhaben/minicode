use minicode_editor::buffer::normalize_line_breaks;
use minicode_editor::structure::{
    Analyzer, Context, IndentHint, LocalName, NodeKind, StructureQueries, StructureSnapshot,
    SyntaxError, TagPair, analyse,
};
use minicode_editor::{Document, Revision};
use minicode_syntax::editor::EditorLanguage as L;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::PathBuf;

fn corpus() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../parity/corpus/editor/structure")
}

fn language(file: &str) -> Option<L> {
    match file.rsplit('.').next().unwrap_or("") {
        "js" => Some(L::JavaScript),
        "jsx" => Some(L::Jsx),
        "ts" => Some(L::TypeScript),
        "tsx" => Some(L::Tsx),
        "json" => Some(L::Json),
        "css" => Some(L::Css),
        "html" => Some(L::Html),
        "py" => Some(L::Python),
        "rs" => Some(L::Rust),
        "cpp" => Some(L::Cpp),
        "java" => Some(L::Java),
        "yaml" => Some(L::Yaml),
        "md" => Some(L::Markdown),
        "php" => Some(L::Php),
        "sql" => Some(L::Sql),
        "xml" => Some(L::Xml),
        _ => None,
    }
}

fn lintable(language: Option<L>) -> bool {
    matches!(
        language,
        Some(
            L::JavaScript
                | L::Jsx
                | L::TypeScript
                | L::Tsx
                | L::Json
                | L::Css
                | L::Html
                | L::Python
        )
    )
}

fn utf16(text: &str, byte: usize) -> u64 {
    text[..byte].encode_utf16().count() as u64
}

fn byte(text: &str, unit: u64) -> usize {
    let mut units = 0u64;
    for (at, ch) in text.char_indices() {
        if units >= unit {
            return at;
        }
        units += ch.len_utf16() as u64;
    }
    text.len()
}

fn line_number(text: &str, at: usize) -> u64 {
    text[..at.min(text.len())].matches('\n').count() as u64 + 1
}

fn set(values: &Value) -> BTreeSet<String> {
    values
        .as_array()
        .map(|items| items.iter().map(Value::to_string).collect())
        .unwrap_or_default()
}

fn difference(expected: &BTreeSet<String>, actual: &BTreeSet<String>) -> Value {
    let missing: Vec<&String> = expected.difference(actual).collect();
    let extra: Vec<&String> = actual.difference(expected).collect();
    json!({ "missing": missing, "extra": extra })
}

fn differences() -> Value {
    let expected: Value = serde_json::from_str(
        &std::fs::read_to_string(corpus().join("lezer.json")).unwrap_or_default(),
    )
    .unwrap_or(Value::Null);
    let mut out = Map::new();
    let Some(files) = expected.as_object() else {
        return Value::Null;
    };
    for (file, lezer) in files {
        let raw = std::fs::read_to_string(corpus().join("files").join(file)).unwrap_or_default();
        let text = normalize_line_breaks(&raw);
        let lang = language(file);
        let snapshot = analyse(lang, &Document::from_text(&text), Revision(1));
        let queries = snapshot.queries();
        let folds: BTreeSet<String> = queries
            .folds()
            .iter()
            .map(|fold| {
                json!([line_number(&text, fold.start), line_number(&text, fold.end)]).to_string()
            })
            .collect();
        let diagnostics: BTreeSet<String> = if lintable(lang) {
            queries
                .diagnostics()
                .iter()
                .map(|error| json!(line_number(&text, error.range.start)).to_string())
                .collect()
        } else {
            BTreeSet::new()
        };
        let lezer_tags = set(&lezer["tags"]);
        let tags: BTreeSet<String> = lezer["tags"]
            .as_array()
            .map(|tags| {
                tags.iter()
                    .filter_map(|tag| {
                        let open = byte(&text, tag[0].as_u64()?);
                        let pair = queries.tag_at(open)?;
                        let close = pair.close?;
                        Some(
                            json!([
                                utf16(&text, pair.open.start),
                                utf16(&text, pair.open.end),
                                utf16(&text, close.start),
                                utf16(&text, close.end)
                            ])
                            .to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let tags_missing: Vec<&String> = lezer_tags.difference(&tags).collect();
        let entry = json!({
            "folds": difference(&set(&lezer["folds"]), &folds),
            "diagnostics": difference(&set(&lezer["diagnostics"]), &diagnostics),
            "tags": { "missing": tags_missing },
        });
        let empty = entry["folds"]["missing"]
            .as_array()
            .is_some_and(Vec::is_empty)
            && entry["folds"]["extra"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && entry["diagnostics"]["missing"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && entry["diagnostics"]["extra"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && entry["tags"]["missing"]
                .as_array()
                .is_some_and(Vec::is_empty);
        if !empty {
            out.insert(file.clone(), entry);
        }
    }
    Value::Object(out)
}

#[test]
fn corpus_differences_match_the_ledger() {
    let actual = differences();
    assert!(actual.is_object(), "corpus lezer.json did not load");
    let path = corpus().join("known-differences.json");
    if std::env::var_os("MINICODE_WRITE_EDITOR_LEDGER").is_some() {
        let written = std::fs::write(
            &path,
            format!(
                "{}\n",
                serde_json::to_string_pretty(&actual).unwrap_or_default()
            ),
        );
        assert!(written.is_ok(), "could not write {}", path.display());
        return;
    }
    let ledger: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
        .unwrap_or(Value::Null);
    for (file, entry) in actual.as_object().into_iter().flatten() {
        assert_eq!(
            Some(entry),
            ledger.get(file),
            "{file}: structure differs from React's Lezer output beyond the ledger; rerun with MINICODE_WRITE_EDITOR_LEDGER=1 and review"
        );
    }
    for file in ledger
        .as_object()
        .into_iter()
        .flatten()
        .map(|(file, _)| file)
    {
        assert!(
            actual.get(file).is_some(),
            "{file}: ledger entry is stale; rerun with MINICODE_WRITE_EDITOR_LEDGER=1"
        );
    }
}

#[test]
fn corpus_agreement_stays_at_least_what_the_engine_measurement_recorded() {
    let actual = differences();
    let missing =
        |file: &str, part: &str| actual[file][part]["missing"].as_array().map_or(0, Vec::len);
    assert_eq!(missing("a.html", "folds"), 0);
    assert_eq!(missing("a.json", "folds"), 0);
    assert_eq!(missing("a.ts", "folds"), 0);
    assert_eq!(missing("a.rs", "folds"), 0);
    assert_eq!(missing("a.xml", "tags"), 0);
    assert_eq!(missing("a.tsx", "tags"), 0);
    assert!(missing("a.html", "tags") <= 5);
}

#[test]
fn single_line_json_error_gives_one_diagnostic_and_no_folds_or_tags() {
    let bad = analyse(
        Some(L::Json),
        &Document::from_text("{\"a\": }"),
        Revision(1),
    );
    assert_eq!(bad.queries().diagnostics().len(), 1);
    assert!(bad.queries().folds().is_empty());
    assert_eq!(bad.queries().tag_at(2), None);
    let good = analyse(
        Some(L::Json),
        &Document::from_text("{\"a\": 1}"),
        Revision(1),
    );
    assert!(good.queries().diagnostics().is_empty());
    assert!(good.queries().folds().is_empty());
}

#[test]
fn context_inside_an_html_attribute_value() {
    let text = "<div class=\"x\"></div>";
    let snapshot = analyse(Some(L::Html), &Document::from_text(text), Revision(1));
    let at = text.find('x').map_or(0, |x| x + 1);
    assert!(
        snapshot
            .queries()
            .context_at(at)
            .contains(NodeKind::AttributeValue)
    );
}

#[test]
fn context_inside_a_css_property_name_within_its_declaration() {
    let text = "a { color: red }";
    let snapshot = analyse(Some(L::Css), &Document::from_text(text), Revision(1));
    let kinds = snapshot.queries().context_at(7).kinds;
    let name = kinds
        .iter()
        .position(|kind| *kind == NodeKind::CssPropertyName);
    let declaration = kinds
        .iter()
        .position(|kind| *kind == NodeKind::CssDeclaration);
    assert!(
        matches!((name, declaration), (Some(n), Some(d)) if n < d),
        "{kinds:?}"
    );
    let value = snapshot.queries().context_at(13).kinds;
    assert!(value.contains(&NodeKind::CssValue), "{value:?}");
}

#[test]
fn scopes_list_a_declared_const_in_javascript() {
    let text = "const fooBar = 1;\nfunction f(alpha) {\n  return foo\n}\n";
    let snapshot = analyse(Some(L::JavaScript), &Document::from_text(text), Revision(1));
    let at = text.find("foo\n").map_or(0, |at| at + 3);
    let names: Vec<String> = snapshot
        .queries()
        .scopes_at(at)
        .into_iter()
        .map(|local| local.name)
        .collect();
    assert!(names.contains(&"fooBar".to_owned()), "{names:?}");
    assert!(names.contains(&"alpha".to_owned()), "{names:?}");
    assert!(names.contains(&"f".to_owned()), "{names:?}");
}

#[test]
fn scopes_list_python_definitions() {
    let text = "import os\nlimit = 3\ndef run(count):\n    total = 0\n    return to\n";
    let snapshot = analyse(Some(L::Python), &Document::from_text(text), Revision(1));
    let names: Vec<String> = snapshot
        .queries()
        .scopes_at(text.len() - 2)
        .into_iter()
        .map(|local| local.name)
        .collect();
    for expected in ["total", "count", "limit", "run", "os"] {
        assert!(
            names.contains(&expected.to_owned()),
            "{expected} in {names:?}"
        );
    }
}

#[test]
fn tag_pair_at_an_open_tag_name() {
    let text = "<ul><li>a</li></ul>";
    let snapshot = analyse(Some(L::Html), &Document::from_text(text), Revision(1));
    let pair = snapshot.queries().tag_at(5);
    assert_eq!(
        pair,
        Some(TagPair {
            name: "li".into(),
            open: 5..7,
            close: Some(11..13)
        })
    );
}

#[test]
fn indent_inside_a_block_and_on_its_closing_line() {
    let text = "function f() {\n  a();\n}\n";
    let snapshot = analyse(Some(L::JavaScript), &Document::from_text(text), Revision(1));
    assert_eq!(
        snapshot.queries().indent_at_line(1),
        Some(IndentHint {
            base_line: 0,
            delta: 1
        })
    );
    assert_eq!(
        snapshot.queries().indent_at_line(2),
        Some(IndentHint {
            base_line: 0,
            delta: 0
        })
    );
}

#[test]
fn incremental_reparse_matches_a_fresh_parse() {
    let mut analyzer = Analyzer::new(Some(L::TypeScript));
    let first = "function f() {\n  return 1;\n}\n";
    analyzer.analyse(&Document::from_text(first), Revision(1));
    let second = "function f() {\n  if (x) {\n    return 1;\n  }\n}\n";
    let incremental = analyzer.analyse(&Document::from_text(second), Revision(2));
    let fresh = analyse(
        Some(L::TypeScript),
        &Document::from_text(second),
        Revision(2),
    );
    assert_eq!(incremental.queries().folds(), fresh.queries().folds());
    assert_eq!(incremental.revision, Revision(2));
}

#[test]
fn stale_snapshot_is_not_offered_for_edits() {
    let snapshot = analyse(Some(L::TypeScript), &Document::from_text("a"), Revision(3));
    assert!(snapshot.for_edit(Revision(3)).is_some());
    assert!(snapshot.for_edit(Revision(4)).is_none());
}

#[test]
fn stream_languages_answer_none() {
    let snapshot = analyse(
        Some(L::Go),
        &Document::from_text("func main() {\n}\n"),
        Revision(1),
    );
    assert!(snapshot.queries().folds().is_empty());
    assert!(snapshot.queries().diagnostics().is_empty());
    assert_eq!(snapshot.queries().indent_at_line(1), None);
}

#[test]
fn sql_folds_a_multi_line_statement() {
    let text = "SELECT a,\n  b\nFROM t;\nSELECT 1;\n";
    let snapshot = analyse(Some(L::Sql), &Document::from_text(text), Revision(1));
    let folds = snapshot.queries().folds();
    assert_eq!(folds.len(), 1);
    assert_eq!(folds[0], 9..21);
}

pub struct FakeStructure {
    pub kinds: Vec<NodeKind>,
    pub indent: Option<IndentHint>,
}

impl StructureQueries for FakeStructure {
    fn diagnostics(&self) -> &[SyntaxError] {
        &[]
    }
    fn folds(&self) -> &[Range<usize>] {
        &[]
    }
    fn tag_at(&self, _offset: usize) -> Option<TagPair> {
        None
    }
    fn context_at(&self, _offset: usize) -> Context {
        Context {
            kinds: self.kinds.clone(),
        }
    }
    fn indent_at(&self, _offset: usize) -> Option<IndentHint> {
        self.indent
    }
    fn indent_at_line(&self, _line: usize) -> Option<IndentHint> {
        self.indent
    }
    fn scopes_at(&self, _offset: usize) -> Vec<LocalName> {
        Vec::new()
    }
    fn syntax_move(&self, head: usize, _forward: bool) -> usize {
        head
    }
    fn parent_syntax(&self, _range: Range<usize>) -> Option<Range<usize>> {
        None
    }
}

#[test]
fn fake_snapshot_carries_its_revision() {
    let snapshot = StructureSnapshot::new(
        Revision(7),
        Some(L::Html),
        std::sync::Arc::new(FakeStructure {
            kinds: vec![NodeKind::String],
            indent: None,
        }),
    );
    assert!(snapshot.queries().context_at(0).contains(NodeKind::String));
    assert_eq!(snapshot.revision, Revision(7));
}

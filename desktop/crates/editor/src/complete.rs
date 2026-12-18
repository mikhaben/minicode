use crate::history::EditKind;
use crate::model::EditorModel;
use crate::selection::Selection;
use crate::snippet::{Snippet, SnippetSession};
use crate::structure::{LocalKind, NodeKind, StructureSnapshot};
use minicode_syntax::editor::EditorLanguage as L;
use serde::Deserialize;
use std::sync::OnceLock;

pub mod fuzzy;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Apply {
    Text(String),
    Snippet(Snippet),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub label: String,
    pub kind: String,
    pub detail: String,
    pub apply: Apply,
    pub ranking: fuzzy::Ranking,
    explicit_apply: bool,
    explicit_kind: bool,
    explicit_detail: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Candidates {
    pub from: usize,
    pub items: Vec<Completion>,
}

#[derive(Deserialize)]
struct Entry {
    label: String,
    kind: Option<String>,
    detail: Option<String>,
    snippet: Option<String>,
    text: Option<String>,
    #[serde(flatten)]
    ranking: fuzzy::Ranking,
}

#[derive(Deserialize)]
struct Tables {
    javascript: Vec<Entry>,
    typescript: Vec<Entry>,
    python: Vec<Entry>,
    sql: Vec<Entry>,
    rust: Vec<Entry>,
    css_properties: Vec<Entry>,
    css_values: Vec<Entry>,
    css_pseudo: Vec<Entry>,
    html_tags: Vec<Entry>,
    html_attributes: Vec<Entry>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/completions.json")).unwrap_or(Tables {
            javascript: Vec::new(),
            typescript: Vec::new(),
            python: Vec::new(),
            sql: Vec::new(),
            rust: Vec::new(),
            css_properties: Vec::new(),
            css_values: Vec::new(),
            css_pseudo: Vec::new(),
            html_tags: Vec::new(),
            html_attributes: Vec::new(),
        })
    })
}

fn completion(entry: &Entry) -> Completion {
    let apply = match (&entry.snippet, &entry.text) {
        (Some(template), _) => Apply::Snippet(Snippet {
            template: template.clone(),
        }),
        (None, Some(text)) => Apply::Text(text.clone()),
        (None, None) => Apply::Text(entry.label.clone()),
    };
    Completion {
        label: entry.label.clone(),
        kind: entry.kind.clone().unwrap_or_default(),
        detail: entry.detail.clone().unwrap_or_default(),
        apply,
        ranking: entry.ranking.clone(),
        explicit_apply: entry.snippet.is_some() || entry.text.is_some(),
        explicit_kind: entry.kind.is_some(),
        explicit_detail: entry.detail.is_some(),
    }
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

fn is_css_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '-' || ch == '_'
}

fn local_kind(kind: LocalKind) -> &'static str {
    match kind {
        LocalKind::Variable => "variable",
        LocalKind::Function => "function",
        LocalKind::Class => "class",
        LocalKind::Type => "type",
        LocalKind::Namespace => "namespace",
    }
}

#[derive(PartialEq, Eq)]
enum Markup {
    None,
    Tag,
    Attribute,
}

fn markup_position(line_before: &str, word_len: usize) -> Markup {
    let before = &line_before[..line_before.len() - word_len];
    if before.ends_with('<') {
        return Markup::Tag;
    }
    let Some(open) = before.rfind('<') else {
        return Markup::None;
    };
    if before[open..].contains('>') {
        return Markup::None;
    }
    let tag = &before[open + 1..];
    let named = tag
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic());
    let quotes = tag.chars().filter(|ch| *ch == '"').count() % 2 == 0
        && tag.chars().filter(|ch| *ch == '\'').count() % 2 == 0;
    if named && quotes && before.ends_with(char::is_whitespace) {
        Markup::Attribute
    } else {
        Markup::None
    }
}

pub fn candidates(
    model: &EditorModel,
    language: Option<L>,
    snapshot: Option<&StructureSnapshot>,
    explicit: bool,
) -> Option<Candidates> {
    let at = model.selection().head;
    let doc = model.doc();
    let line_start = doc.line_start(doc.line_of(at));
    let line_before = doc.slice(line_start..at);
    let css = language == Some(L::Css);
    let word_len = line_before
        .chars()
        .rev()
        .take_while(|ch| if css { is_css_word(*ch) } else { is_word(*ch) })
        .map(char::len_utf8)
        .sum::<usize>();
    let word = &line_before[line_before.len() - word_len..];
    if word.is_empty() && !explicit {
        return None;
    }
    let from = at - word_len;
    let fresh = snapshot.and_then(|snapshot| snapshot.for_edit(model.revision()));
    let context = fresh
        .map(|queries| queries.context_at(at))
        .unwrap_or_default();
    if context.contains(NodeKind::Comment)
        || (context.contains(NodeKind::String)
            && !matches!(language, Some(L::Html | L::Markdown | L::Php)))
    {
        return None;
    }
    let tables = tables();
    let mut items: Vec<Completion> = Vec::new();
    match language {
        Some(L::JavaScript | L::Jsx | L::TypeScript | L::Tsx | L::Python) => {
            if let Some(queries) = fresh {
                items.extend(queries.scopes_at(at).into_iter().map(|local| Completion {
                    apply: Apply::Text(local.name.clone()),
                    label: local.name,
                    kind: local_kind(local.kind).into(),
                    detail: String::new(),
                    ranking: fuzzy::Ranking::default(),
                    explicit_apply: false,
                    explicit_kind: true,
                    explicit_detail: false,
                }));
            }
            let table = match language {
                Some(L::TypeScript | L::Tsx) => &tables.typescript,
                Some(L::Python) => &tables.python,
                _ => &tables.javascript,
            };
            if !context.contains(NodeKind::Definition) {
                items.extend(table.iter().map(completion));
            }
        }
        Some(L::Sql) => items.extend(tables.sql.iter().map(completion)),
        Some(L::Rust) => items.extend(tables.rust.iter().map(completion)),
        Some(L::Css) => {
            let before_word = line_before[..line_before.len() - word_len].trim_end();
            if context.contains(NodeKind::CssValue)
                || (context.contains(NodeKind::CssDeclaration) && before_word.ends_with(':'))
            {
                items.extend(tables.css_values.iter().map(completion));
            } else if context.contains(NodeKind::CssDeclaration) {
                items.extend(tables.css_properties.iter().map(completion));
            } else if line_before[..line_before.len() - word_len].ends_with(':') {
                items.extend(tables.css_pseudo.iter().map(completion));
            }
        }
        Some(L::Html | L::Markdown | L::Php) => match markup_position(&line_before, word_len) {
            Markup::Tag => items.extend(tables.html_tags.iter().map(completion)),
            Markup::Attribute => items.extend(tables.html_attributes.iter().map(completion)),
            Markup::None => {}
        },
        _ => {}
    }
    let items = fuzzy::sort_options(word, items);
    (!items.is_empty()).then_some(Candidates { from, items })
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompletionPopup {
    pub candidates: Candidates,
    pub selected: usize,
}

impl CompletionPopup {
    pub fn new(candidates: Candidates) -> Self {
        Self {
            candidates,
            selected: 0,
        }
    }

    pub fn selected(&self) -> Option<&Completion> {
        self.candidates.items.get(self.selected)
    }

    pub fn move_by(&mut self, delta: isize) {
        let len = self.candidates.items.len() as isize;
        if len == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
    }

    pub fn page(&mut self, delta: isize, page: usize) {
        let len = self.candidates.items.len();
        if len == 0 {
            return;
        }
        let target = self.selected as isize + delta * page as isize;
        self.selected = target.clamp(0, len as isize - 1) as usize;
    }

    pub fn accept(&self, model: &mut EditorModel) -> Option<SnippetSession> {
        let item = self.selected()?;
        let from = self.candidates.from;
        let to = model.selection().head;
        match &item.apply {
            Apply::Text(text) => {
                let caret = from + text.len();
                model.edit(
                    vec![(from..to, text.clone())],
                    Selection::cursor(caret),
                    EditKind::Other,
                );
                None
            }
            Apply::Snippet(snippet) => SnippetSession::start(model, from, to, snippet),
        }
    }
}

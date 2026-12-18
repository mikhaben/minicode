use std::ops::Range;
use std::sync::OnceLock;

use syntaxmate::{
    GrammarRegistry, PreparedLanguage, Scopes, Token, Tokenizer, TokenizerOptions, TokenizerState,
};

use crate::languages::{grammar_json, language, language_id};
use crate::theme::{CodeTheme, StyledRun};

const SHIKI_TOKENIZES_LINES_OF_ANY_LENGTH: usize = usize::MAX;
const CHECKPOINTS_REPLACE_THE_LINE_CACHE: usize = 0;

#[derive(Clone, Debug)]
pub struct Span {
    range: Range<usize>,
    token: Token,
}

impl Span {
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }

    pub fn scopes(&self) -> Scopes<'_> {
        self.token.scopes()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Highlighted {
    language: Option<&'static str>,
    len: usize,
    spans: Vec<Span>,
    github_dark: OnceLock<Vec<StyledRun>>,
}

impl Highlighted {
    pub(crate) fn plain(len: usize) -> Self {
        Self {
            language: None,
            len,
            spans: Vec::new(),
            github_dark: OnceLock::new(),
        }
    }

    pub(crate) fn new(language: &'static str, len: usize, spans: Vec<Span>) -> Self {
        Self {
            language: Some(language),
            len,
            spans,
            github_dark: OnceLock::new(),
        }
    }

    pub fn language(&self) -> Option<&'static str> {
        self.language
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    pub fn github_dark_runs(&self) -> &[StyledRun] {
        self.github_dark
            .get_or_init(|| CodeTheme::github_dark().runs(self))
    }
}

pub(crate) fn tokenizer_options() -> TokenizerOptions {
    TokenizerOptions {
        max_line_bytes: SHIKI_TOKENIZES_LINES_OF_ANY_LENGTH,
        line_cache_entries: CHECKPOINTS_REPLACE_THE_LINE_CACHE,
    }
}

pub(crate) fn prepare(id: &str) -> PreparedLanguage {
    let language = language(id).unwrap_or_else(|| panic!("{id} is not a Shiki language id"));
    let mut registry = GrammarRegistry::new();
    let mut root = None;
    for name in &language.grammars {
        let grammar = registry
            .add_json(grammar_json(name))
            .unwrap_or_else(|error| panic!("Shiki grammar {name} does not load: {error}"));
        if *name == language.root {
            root = Some(grammar);
        }
    }
    let root =
        root.unwrap_or_else(|| panic!("languages.json lists {id}'s root among its grammars"));
    PreparedLanguage::new(&registry, root)
        .unwrap_or_else(|error| panic!("Shiki language {id} does not prepare: {error}"))
}

pub(crate) fn tokenize_lines(
    tokenizer: &mut Tokenizer,
    state: &mut TokenizerState,
    text: &str,
    offset: usize,
    spans: &mut Vec<Span>,
) {
    let mut start = offset;
    for line in text.split('\n') {
        let content = line.strip_suffix('\r').unwrap_or(line);
        let tokenized = tokenizer
            .tokenize_line(content, state)
            .expect("a line split on newlines, with this tokenizer's own state");
        spans.extend(tokenized.tokens().iter().map(|token| {
            let range = token.range();
            Span {
                range: start + range.start..start + range.end,
                token: token.clone(),
            }
        }));
        start += line.len() + 1;
    }
}

pub fn highlight(language: &str, code: &str) -> Highlighted {
    let Some(id) = language_id(language) else {
        return Highlighted::plain(code.len());
    };
    let prepared = prepare(id);
    let mut tokenizer = Tokenizer::from_prepared(&prepared, tokenizer_options());
    let mut state = tokenizer.initial_state();
    let mut spans = Vec::new();
    tokenize_lines(&mut tokenizer, &mut state, code, 0, &mut spans);
    Highlighted::new(id, code.len(), spans)
}

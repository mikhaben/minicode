use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use syntaxmate::{PreparedLanguage, Tokenizer, TokenizerState};

use crate::languages::language_id;
use crate::spans::{Highlighted, Span, prepare, tokenize_lines, tokenizer_options};

pub const MAX_ENTRIES: usize = 100;
pub const MAX_CACHED_BYTES: usize = 500_000;

struct Checkpoint {
    language: &'static str,
    source: String,
    spans: Vec<Span>,
    tokenizer: Tokenizer,
    state: TokenizerState,
}

#[derive(Default)]
pub struct CodeHighlighter {
    prepared: HashMap<&'static str, PreparedLanguage>,
    results: HashMap<String, Arc<Highlighted>>,
    recency: VecDeque<String>,
    cached_bytes: usize,
    checkpoint: Option<Checkpoint>,
}

impl CodeHighlighter {
    pub fn highlight(&mut self, language: &str, code: &str) -> Arc<Highlighted> {
        let id = language_id(language);
        let key = format!("{}\u{0}{code}", id.unwrap_or("text"));
        if let Some(cached) = self.results.get(&key).cloned() {
            self.recency.retain(|candidate| *candidate != key);
            self.recency.push_back(key);
            return cached;
        }
        let highlighted = Arc::new(match id {
            Some(id) => self.tokenize(id, code),
            None => Highlighted::plain(code.len()),
        });
        self.remember(key, highlighted.clone());
        highlighted
    }

    pub fn cached_results(&self) -> usize {
        self.results.len()
    }

    pub fn cached_bytes(&self) -> usize {
        self.cached_bytes
    }

    fn tokenize(&mut self, id: &'static str, code: &str) -> Highlighted {
        let reusable = self
            .checkpoint
            .take()
            .filter(|checkpoint| checkpoint.language == id && code.starts_with(&checkpoint.source));
        let (mut tokenizer, mut state, mut spans, offset) = match reusable {
            Some(checkpoint) => (
                checkpoint.tokenizer,
                checkpoint.state,
                checkpoint.spans,
                checkpoint.source.len(),
            ),
            None => {
                let prepared = self.prepared.entry(id).or_insert_with(|| prepare(id));
                let tokenizer = Tokenizer::from_prepared(prepared, tokenizer_options());
                let state = tokenizer.initial_state();
                (tokenizer, state, Vec::new(), 0)
            }
        };
        let boundary = code.rfind('\n').map_or(0, |newline| newline + 1);
        if boundary > offset {
            tokenize_lines(
                &mut tokenizer,
                &mut state,
                &code[offset..boundary - 1],
                offset,
                &mut spans,
            );
        }
        let mut all = spans.clone();
        let mut tail = state.clone();
        tokenize_lines(
            &mut tokenizer,
            &mut tail,
            &code[boundary..],
            boundary,
            &mut all,
        );
        if boundary > 0 && boundary <= MAX_CACHED_BYTES {
            self.checkpoint = Some(Checkpoint {
                language: id,
                source: code[..boundary].to_owned(),
                spans,
                tokenizer,
                state,
            });
        }
        Highlighted::new(id, code.len(), all)
    }

    fn remember(&mut self, key: String, highlighted: Arc<Highlighted>) {
        if key.len() > MAX_CACHED_BYTES {
            return;
        }
        self.cached_bytes += key.len();
        self.recency.push_back(key.clone());
        self.results.insert(key, highlighted);
        while self.results.len() > MAX_ENTRIES || self.cached_bytes > MAX_CACHED_BYTES {
            let Some(oldest) = self.recency.pop_front() else {
                break;
            };
            self.results.remove(&oldest);
            self.cached_bytes -= oldest.len();
        }
    }
}

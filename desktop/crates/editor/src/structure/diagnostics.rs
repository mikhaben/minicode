use tree_sitter::Tree;

use super::{SyntaxError, line_end, walk};

const MAX_TOKEN_CHARS: usize = 24;

pub(super) fn collect_diagnostics(tree: &Tree, text: &str) -> Vec<SyntaxError> {
    let mut found = Vec::new();
    if !tree.root_node().has_error() {
        return found;
    }
    walk(tree, |node| {
        if !node.has_error() {
            return false;
        }
        if !node.is_error() && !node.is_missing() {
            return true;
        }
        let (from, to) = (node.start_byte(), node.end_byte());
        let message = if node.is_missing() {
            if node.is_named() {
                format!("Expected {}", node.kind())
            } else {
                format!("Expected {}", quote(node.kind()))
            }
        } else {
            let skipped = text[from..to].trim();
            if !skipped.is_empty() {
                format!("Unexpected {}", quote(skipped))
            } else if let Some(token) = token_at(text, from) {
                format!("Unexpected {}", quote(token))
            } else if from >= text.len() {
                "Unexpected end of file".into()
            } else {
                "Unexpected end of line".into()
            }
        };
        found.push(SyntaxError {
            range: from..to,
            message,
        });
        false
    });
    found
}

fn token_at(text: &str, at: usize) -> Option<&str> {
    let line = &text[at..line_end(text, at)];
    let limit = line
        .char_indices()
        .nth(MAX_TOKEN_CHARS + 1)
        .map_or(line.len(), |(index, _)| index);
    let rest = line[..limit].trim_start();
    let first = rest.chars().next()?;
    let word = |ch: char| ch.is_alphanumeric() || ch == '_';
    let len = if word(first) {
        rest.find(|ch: char| !word(ch)).unwrap_or(rest.len())
    } else {
        first.len_utf8()
    };
    Some(&rest[..len])
}

fn quote(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(MAX_TOKEN_CHARS) {
        Some((at, _)) => format!("\"{}…\"", &flat[..at]),
        None => format!("\"{flat}\""),
    }
}

use std::ops::Range;

use tree_sitter::{Node, Tree};

use super::{Engine, delimiters, first_child, last_child, line_end, line_start, walk};

fn trimmed_end(text: &str, end: usize) -> usize {
    text[..end].trim_end().len()
}

fn inside(node: Node) -> Option<Range<usize>> {
    let (open, close) = delimiters(node)?;
    Some(open.end_byte()..close.map_or(node.end_byte(), |close| close.start_byte()))
}

fn from_line_end(node: Node, text: &str) -> Range<usize> {
    line_end(text, node.start_byte())..trimmed_end(text, node.end_byte())
}

fn block_comment(node: Node, text: &str) -> Option<Range<usize>> {
    let body = &text[node.byte_range()];
    (body.starts_with("/*") && body.ends_with("*/") && body.len() >= 4)
        .then(|| node.start_byte() + 2..node.end_byte() - 2)
}

fn element_fold(node: Node, open_kinds: &[&str], close_kinds: &[&str]) -> Option<Range<usize>> {
    let open = first_child(node)?;
    if !open_kinds.contains(&open.kind()) {
        return None;
    }
    let last = last_child(node)?;
    let to = if close_kinds.contains(&last.kind()) {
        last.start_byte()
    } else {
        node.end_byte()
    };
    Some(open.end_byte()..to)
}

fn fold_for(engine: Engine, node: Node, text: &str) -> Option<Range<usize>> {
    let kind = node.kind();
    match engine {
        Engine::JavaScript | Engine::TypeScript | Engine::Tsx => match kind {
            "statement_block" | "class_body" | "switch_body" | "enum_body" | "object" | "array"
            | "object_type" | "interface_body" => inside(node),
            "comment" => block_comment(node, text),
            "jsx_element" => element_fold(node, &["jsx_opening_element"], &["jsx_closing_element"]),
            _ => None,
        },
        Engine::Json => matches!(kind, "object" | "array")
            .then(|| inside(node))
            .flatten(),
        Engine::Css => match kind {
            "block" | "keyframe_block_list" => inside(node),
            _ => None,
        },
        Engine::Html => (kind == "element")
            .then(|| element_fold(node, &["start_tag"], &["end_tag"]))
            .flatten(),
        Engine::Xml => (kind == "element")
            .then(|| element_fold(node, &["STag"], &["ETag"]))
            .flatten(),
        Engine::Rust => match kind {
            "block_comment" => block_comment(node, text),
            _ if kind.ends_with("block")
                || kind.ends_with("_list")
                || matches!(kind, "parameters" | "arguments" | "token_tree") =>
            {
                inside(node)
            }
            _ => None,
        },
        Engine::Cpp => match kind {
            "declaration_list"
            | "compound_statement"
            | "enumerator_list"
            | "field_declaration_list"
            | "initializer_list" => inside(node),
            "comment" => block_comment(node, text),
            _ => None,
        },
        Engine::Java => match kind {
            "block"
            | "switch_block"
            | "class_body"
            | "element_value_array_initializer"
            | "module_body"
            | "enum_body"
            | "constructor_body"
            | "interface_body"
            | "array_initializer" => inside(node),
            "block_comment" => block_comment(node, text),
            _ => None,
        },
        Engine::Php => match kind {
            "compound_statement"
            | "enum_declaration_list"
            | "declaration_list"
            | "switch_block"
            | "array_creation_expression" => inside(node),
            "colon_block" => Some(node.start_byte() + 1..node.end_byte()),
            "comment" => block_comment(node, text),
            _ => None,
        },
        Engine::Python => match kind {
            "list" | "dictionary" | "set" | "tuple" => inside(node),
            "block" => {
                let colon = node.prev_sibling().filter(|colon| colon.kind() == ":")?;
                Some(colon.end_byte()..node.end_byte())
            }
            "string" => Some(from_line_end(node, text)),
            _ => None,
        },
        Engine::Yaml => match kind {
            "flow_mapping" | "flow_sequence" => inside(node),
            "block_sequence_item" | "block_mapping_pair" | "block_scalar" => {
                Some(from_line_end(node, text))
            }
            _ => None,
        },
        Engine::Markdown => match kind {
            "section" => Some(from_line_end(node, text)),
            "paragraph"
            | "fenced_code_block"
            | "block_quote"
            | "html_block"
            | "indented_code_block"
            | "list_item"
            | "pipe_table" => Some(from_line_end(node, text)),
            _ => None,
        },
        Engine::Sql | Engine::Plain => None,
    }
}

pub(super) fn collect_folds(engine: Engine, tree: &Tree, text: &str) -> Vec<Range<usize>> {
    let mut by_line: std::collections::BTreeMap<usize, Range<usize>> = Default::default();
    walk(tree, |node| {
        let multi_line = node.start_position().row != node.end_position().row;
        let anchored_earlier = engine == Engine::Python && node.kind() == "block";
        if !multi_line && !anchored_earlier {
            return false;
        }
        if let Some(range) = fold_for(engine, node, text) {
            let start_line = line_start(text, range.start.min(text.len()));
            let to = range.end.min(text.len());
            if range.start < to
                && text[range.start..to].contains('\n')
                && to > line_end(text, range.start)
            {
                by_line.entry(start_line).or_insert(range.start..to);
            }
        }
        multi_line
    });
    by_line.into_values().collect()
}

pub(super) fn sql_folds(text: &str) -> Vec<Range<usize>> {
    let mut folds = Vec::new();
    let mut start: Option<usize> = None;
    let mut at = 0;
    while let Some(ch) = text[at..].chars().next() {
        let rest = &text[at..];
        if rest.starts_with("--") {
            at = line_end(text, at);
            continue;
        }
        if rest.starts_with("/*") {
            at = rest.find("*/").map_or(text.len(), |end| at + end + 2);
            continue;
        }
        if matches!(ch, '\'' | '"' | '`') {
            at = text[at + 1..]
                .find(ch)
                .map_or(text.len(), |end| at + 1 + end + 1);
            continue;
        }
        if ch == ';' {
            if let Some(from) = start.take() {
                let limit = text[from..]
                    .char_indices()
                    .nth(100)
                    .map_or(text.len(), |(index, _)| from + index);
                let from = line_end(text, from).min(limit);
                if text[from..at + 1].contains('\n') {
                    folds.push(from..at + 1);
                }
            }
        } else if !ch.is_whitespace() && start.is_none() {
            start = Some(at);
        }
        at += ch.len_utf8();
    }
    folds
}

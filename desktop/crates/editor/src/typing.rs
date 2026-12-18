use crate::commands::leading_columns;
use crate::emmet::{EmmetSyntax, try_expand_emmet};
use crate::history::EditKind;
use crate::model::{EditorModel, INDENT_UNIT};
use crate::selection::Selection;
use crate::structure::{IndentHint, NodeKind, StructureQueries};
use minicode_syntax::editor::EditorLanguage as L;

#[derive(Clone, Copy)]
pub struct Typing<'a> {
    pub language: Option<L>,
    pub structure: Option<&'a dyn StructureQueries>,
}

const VOID_TAGS: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

fn brackets(language: Option<L>) -> &'static [char] {
    match language {
        Some(L::Json) => &['[', '{', '"'],
        Some(L::JavaScript | L::Jsx | L::TypeScript | L::Tsx | L::Sql) => {
            &['(', '[', '{', '\'', '"', '`']
        }
        _ => &['(', '[', '{', '\'', '"'],
    }
}

fn closing(open: char) -> char {
    match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        other => other,
    }
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn closes_tags(language: Option<L>) -> bool {
    matches!(
        language,
        Some(L::Html | L::Xml | L::Jsx | L::Tsx | L::Markdown)
    )
}

fn reindent_trigger(language: Option<L>, line: &str) -> bool {
    let text = line.trim_start();
    let c_like = matches!(text, "{" | "}");
    match language {
        Some(L::JavaScript | L::Jsx | L::TypeScript | L::Tsx) => {
            c_like || matches!(text, "case " | "default:" | "</")
        }
        Some(L::Java | L::Cpp) => c_like || matches!(text, "case " | "default:"),
        Some(L::Php) => {
            c_like
                || matches!(
                    text,
                    "case "
                        | "default:"
                        | "endif"
                        | "endfor"
                        | "endforeach"
                        | "endswitch"
                        | "endwhile"
                        | "else"
                        | "elseif"
                )
        }
        Some(L::Rust) => c_like,
        Some(L::Css) => text == "}",
        Some(L::Json | L::Yaml) => matches!(text, "}" | "]"),
        Some(L::Xml) => text == "</",
        Some(L::Html) => text.strip_prefix("</").is_some_and(|rest| {
            let mut chars = rest.chars();
            let last = chars.next_back();
            let name = chars.as_str();
            !name.is_empty() && name.chars().all(is_word) && last.is_some_and(|ch| !is_word(ch))
        }),
        Some(L::Python) => {
            matches!(
                text,
                "}" | "]" | ")" | "else:" | "elif " | "except " | "finally:"
            ) || text.strip_prefix("case").is_some_and(|rest| {
                rest.starts_with(char::is_whitespace) && !rest.trim_end_matches(':').contains(':')
            })
        }
        _ => false,
    }
}

fn indent_text(columns: usize) -> String {
    " ".repeat(columns)
}

fn hinted_columns(model: &EditorModel, hint: IndentHint) -> usize {
    let base = leading_columns(&model.doc().line_text(hint.base_line));
    let unit = INDENT_UNIT.len();
    if hint.delta >= 0 {
        base + unit * hint.delta as usize
    } else {
        base.saturating_sub(unit * hint.delta.unsigned_abs() as usize)
    }
}

pub fn reindent_line(
    model: &mut EditorModel,
    line: usize,
    structure: &dyn StructureQueries,
) -> bool {
    let Some(hint) = structure.indent_at_line(line) else {
        return false;
    };
    let target = hinted_columns(model, hint);
    let text = model.doc().line_text(line);
    let current = text.len() - text.trim_start_matches([' ', '\t']).len();
    if leading_columns(&text) == target && text[..current].chars().all(|ch| ch == ' ') {
        return false;
    }
    let start = model.doc().line_start(line);
    let head = model.selection().head;
    let shift = |at: usize| {
        if at >= start + current {
            at - current + target
        } else {
            start + target.min(at - start)
        }
    };
    let after = Selection::new(shift(model.selection().anchor), shift(head));
    model.edit(
        vec![(start..start + current, indent_text(target))],
        after,
        EditKind::Input,
    );
    true
}

pub fn type_char(model: &mut EditorModel, ch: char, typing: Typing) {
    let selection = model.selection();
    let pairs = brackets(typing.language);
    if !selection.is_empty() && pairs.contains(&ch) {
        let range = selection.range();
        let inner = model.doc().slice(range.clone());
        let text = format!("{ch}{inner}{}", closing(ch));
        let after = Selection::new(range.start + 1, range.start + 1 + inner.len());
        model.edit(vec![(range, text)], after, EditKind::Input);
        return;
    }
    let head = selection.head;
    let next = model.doc().char_at(head);
    let prev = model.doc().char_before(head);
    let is_closer = matches!(ch, ')' | ']' | '}') || (pairs.contains(&ch) && closing(ch) == ch);
    if selection.is_empty() && is_closer && next == Some(ch) {
        model.set_selection(Selection::cursor(head + ch.len_utf8()));
        return;
    }
    let in_string = typing
        .structure
        .is_some_and(|structure| structure.context_at(head).contains(NodeKind::String));
    if selection.is_empty() && pairs.contains(&ch) && !in_string {
        let next_ok = next.is_none_or(|next| next.is_whitespace() || ")]}:;>,".contains(next));
        let quote = closing(ch) == ch;
        let prev_ok = !quote || prev.is_none_or(|prev| !is_word(prev) && prev != ch);
        if next_ok && prev_ok {
            let text = format!("{ch}{}", closing(ch));
            model.edit(
                vec![(head..head, text)],
                Selection::cursor(head + ch.len_utf8()),
                EditKind::Input,
            );
            return;
        }
    }
    if ch == '>'
        && selection.is_empty()
        && closes_tags(typing.language)
        && let Some(name) = open_tag_before(model, head, typing)
    {
        let text = format!("></{name}>");
        model.edit(
            vec![(head..head, text)],
            Selection::cursor(head + 1),
            EditKind::Input,
        );
        return;
    }
    if ch == '/'
        && selection.is_empty()
        && closes_tags(typing.language)
        && prev == Some('<')
        && let Some(name) = unclosed_element(model, head - 1)
    {
        let skip = usize::from(next == Some('>'));
        let text = format!("/{name}>");
        let caret = head + text.len();
        model.edit(
            vec![(head..head + skip, text)],
            Selection::cursor(caret),
            EditKind::Input,
        );
        return;
    }
    let mut buffer = [0u8; 4];
    model.insert(ch.encode_utf8(&mut buffer));
}

pub fn reindent_after_input(model: &mut EditorModel, typing: Typing) -> bool {
    let head = model.selection().head;
    let line = model.doc().line_of(head);
    let start = model.doc().line_start(line);
    let before = model.doc().slice(start..head);
    if !reindent_trigger(typing.language, &before) {
        return false;
    }
    typing
        .structure
        .is_some_and(|structure| reindent_line(model, line, structure))
}

fn open_tag_before(model: &EditorModel, head: usize, typing: Typing) -> Option<String> {
    let doc = model.doc();
    let start = doc.line_start(doc.line_of(head));
    let before = doc.slice(start..head);
    let open = before.rfind('<')?;
    let tag = &before[open + 1..];
    if tag.contains('>') || tag.ends_with('/') {
        return None;
    }
    let name: String = tag
        .chars()
        .take_while(|ch| is_word(*ch) || matches!(ch, '-' | ':' | '.'))
        .collect();
    if name.is_empty() || !name.chars().next().is_some_and(char::is_alphabetic) {
        return None;
    }
    let rest = &tag[name.len()..];
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    if quotes_open(rest) {
        return None;
    }
    if typing.language != Some(L::Jsx)
        && typing.language != Some(L::Tsx)
        && typing.language != Some(L::Xml)
        && VOID_TAGS.contains(&name.to_lowercase().as_str())
    {
        return None;
    }
    if let Some(structure) = typing.structure {
        let context = structure.context_at(head);
        if context.contains(NodeKind::Comment) || context.contains(NodeKind::AttributeValue) {
            return None;
        }
    }
    Some(name)
}

fn quotes_open(text: &str) -> bool {
    let mut quote: Option<char> = None;
    for ch in text.chars() {
        match quote {
            Some(open) if ch == open => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' || ch == '{' => {
                quote = Some(if ch == '{' { '}' } else { ch })
            }
            None => {}
        }
    }
    quote.is_some()
}

fn unclosed_element(model: &EditorModel, before: usize) -> Option<String> {
    const WINDOW: usize = 64 * 1024;
    let doc = model.doc();
    let mut from = before.saturating_sub(WINDOW);
    while from > 0 && doc.char_at(from).is_none() {
        from -= 1;
    }
    let from = doc.line_start(doc.line_of(from));
    let text = doc.slice(from..before);
    let mut stack: Vec<String> = Vec::new();
    let mut rest = text.as_str();
    while let Some(open) = rest.find('<') {
        rest = &rest[open + 1..];
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        if tag.starts_with('!') || tag.starts_with('?') || tag.ends_with('/') {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            let name = name.trim();
            if let Some(position) = stack.iter().rposition(|open| open == name) {
                stack.truncate(position);
            }
            continue;
        }
        let name: String = tag
            .chars()
            .take_while(|ch| is_word(*ch) || matches!(ch, '-' | ':' | '.'))
            .collect();
        if name.is_empty() || VOID_TAGS.contains(&name.to_lowercase().as_str()) {
            continue;
        }
        stack.push(name);
    }
    stack.pop()
}

pub fn insert_newline(model: &mut EditorModel, typing: Typing) {
    if typing.language == Some(L::Markdown) && continue_markup(model) {
        return;
    }
    let selection = model.selection();
    let range = selection.range();
    let head = range.start;
    let doc = model.doc();
    let line = doc.line_of(head);
    let line_text = doc.line_text(line);
    let current = leading_columns(&line_text);
    let hint = typing
        .structure
        .and_then(|structure| structure.indent_at(head));
    let columns = hint.map_or(current, |hint| hinted_columns(model, hint));
    let prev = doc.char_before(head);
    let next = doc.char_at(range.end);
    let explode = matches!(
        (prev, next),
        (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')'))
    );
    if explode {
        let outer = hint.map_or(current, |hint| {
            hinted_columns(
                model,
                IndentHint {
                    base_line: hint.base_line,
                    delta: 0,
                },
            )
        });
        let inner = outer + INDENT_UNIT.len();
        let text = format!("\n{}\n{}", indent_text(inner), indent_text(outer));
        let caret = head + 1 + inner;
        model.edit(
            vec![(range, text)],
            Selection::cursor(caret),
            EditKind::Input,
        );
        return;
    }
    let text = format!("\n{}", indent_text(columns));
    let caret = head + text.len();
    model.edit(
        vec![(range, text)],
        Selection::cursor(caret),
        EditKind::Input,
    );
}

struct Markup {
    indent: String,
    next: String,
    content_start: usize,
}

fn markup(line: &str) -> Option<Markup> {
    let indent_len = line.len() - line.trim_start().len();
    let (indent, rest) = line.split_at(indent_len);
    if let Some(after) = rest.strip_prefix('>') {
        let spaced = after.starts_with(' ');
        let marker = if spaced { "> " } else { ">" };
        return Some(Markup {
            indent: indent.to_owned(),
            next: marker.into(),
            content_start: indent_len + marker.len(),
        });
    }
    let bullet = rest
        .chars()
        .next()
        .filter(|ch| matches!(ch, '-' | '*' | '+'));
    let (marker, next) = if let Some(bullet) = bullet {
        (bullet.to_string(), bullet.to_string())
    } else {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        let delimiter = rest[digits.len()..]
            .chars()
            .next()
            .filter(|ch| matches!(ch, '.' | ')'))?;
        if digits.is_empty() {
            return None;
        }
        let number: u64 = digits.parse().ok()?;
        (
            format!("{digits}{delimiter}"),
            format!("{}{delimiter}", number + 1),
        )
    };
    let after = &rest[marker.len()..];
    let spaces = after.len() - after.trim_start_matches(' ').len();
    if spaces == 0 && !after.is_empty() {
        return None;
    }
    let spaces = spaces.max(1);
    let after_spaces = after.get(spaces..).unwrap_or("");
    let task = ["[ ] ", "[x] ", "[X] "]
        .iter()
        .find(|task| after_spaces.starts_with(**task))
        .map(|_| "[ ] ");
    let pad = " ".repeat(spaces);
    let marker_text = format!(
        "{marker}{pad}{}",
        task.map_or("", |_| after_spaces.get(..4).unwrap_or(""))
    );
    let next_text = format!("{next}{pad}{}", task.unwrap_or(""));
    Some(Markup {
        indent: indent.to_owned(),
        content_start: indent_len + marker_text.len().min(rest.len()),
        next: next_text,
    })
}

fn continue_markup(model: &mut EditorModel) -> bool {
    let selection = model.selection();
    if !selection.is_empty() {
        return false;
    }
    let head = selection.head;
    let doc = model.doc();
    let line = doc.line_of(head);
    let start = doc.line_start(line);
    let text = doc.line_text(line);
    let Some(markup) = markup(&text) else {
        return false;
    };
    if head - start < markup.content_start.min(text.len()) {
        return false;
    }
    let content = text[markup.content_start.min(text.len())..].trim();
    if content.is_empty() {
        let end = doc.line_end(line);
        model.edit(
            vec![(start..end, String::new())],
            Selection::cursor(start),
            EditKind::Input,
        );
        return true;
    }
    let insert = format!("\n{}{}", markup.indent, markup.next);
    let caret = head + insert.len();
    model.edit(
        vec![(head..head, insert)],
        Selection::cursor(caret),
        EditKind::Input,
    );
    true
}

pub fn backspace(model: &mut EditorModel, typing: Typing) {
    let selection = model.selection();
    if selection.is_empty() {
        let head = selection.head;
        let prev = model.doc().char_before(head);
        let next = model.doc().char_at(head);
        if let (Some(prev), Some(next)) = (prev, next)
            && brackets(typing.language).contains(&prev)
            && closing(prev) == next
        {
            model.edit(
                vec![(
                    head - prev.len_utf8()..head + next.len_utf8(),
                    String::new(),
                )],
                Selection::cursor(head - prev.len_utf8()),
                EditKind::Delete,
            );
            return;
        }
        if typing.language == Some(L::Markdown) {
            let doc = model.doc();
            let line = doc.line_of(head);
            let start = doc.line_start(line);
            let text = doc.line_text(line);
            if let Some(markup) = markup(&text)
                && head - start == markup.content_start.min(text.len())
                && markup.content_start > markup.indent.len()
            {
                let from = start + markup.indent.len();
                model.edit(
                    vec![(from..head, String::new())],
                    Selection::cursor(from),
                    EditKind::Delete,
                );
                return;
            }
        }
    }
    model.delete_backward(false);
}

pub fn tab(model: &mut EditorModel, typing: Typing) -> bool {
    if try_expand_emmet(
        model,
        EmmetSyntax::for_language(typing.language),
        typing.structure,
    ) {
        return true;
    }
    indent_or_insert_tab(model);
    true
}

pub fn indent_or_insert_tab(model: &mut EditorModel) {
    if !model.selection().is_empty() {
        model.indent_more();
        return;
    }
    let head = model.selection().head;
    let doc = model.doc();
    let start = doc.line_start(doc.line_of(head));
    let column = leading_width(&doc.slice(start..head));
    let width = INDENT_UNIT.len();
    let count = width - column % width;
    model.insert(&" ".repeat(count));
}

fn leading_width(text: &str) -> usize {
    text.chars().fold(0, |columns, ch| {
        if ch == '\t' {
            columns + crate::model::TAB_SIZE - columns % crate::model::TAB_SIZE
        } else {
            columns + 1
        }
    })
}

pub fn paste(model: &mut EditorModel, text: &str, typing: Typing) {
    let selection = model.selection();
    if typing.language == Some(L::Markdown) && !selection.is_empty() && is_url(text.trim()) {
        let range = selection.range();
        let label = model.doc().slice(range.clone());
        let link = format!("[{label}]({})", text.trim());
        let caret = range.start + link.len();
        model.edit(
            vec![(range, link)],
            Selection::cursor(caret),
            EditKind::Other,
        );
        return;
    }
    model.replace_selection(text, EditKind::Other);
}

fn is_url(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once("://") else {
        return false;
    };
    !scheme.is_empty()
        && scheme
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
        && !rest.is_empty()
        && !rest.contains(char::is_whitespace)
}

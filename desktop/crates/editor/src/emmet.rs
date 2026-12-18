use crate::history::EditKind;
use crate::model::{EditorModel, INDENT_UNIT};
use crate::selection::Selection;
use crate::structure::{NodeKind, StructureQueries};
use minicode_kernel::{js_space, js_trim};
use minicode_syntax::editor::EditorLanguage as L;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmmetSyntax {
    Html,
    Jsx,
}

impl EmmetSyntax {
    pub fn for_language(language: Option<L>) -> Option<Self> {
        match language? {
            L::Html | L::Markdown => Some(Self::Html),
            L::Jsx | L::Tsx => Some(Self::Jsx),
            _ => None,
        }
    }
}

const HTML_TAGS: &str = "a abbr address area article aside audio b base bdi bdo blockquote body br button canvas caption cite code col colgroup data datalist dd del details dfn dialog div dl dt em embed fieldset figcaption figure footer form h1 h2 h3 h4 h5 h6 head header hgroup hr html i iframe img input ins kbd label legend li link main map mark menu meta meter nav noscript object ol optgroup option output p picture pre progress q rp rt ruby s samp script search section select slot small source span strong style sub summary sup svg path g circle rect line polyline polygon ellipse text tspan defs table tbody td template textarea tfoot th thead time title tr track u ul var video wbr";
const SELF_CLOSING: &str = "area base br col embed hr img input link meta param source track wbr";

const ALWAYS_FORBIDDEN: [NodeKind; 11] = [
    NodeKind::String,
    NodeKind::Comment,
    NodeKind::TagName,
    NodeKind::Attribute,
    NodeKind::AttributeValue,
    NodeKind::OpenTag,
    NodeKind::CloseTag,
    NodeKind::Member,
    NodeKind::Literal,
    NodeKind::Definition,
    NodeKind::Escape,
];
const FORBIDDEN_UNLESS_LINE_START: [NodeKind; 2] = [NodeKind::Arguments, NodeKind::Call];
const BLOCKING_KEYWORDS: [&str; 19] = [
    "const", "let", "var", "function", "class", "import", "export", "typeof", "new", "await",
    "void", "yield", "case", "throw", "else", "of", "in", "as", "from",
];

#[derive(Clone, Debug, PartialEq, Eq)]
struct Piece {
    tag: String,
    id: Option<String>,
    classes: Vec<String>,
    count: usize,
}

fn is_word(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn abbreviation_before(before: &str) -> Option<&str> {
    let start = before
        .char_indices()
        .rev()
        .find(|(_, ch)| js_space(*ch) || "=;,{()\"'`".contains(*ch))
        .map_or(0, |(at, ch)| at + ch.len_utf8());
    let abbr = &before[start..];
    (!abbr.is_empty()).then_some(abbr)
}

fn is_emmet_abbr(abbr: &str, syntax: EmmetSyntax) -> bool {
    if abbr.starts_with('.') || abbr.starts_with('#') {
        return true;
    }
    let tag = abbr
        .split(['.', '#', '*'])
        .next()
        .and_then(|first| first.split('>').next())
        .unwrap_or("");
    if tag.is_empty() {
        return false;
    }
    if syntax == EmmetSyntax::Jsx
        && tag.chars().next().is_some_and(|ch| ch.is_ascii_uppercase())
        && tag.chars().all(is_word)
    {
        return true;
    }
    HTML_TAGS
        .split(' ')
        .any(|known| known == tag.to_lowercase())
}

fn blocked_by_keyword(prefix: &str) -> bool {
    let trimmed = prefix.trim_end_matches(js_space);
    if trimmed.len() == prefix.len() {
        return false;
    }
    let word_start = trimmed
        .char_indices()
        .rev()
        .find(|(_, ch)| !is_word(*ch))
        .map_or(0, |(at, ch)| at + ch.len_utf8());
    BLOCKING_KEYWORDS.contains(&&trimmed[word_start..])
}

fn can_expand_at(prefix: &str, structure: &dyn StructureQueries, at: usize) -> bool {
    if blocked_by_keyword(prefix) {
        return false;
    }
    let at_line_start = js_trim(prefix).is_empty();
    let context = structure.context_at(at);
    !context.kinds.iter().any(|kind| {
        ALWAYS_FORBIDDEN.contains(kind)
            || (!at_line_start && FORBIDDEN_UNLESS_LINE_START.contains(kind))
    })
}

fn parse_abbr(abbr: &str) -> Option<Vec<Piece>> {
    let parts: Vec<&str> = abbr.split('>').map(js_trim).collect();
    if parts.iter().any(|part| part.is_empty()) {
        return None;
    }
    parts.into_iter().map(parse_piece).collect()
}

fn take_name(rest: &str, first_alpha: bool) -> Option<(&str, &str)> {
    let mut end = 0;
    for (at, ch) in rest.char_indices() {
        let ok = if at == 0 && first_alpha {
            ch.is_ascii_alphabetic()
        } else if first_alpha {
            is_word(ch) || ch == ':' || ch == '-'
        } else {
            is_word(ch) || ch == '-'
        };
        if !ok {
            break;
        }
        end = at + ch.len_utf8();
    }
    (end > 0).then(|| (&rest[..end], &rest[end..]))
}

fn parse_piece(part: &str) -> Option<Piece> {
    let mut rest = part;
    let mut count = 1;
    if let Some(star) = rest.rfind('*') {
        let digits = &rest[star + 1..];
        if !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_digit()) {
            count = digits.parse().ok()?;
            if count == 0 {
                return None;
            }
            rest = &rest[..star];
        }
    }
    let mut tag = String::new();
    let mut id = None;
    let mut classes = Vec::new();
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('#') {
            let (name, next) = take_name(after, false)?;
            id = Some(name.to_owned());
            rest = next;
        } else if let Some(after) = rest.strip_prefix('.') {
            let (name, next) = take_name(after, false)?;
            classes.push(name.to_owned());
            rest = next;
        } else {
            let (name, next) = take_name(rest, true)?;
            if !tag.is_empty() {
                return None;
            }
            tag = name.to_owned();
            rest = next;
        }
    }
    if tag.is_empty() {
        if id.is_none() && classes.is_empty() {
            return None;
        }
        tag = "div".into();
    }
    Some(Piece {
        tag,
        id,
        classes,
        count,
    })
}

fn attributes(piece: &Piece, jsx: bool) -> String {
    let mut attrs = Vec::new();
    if let Some(id) = &piece.id {
        attrs.push(format!("id=\"{id}\""));
    }
    if !piece.classes.is_empty() {
        let name = if jsx { "className" } else { "class" };
        attrs.push(format!("{name}=\"{}\"", piece.classes.join(" ")));
    }
    if attrs.is_empty() {
        String::new()
    } else {
        format!(" {}", attrs.join(" "))
    }
}

struct Expansion {
    text: String,
    cursor: Option<usize>,
}

fn render(
    pieces: &[Piece],
    index: usize,
    level: usize,
    jsx: bool,
    indent: &str,
    out: &mut Expansion,
) {
    let Some(piece) = pieces.get(index) else {
        return;
    };
    let pad = format!("{indent}{}", INDENT_UNIT.repeat(level));
    let last = index == pieces.len() - 1;
    let void_tag = last
        && SELF_CLOSING
            .split(' ')
            .any(|tag| tag == piece.tag.to_lowercase());
    let attrs = attributes(piece, jsx);
    for i in 0..piece.count {
        if i > 0 {
            out.text.push('\n');
            out.text.push_str(&pad);
        }
        if void_tag {
            out.text.push_str(&format!("<{}{attrs} />", piece.tag));
            out.cursor.get_or_insert(out.text.len());
            continue;
        }
        out.text.push_str(&format!("<{}{attrs}>", piece.tag));
        if last {
            out.cursor.get_or_insert(out.text.len());
            out.text.push_str(&format!("</{}>", piece.tag));
        } else {
            out.text
                .push_str(&format!("\n{indent}{}", INDENT_UNIT.repeat(level + 1)));
            render(pieces, index + 1, level + 1, jsx, indent, out);
            out.text.push_str(&format!("\n{pad}</{}>", piece.tag));
        }
    }
}

pub fn try_expand_emmet(
    model: &mut EditorModel,
    syntax: Option<EmmetSyntax>,
    structure: Option<&dyn StructureQueries>,
) -> bool {
    let (Some(syntax), Some(structure)) = (syntax, structure) else {
        return false;
    };
    let selection = model.selection();
    if !selection.is_empty() {
        return false;
    }
    let head = selection.head;
    let doc = model.doc();
    let line = doc.line_of(head);
    let line_start = doc.line_start(line);
    let text = doc.line_text(line);
    let column = head - line_start;
    if text[column..].chars().next().is_some_and(is_word) {
        return false;
    }
    let before = &text[..column];
    let Some(abbr) = abbreviation_before(before) else {
        return false;
    };
    if !is_emmet_abbr(abbr, syntax) {
        return false;
    }
    let from = head - abbr.len();
    if !can_expand_at(&text[..column - abbr.len()], structure, from) {
        return false;
    }
    let Some(pieces) = parse_abbr(abbr) else {
        return false;
    };
    let indent: String = text.chars().take_while(|ch| js_space(*ch)).collect();
    let mut out = Expansion {
        text: String::new(),
        cursor: None,
    };
    render(&pieces, 0, 0, syntax == EmmetSyntax::Jsx, &indent, &mut out);
    if out.text.is_empty() || out.text == abbr {
        return false;
    }
    let cursor = from + out.cursor.unwrap_or(0);
    model.edit(
        vec![(from..head, out.text)],
        Selection::cursor(cursor),
        EditKind::Other,
    );
    true
}

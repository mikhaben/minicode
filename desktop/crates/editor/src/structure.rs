use crate::buffer::{Document, Revision};
use minicode_syntax::editor::EditorLanguage as L;
use std::ops::Range;
use std::sync::Arc;
use tree_sitter::{InputEdit, Language, Node, Parser, Point, Tree};

mod diagnostics;
mod folds;
mod kinds;

use diagnostics::collect_diagnostics;
use folds::{collect_folds, sql_folds};
use kinds::node_kind;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Engine {
    JavaScript,
    TypeScript,
    Tsx,
    Json,
    Css,
    Html,
    Python,
    Rust,
    Cpp,
    Java,
    Yaml,
    Markdown,
    Php,
    Xml,
    Sql,
    Plain,
}

impl Engine {
    pub fn for_language(language: Option<L>) -> Self {
        let Some(language) = language else {
            return Self::Plain;
        };
        match language {
            L::JavaScript | L::Jsx => Self::JavaScript,
            L::TypeScript => Self::TypeScript,
            L::Tsx => Self::Tsx,
            L::Json => Self::Json,
            L::Css => Self::Css,
            L::Html => Self::Html,
            L::Python => Self::Python,
            L::Rust => Self::Rust,
            L::Cpp => Self::Cpp,
            L::Java => Self::Java,
            L::Yaml => Self::Yaml,
            L::Markdown => Self::Markdown,
            L::Php => Self::Php,
            L::Xml => Self::Xml,
            L::Sql => Self::Sql,
            _ => Self::Plain,
        }
    }

    fn grammar(self) -> Option<Language> {
        let function = match self {
            Self::JavaScript => tree_sitter_javascript::LANGUAGE,
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX,
            Self::Json => tree_sitter_json::LANGUAGE,
            Self::Css => tree_sitter_css::LANGUAGE,
            Self::Html => tree_sitter_html::LANGUAGE,
            Self::Python => tree_sitter_python::LANGUAGE,
            Self::Rust => tree_sitter_rust::LANGUAGE,
            Self::Cpp => tree_sitter_cpp::LANGUAGE,
            Self::Java => tree_sitter_java::LANGUAGE,
            Self::Yaml => tree_sitter_yaml::LANGUAGE,
            Self::Markdown => tree_sitter_md::LANGUAGE,
            Self::Php => tree_sitter_php::LANGUAGE_PHP,
            Self::Xml => tree_sitter_xml::LANGUAGE_XML,
            Self::Sql | Self::Plain => return None,
        };
        Some(Language::new(function))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    String,
    Comment,
    TagName,
    Attribute,
    AttributeValue,
    OpenTag,
    CloseTag,
    JsxElement,
    Escape,
    CssDeclaration,
    CssPropertyName,
    CssValue,
    CssSelector,
    Block,
    Call,
    Member,
    Arguments,
    Literal,
    Definition,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    pub range: Range<usize>,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagPair {
    pub name: String,
    pub open: Range<usize>,
    pub close: Option<Range<usize>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Context {
    pub kinds: Vec<NodeKind>,
}

impl Context {
    pub fn contains(&self, kind: NodeKind) -> bool {
        self.kinds.contains(&kind)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndentHint {
    pub base_line: usize,
    pub delta: i8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalKind {
    Variable,
    Function,
    Class,
    Type,
    Namespace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalName {
    pub name: String,
    pub kind: LocalKind,
}

pub trait StructureQueries: Send + Sync {
    fn diagnostics(&self) -> &[SyntaxError];
    fn folds(&self) -> &[Range<usize>];
    fn tag_at(&self, offset: usize) -> Option<TagPair>;
    fn context_at(&self, offset: usize) -> Context;
    fn indent_at(&self, offset: usize) -> Option<IndentHint>;
    fn indent_at_line(&self, line: usize) -> Option<IndentHint>;
    fn scopes_at(&self, offset: usize) -> Vec<LocalName>;
    fn syntax_move(&self, head: usize, forward: bool) -> usize;
    fn parent_syntax(&self, range: Range<usize>) -> Option<Range<usize>>;
}

#[derive(Clone)]
pub struct StructureSnapshot {
    pub revision: Revision,
    pub language: Option<L>,
    inner: Arc<dyn StructureQueries>,
}

impl StructureSnapshot {
    pub fn new(revision: Revision, language: Option<L>, inner: Arc<dyn StructureQueries>) -> Self {
        Self {
            revision,
            language,
            inner,
        }
    }

    pub fn queries(&self) -> &dyn StructureQueries {
        self.inner.as_ref()
    }

    pub fn is_current(&self, revision: Revision) -> bool {
        self.revision == revision
    }

    pub fn for_edit(&self, revision: Revision) -> Option<&dyn StructureQueries> {
        self.is_current(revision).then(|| self.inner.as_ref())
    }
}

pub struct Analyzer {
    language: Option<L>,
    engine: Engine,
    parser: Option<Parser>,
    tree: Option<Tree>,
    text: String,
}

impl Analyzer {
    pub fn new(language: Option<L>) -> Self {
        let engine = Engine::for_language(language);
        let parser = engine.grammar().and_then(|grammar| {
            let mut parser = Parser::new();
            parser.set_language(&grammar).ok().map(|_| parser)
        });
        Self {
            language,
            engine,
            parser,
            tree: None,
            text: String::new(),
        }
    }

    pub fn engine(&self) -> Engine {
        self.engine
    }

    pub fn analyse(&mut self, doc: &Document, revision: Revision) -> StructureSnapshot {
        let text = doc.text();
        let inner: Arc<dyn StructureQueries> = match self.parser.as_mut() {
            None => Arc::new(PlainStructure::new(self.engine, &text)),
            Some(parser) => {
                let old = self.tree.take().map(|mut tree| {
                    if let Some(edit) = input_edit(&self.text, &text) {
                        tree.edit(&edit);
                    }
                    tree
                });
                match parser.parse(&text, old.as_ref()) {
                    Some(tree) => {
                        self.tree = Some(tree.clone());
                        Arc::new(TreeStructure::new(self.engine, tree, text.clone()))
                    }
                    None => Arc::new(PlainStructure::new(self.engine, &text)),
                }
            }
        };
        self.text = text;
        StructureSnapshot::new(revision, self.language, inner)
    }
}

pub fn analyse(language: Option<L>, doc: &Document, revision: Revision) -> StructureSnapshot {
    Analyzer::new(language).analyse(doc, revision)
}

fn input_edit(old: &str, new: &str) -> Option<InputEdit> {
    if old == new {
        return None;
    }
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let mut start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let room = a.len().min(b.len()) - start;
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(room)
        .take_while(|(x, y)| x == y)
        .count();
    while !old.is_char_boundary(start) {
        start -= 1;
    }
    let (mut old_end, mut new_end) = (a.len() - suffix, b.len() - suffix);
    while !old.is_char_boundary(old_end) {
        old_end += 1;
        new_end += 1;
    }
    Some(InputEdit {
        start_byte: start,
        old_end_byte: old_end,
        new_end_byte: new_end,
        start_position: point(old, start),
        old_end_position: point(old, old_end),
        new_end_position: point(new, new_end),
    })
}

fn point(text: &str, at: usize) -> Point {
    let before = &text.as_bytes()[..at];
    let row = before.iter().filter(|byte| **byte == b'\n').count();
    let column = at
        - before
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |i| i + 1);
    Point::new(row, column)
}

fn walk(tree: &Tree, mut visit: impl FnMut(Node) -> bool) {
    let mut cursor = tree.walk();
    loop {
        if visit(cursor.node()) && cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |end| at + end)
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

fn first_child<'a>(node: Node<'a>) -> Option<Node<'a>> {
    node.child(0)
}

fn last_child<'a>(node: Node<'a>) -> Option<Node<'a>> {
    node.child(node.child_count().checked_sub(1)? as u32)
}

fn closer(open: &str) -> Option<&'static str> {
    match open {
        "{" => Some("}"),
        "[" => Some("]"),
        "(" => Some(")"),
        _ => None,
    }
}

fn delimiters<'a>(node: Node<'a>) -> Option<(Node<'a>, Option<Node<'a>>)> {
    let open = first_child(node)?;
    if open.is_named() {
        return None;
    }
    let close = closer(open.kind())?;
    let last = last_child(node)?;
    let closed =
        (last.id() != open.id() && !last.is_named() && last.kind() == close && !last.is_missing())
            .then_some(last);
    Some((open, closed))
}

fn is_string_kind(kind: &str) -> bool {
    matches!(
        kind,
        "string"
            | "template_string"
            | "string_fragment"
            | "string_content"
            | "raw_string_literal"
            | "char_literal"
            | "string_literal"
            | "string_value"
            | "interpreted_string_literal"
            | "encapsed_string"
            | "heredoc"
            | "double_quote_scalar"
            | "single_quote_scalar"
            | "character_literal"
            | "text_block"
    )
}

struct TreeStructure {
    engine: Engine,
    tree: Tree,
    text: String,
    diagnostics: Vec<SyntaxError>,
    folds: Vec<Range<usize>>,
}

impl TreeStructure {
    fn new(engine: Engine, tree: Tree, text: String) -> Self {
        let diagnostics = collect_diagnostics(&tree, &text);
        let folds = collect_folds(engine, &tree, &text);
        Self {
            engine,
            tree,
            text,
            diagnostics,
            folds,
        }
    }

    fn node_before(&self, offset: usize) -> Node<'_> {
        let root = self.tree.root_node();
        let offset = offset.min(self.text.len());
        if offset == 0 {
            return root.descendant_for_byte_range(0, 0).unwrap_or(root);
        }
        root.descendant_for_byte_range(offset - 1, offset)
            .unwrap_or(root)
    }

    fn resolve(&self, pos: usize, side: i8) -> Node<'_> {
        let mut node = self.tree.root_node();
        'descend: loop {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                let (from, to) = (child.start_byte(), child.end_byte());
                let enters = match side {
                    1 => from <= pos && pos < to,
                    -1 => from < pos && pos <= to,
                    _ => from < pos && pos < to,
                };
                if enters {
                    node = child;
                    continue 'descend;
                }
            }
            return node;
        }
    }

    fn interesting(&self, node: Node, forward: bool) -> bool {
        if bracket_toward(node.kind(), forward).is_some() {
            return true;
        }
        let text = &self.text[node.byte_range()];
        let meaningful = text.len() > 2
            || text
                .chars()
                .any(|ch| !ch.is_whitespace() && !",.;:".contains(ch));
        (!text.is_empty() && meaningful) || node.child_count() > 0
    }

    fn matching_bracket<'tree>(&self, node: Node<'tree>, forward: bool) -> Option<Node<'tree>> {
        let closer = bracket_toward(node.kind(), forward)?;
        let mut depth = 0usize;
        let mut sibling = if forward {
            node.next_sibling()
        } else {
            node.prev_sibling()
        };
        while let Some(current) = sibling {
            if current.kind() == node.kind() {
                depth += 1;
            } else if current.kind() == closer {
                if depth == 0 {
                    return Some(current);
                }
                depth -= 1;
            }
            sibling = if forward {
                current.next_sibling()
            } else {
                current.prev_sibling()
            };
        }
        None
    }

    fn tag_name(&self, tag: Node) -> Option<Range<usize>> {
        let mut cursor = tag.walk();
        let found = tag.children(&mut cursor).find(|child| {
            matches!(
                child.kind(),
                "tag_name"
                    | "Name"
                    | "identifier"
                    | "member_expression"
                    | "nested_identifier"
                    | "namespace_name"
                    | "jsx_namespace_name"
            )
        });
        found.map(|node| node.byte_range())
    }

    fn indent_scope(&self, offset: usize, line_rest: &str) -> Option<IndentHint> {
        if offset == 0 {
            return None;
        }
        let offset = offset.min(self.text.len());
        if self.engine == Engine::Python
            && self.text[line_start(&self.text, offset)..offset]
                .trim_end()
                .ends_with(':')
        {
            return Some(IndentHint {
                base_line: self.line_of(offset),
                delta: 1,
            });
        }
        let mut node = Some(self.node_before(offset));
        while let Some(current) = node {
            if let Some((open, close)) = delimiters(current)
                && offset >= open.end_byte()
                && close.is_none_or(|close| offset <= close.start_byte())
            {
                let delta = close
                    .filter(|close| line_rest.starts_with(&self.text[close.byte_range()]))
                    .map_or(1, |_| 0);
                return Some(IndentHint {
                    base_line: open.start_position().row,
                    delta,
                });
            }
            if let Some(hint) = self.element_indent(current, offset, line_rest) {
                return Some(hint);
            }
            if self.engine == Engine::Python
                && current.kind() == "block"
                && let Some(header) = current.parent()
            {
                return Some(IndentHint {
                    base_line: header.start_position().row,
                    delta: 1,
                });
            }
            node = current.parent();
        }
        None
    }

    fn element_indent(&self, node: Node, offset: usize, line_rest: &str) -> Option<IndentHint> {
        let (open_kind, close_kind) = match (self.engine, node.kind()) {
            (Engine::Html, "element") => ("start_tag", "end_tag"),
            (Engine::Xml, "element") => ("STag", "ETag"),
            (Engine::JavaScript | Engine::TypeScript | Engine::Tsx, "jsx_element") => {
                ("jsx_opening_element", "jsx_closing_element")
            }
            _ => return None,
        };
        let open = first_child(node).filter(|open| open.kind() == open_kind)?;
        let close = last_child(node).filter(|close| close.kind() == close_kind);
        if offset < open.end_byte() || close.is_some_and(|close| offset > close.start_byte()) {
            return None;
        }
        let delta = if line_rest.starts_with("</") { 0 } else { 1 };
        Some(IndentHint {
            base_line: open.start_position().row,
            delta,
        })
    }

    fn line_of(&self, offset: usize) -> usize {
        self.text.as_bytes()[..offset.min(self.text.len())]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count()
    }

    fn locals(&self, scope: Node, names: &mut Vec<LocalName>) {
        let mut cursor = scope.walk();
        for child in scope.named_children(&mut cursor) {
            self.declare(child, names);
        }
    }

    fn push(&self, node: Option<Node>, kind: LocalKind, names: &mut Vec<LocalName>) {
        if let Some(node) = node {
            let name = self.text[node.byte_range()].to_owned();
            if !name.is_empty() && !names.iter().any(|local| local.name == name) {
                names.push(LocalName { name, kind });
            }
        }
    }

    fn identifiers(&self, node: Node, kind: LocalKind, names: &mut Vec<LocalName>) {
        match node.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => {
                self.push(Some(node), kind, names)
            }
            "type_annotation" | "type" => {}
            "assignment_pattern" | "default_parameter" | "required_parameter"
            | "optional_parameter" | "pair_pattern" => {
                let target = node
                    .child_by_field_name("left")
                    .or_else(|| node.child_by_field_name("name"))
                    .or_else(|| node.child_by_field_name("pattern"))
                    .or_else(|| node.child_by_field_name("value"));
                if let Some(target) = target {
                    self.identifiers(target, kind, names);
                }
            }
            _ => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    self.identifiers(child, kind, names);
                }
            }
        }
    }

    fn declare(&self, node: Node, names: &mut Vec<LocalName>) {
        let name = node.child_by_field_name("name");
        match (self.engine, node.kind()) {
            (Engine::Python, "function_definition") => self.push(name, LocalKind::Function, names),
            (Engine::Python, "class_definition") => self.push(name, LocalKind::Class, names),
            (Engine::Python, "assignment") => {
                if let Some(left) = node.child_by_field_name("left") {
                    self.identifiers(left, LocalKind::Variable, names);
                }
            }
            (Engine::Python, "for_statement") => {
                if let Some(left) = node.child_by_field_name("left") {
                    self.identifiers(left, LocalKind::Variable, names);
                }
                self.descend(node, names);
            }
            (Engine::Python, "import_statement" | "import_from_statement") => {
                let mut cursor = node.walk();
                for child in node.children_by_field_name("name", &mut cursor) {
                    let target = match child.kind() {
                        "aliased_import" => child.child_by_field_name("alias"),
                        _ => child.named_child(child.named_child_count().saturating_sub(1) as u32),
                    };
                    self.push(target, LocalKind::Namespace, names);
                }
            }
            (Engine::Python, _) => self.descend(node, names),
            (_, "function_declaration" | "generator_function_declaration") => {
                self.push(name, LocalKind::Function, names)
            }
            (_, "class_declaration" | "abstract_class_declaration") => {
                self.push(name, LocalKind::Class, names)
            }
            (_, "type_alias_declaration" | "interface_declaration" | "enum_declaration") => {
                self.push(name, LocalKind::Type, names)
            }
            (_, "variable_declarator") => {
                if let Some(name) = name {
                    self.identifiers(name, LocalKind::Variable, names);
                }
            }
            (_, "import_clause" | "named_imports" | "namespace_import") => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    match child.kind() {
                        "identifier" => self.push(Some(child), LocalKind::Namespace, names),
                        "import_specifier" => self.push(
                            child
                                .child_by_field_name("alias")
                                .or_else(|| child.child_by_field_name("name")),
                            LocalKind::Namespace,
                            names,
                        ),
                        _ => self.declare(child, names),
                    }
                }
            }
            (
                _,
                "function_expression"
                | "arrow_function"
                | "method_definition"
                | "class_body"
                | "statement_block"
                | "class",
            ) => {}
            _ => self.descend(node, names),
        }
    }

    fn descend(&self, node: Node, names: &mut Vec<LocalName>) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.declare(child, names);
        }
    }

    fn is_scope(&self, node: Node) -> bool {
        match self.engine {
            Engine::Python => matches!(
                node.kind(),
                "module" | "function_definition" | "class_definition" | "lambda"
            ),
            Engine::JavaScript | Engine::TypeScript | Engine::Tsx => matches!(
                node.kind(),
                "program"
                    | "statement_block"
                    | "function_declaration"
                    | "function_expression"
                    | "arrow_function"
                    | "method_definition"
                    | "generator_function_declaration"
                    | "for_statement"
                    | "for_in_statement"
                    | "class_body"
            ),
            _ => false,
        }
    }

    fn scope_parameters(&self, scope: Node, names: &mut Vec<LocalName>) {
        let parameters = scope
            .child_by_field_name("parameters")
            .or_else(|| scope.child_by_field_name("parameter"));
        if let Some(parameters) = parameters {
            self.identifiers(parameters, LocalKind::Variable, names);
        }
        if matches!(scope.kind(), "for_statement" | "for_in_statement") {
            let mut cursor = scope.walk();
            for child in scope.named_children(&mut cursor) {
                if child.kind() != "statement_block" {
                    self.declare(child, names);
                }
            }
        }
    }
}

impl StructureQueries for TreeStructure {
    fn diagnostics(&self) -> &[SyntaxError] {
        &self.diagnostics
    }

    fn folds(&self) -> &[Range<usize>] {
        &self.folds
    }

    fn tag_at(&self, offset: usize) -> Option<TagPair> {
        let tag_kinds: &[&str] = match self.engine {
            Engine::Html => &["start_tag", "end_tag"],
            Engine::Xml => &["STag", "ETag"],
            Engine::JavaScript | Engine::TypeScript | Engine::Tsx => {
                &["jsx_opening_element", "jsx_closing_element"]
            }
            _ => return None,
        };
        let element_kinds = ["element", "jsx_element"];
        let root = self.tree.root_node();
        let offset = offset.min(self.text.len());
        let candidates = [
            root.descendant_for_byte_range(offset, offset),
            offset
                .checked_sub(1)
                .and_then(|before| root.descendant_for_byte_range(before, offset)),
        ];
        for start in candidates.into_iter().flatten() {
            let mut node = Some(start);
            let mut tag = None;
            while let Some(current) = node {
                if tag_kinds.contains(&current.kind()) {
                    tag = Some(current);
                    break;
                }
                if element_kinds.contains(&current.kind()) {
                    break;
                }
                node = current.parent();
            }
            let Some(element) = tag.and_then(|tag| tag.parent()) else {
                continue;
            };
            if !element_kinds.contains(&element.kind()) {
                continue;
            }
            let open = first_child(element)?;
            let close = last_child(element)
                .filter(|close| close.id() != open.id() && tag_kinds[1..].contains(&close.kind()));
            let open_name = self.tag_name(open)?;
            return Some(TagPair {
                name: self.text[open_name.clone()].to_owned(),
                open: open_name,
                close: close.and_then(|close| self.tag_name(close)),
            });
        }
        None
    }

    fn context_at(&self, offset: usize) -> Context {
        let mut kinds = Vec::new();
        let mut node = Some(self.node_before(offset));
        while let Some(current) = node {
            let kind = node_kind(self.engine, current);
            if kind != NodeKind::Other && kinds.last() != Some(&kind) {
                kinds.push(kind);
            }
            node = current.parent();
        }
        Context { kinds }
    }

    fn indent_at(&self, offset: usize) -> Option<IndentHint> {
        let end = line_end(&self.text, offset.min(self.text.len()));
        let rest = self.text[offset.min(self.text.len())..end].trim_start();
        self.indent_scope(offset, rest)
    }

    fn indent_at_line(&self, line: usize) -> Option<IndentHint> {
        let mut start = 0;
        for _ in 0..line {
            start = line_end(&self.text, start) + 1;
            if start > self.text.len() {
                return None;
            }
        }
        let end = line_end(&self.text, start);
        let text = &self.text[start..end];
        let offset = start + (text.len() - text.trim_start().len());
        self.indent_scope(offset, text.trim_start())
    }

    fn scopes_at(&self, offset: usize) -> Vec<LocalName> {
        let mut names = Vec::new();
        if !matches!(
            self.engine,
            Engine::JavaScript | Engine::TypeScript | Engine::Tsx | Engine::Python
        ) {
            return names;
        }
        let mut node = Some(self.node_before(offset));
        while let Some(current) = node {
            if self.is_scope(current) {
                self.scope_parameters(current, &mut names);
                let body = current
                    .child_by_field_name("body")
                    .filter(|body| body.kind() == "block")
                    .unwrap_or(current);
                self.locals(body, &mut names);
            }
            node = current.parent();
        }
        names
    }

    fn syntax_move(&self, head: usize, forward: bool) -> usize {
        let len = self.text.len();
        let head = head.min(len);
        let mut node = self.resolve(head, 0);
        let mut at = head;
        loop {
            let mut cursor = node.walk();
            let next = if forward {
                node.children(&mut cursor)
                    .find(|child| child.end_byte() > at)
            } else {
                node.children(&mut cursor)
                    .filter(|child| child.start_byte() < at)
                    .last()
            };
            let Some(next) = next else {
                break;
            };
            if self.interesting(next, forward) {
                node = next;
            } else {
                at = if forward {
                    next.end_byte()
                } else {
                    next.start_byte()
                };
            }
        }
        if node.parent().is_none() {
            return if forward { len } else { 0 };
        }
        let end = self.matching_bracket(node, forward).unwrap_or(node);
        if forward {
            end.end_byte()
        } else {
            end.start_byte()
        }
    }

    fn parent_syntax(&self, range: Range<usize>) -> Option<Range<usize>> {
        let mut node = self.resolve(range.start, 1);
        if range.is_empty() {
            let before = self.resolve(range.start, -1);
            if before.start_byte() >= node.start_byte() && before.end_byte() <= node.end_byte() {
                node = before;
            }
        }
        let mut current = Some(node);
        while let Some(node) = current {
            let parent = node.parent();
            let (from, to) = (node.start_byte(), node.end_byte());
            let grows =
                (from < range.start && to >= range.end) || (to > range.end && from <= range.start);
            if grows && parent.is_some() {
                return Some(from..to);
            }
            current = parent;
        }
        None
    }
}

struct PlainStructure {
    folds: Vec<Range<usize>>,
    len: usize,
}

impl PlainStructure {
    fn new(engine: Engine, text: &str) -> Self {
        let folds = if engine == Engine::Sql {
            sql_folds(text)
        } else {
            Vec::new()
        };
        Self {
            folds,
            len: text.len(),
        }
    }
}

impl StructureQueries for PlainStructure {
    fn diagnostics(&self) -> &[SyntaxError] {
        &[]
    }

    fn folds(&self) -> &[Range<usize>] {
        &self.folds
    }

    fn tag_at(&self, _offset: usize) -> Option<TagPair> {
        None
    }

    fn context_at(&self, _offset: usize) -> Context {
        Context::default()
    }

    fn indent_at(&self, _offset: usize) -> Option<IndentHint> {
        None
    }

    fn indent_at_line(&self, _line: usize) -> Option<IndentHint> {
        None
    }

    fn scopes_at(&self, _offset: usize) -> Vec<LocalName> {
        Vec::new()
    }

    fn syntax_move(&self, _head: usize, forward: bool) -> usize {
        if forward { self.len } else { 0 }
    }

    fn parent_syntax(&self, _range: Range<usize>) -> Option<Range<usize>> {
        None
    }
}

fn bracket_toward(kind: &str, forward: bool) -> Option<&'static str> {
    match (kind, forward) {
        ("(", true) => Some(")"),
        ("[", true) => Some("]"),
        ("{", true) => Some("}"),
        (")", false) => Some("("),
        ("]", false) => Some("["),
        ("}", false) => Some("{"),
        _ => None,
    }
}

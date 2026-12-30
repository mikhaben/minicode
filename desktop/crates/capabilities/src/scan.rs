use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};
use tree_sitter::{Node, Parser, Tree};

type Imports = BTreeMap<String, String>;

fn children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

fn tokens(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).collect()
}

fn text<'a>(node: Node<'_>, code: &'a str) -> &'a str {
    &code[node.byte_range()]
}

fn field<'a>(node: Node<'a>, name: &str) -> Result<Node<'a>, String> {
    node.child_by_field_name(name).ok_or_else(|| {
        format!(
            "{}:{}: missing {name}",
            node.kind(),
            node.start_position().row + 1
        )
    })
}

fn parse(code: &str, path: &Path) -> Result<Tree, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .map_err(|e| e.to_string())?;
    let tree = parser
        .parse(code, None)
        .ok_or("Rust parser returned no tree")?;
    if tree.root_node().has_error() {
        let mut pending = vec![tree.root_node()];
        while let Some(node) = pending.pop() {
            if node.is_error() || node.is_missing() {
                return Err(format!(
                    "{}:{}: Rust parse error near {}",
                    path.display(),
                    node.start_position().row + 1,
                    text(node, code)
                ));
            }
            pending.extend(children(node).into_iter().rev());
        }
        return Err(format!("{}: Rust parse error", path.display()));
    }
    Ok(tree)
}

struct Source {
    path: PathBuf,
    module: String,
    code: String,
    tree: Tree,
    start: usize,
    end: usize,
    imports: Imports,
}

impl Source {
    fn text(&self, node: Node<'_>) -> &str {
        text(node, &self.code)
    }

    fn locator(&self, node: Node<'_>) -> String {
        format!("{}:{}", self.path.display(), node.start_position().row + 1)
    }

    fn scope(&self) -> Node<'_> {
        self.tree
            .root_node()
            .named_descendant_for_byte_range(self.start, self.end)
            .expect("indexed module scope exists")
    }

    fn resolve(&self, name: &str, local: &Imports) -> String {
        let mut parts = name.trim().split("::").peekable();
        let head = parts.next().unwrap_or_default();
        let mut base = match head {
            "crate" => self
                .module
                .split("::")
                .next()
                .unwrap_or_default()
                .to_owned(),
            "self" => self.module.clone(),
            "super" => self
                .module
                .rsplit_once("::")
                .map_or(self.module.clone(), |p| p.0.to_owned()),
            _ => local
                .get(head)
                .or_else(|| self.imports.get(head))
                .cloned()
                .unwrap_or_else(|| {
                    if head.starts_with("minicode_") || head == "minibot_native" || head == "gpui" {
                        head.to_owned()
                    } else {
                        format!("{}::{head}", self.module)
                    }
                }),
        };
        if head == "super" {
            while parts.peek() == Some(&"super") {
                parts.next();
                base = base
                    .rsplit_once("::")
                    .map_or(base.clone(), |p| p.0.to_owned());
            }
        }
        for part in parts {
            base.push_str("::");
            base.push_str(part);
        }
        base
    }
}

#[derive(Clone, Serialize)]
pub struct Marker {
    pub kind: String,
    pub name: String,
    pub source: String,
}

#[derive(Serialize)]
pub struct Witness {
    pub name: String,
    pub source: String,
    pub function: String,
    pub marker: String,
}

pub struct Project {
    sources: Vec<Source>,
    pub markers: BTreeMap<String, Marker>,
    inventory: BTreeMap<String, BTreeSet<String>>,
    schema: Value,
    loaded: BTreeSet<PathBuf>,
}

fn split_arguments(node: Node<'_>, code: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut angle = 0_i32;
    let mut start = node.start_byte() + 1;
    for token in tokens(node).into_iter().skip(1) {
        match text(token, code) {
            "<" => angle += 1,
            ">" => angle -= 1,
            ">>" => angle -= 2,
            "," if angle == 0 => {
                parts.push(code[start..token.start_byte()].trim().to_owned());
                start = token.end_byte();
            }
            _ => {}
        }
    }
    parts.push(code[start..node.end_byte() - 1].trim().to_owned());
    parts
}

fn cfg_value(value: &str) -> Option<bool> {
    match value {
        "test" | "feature=\"testing\"" | "feature=\"test-support\"" => Some(false),
        _ => {
            let (name, rest) = value.split_once('(')?;
            let inner = rest.strip_suffix(')')?;
            if name == "not" {
                return cfg_value(inner).map(|v| !v);
            }
            let mut depth = 0_i32;
            let mut start = 0;
            let mut values = Vec::new();
            for (i, ch) in inner.char_indices() {
                match ch {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    ',' if depth == 0 => {
                        values.push(cfg_value(&inner[start..i]));
                        start = i + 1;
                    }
                    _ => {}
                }
            }
            if start < inner.len() {
                values.push(cfg_value(&inner[start..]));
            }
            match name {
                "all" if values.contains(&Some(false)) => Some(false),
                "all" if values.iter().all(|v| *v == Some(true)) => Some(true),
                "any" if values.contains(&Some(true)) => Some(true),
                "any" if values.iter().all(|v| *v == Some(false)) => Some(false),
                _ => None,
            }
        }
    }
}

fn disabled(attributes: &[String]) -> bool {
    attributes.iter().any(|attribute| {
        let compact = attribute.replace(char::is_whitespace, "");
        compact
            .strip_prefix("#[cfg(")
            .or_else(|| compact.strip_prefix("#![cfg("))
            .and_then(|v| v.strip_suffix(")]"))
            .and_then(cfg_value)
            == Some(false)
    })
}

fn production_children<'a>(node: Node<'a>, code: &str) -> Vec<Node<'a>> {
    let mut result = Vec::new();
    let mut attributes = Vec::new();
    for child in children(node) {
        if child.kind() == "inner_attribute_item" && disabled(&[text(child, code).to_owned()]) {
            return Vec::new();
        }
        if child.kind() == "attribute_item" {
            attributes.push(text(child, code).to_owned());
        } else if !child.kind().ends_with("comment") {
            if !disabled(&attributes) {
                result.push(child);
            }
            attributes.clear();
        }
    }
    result
}

fn use_paths(node: Node<'_>, code: &str, prefix: &str, result: &mut Imports) {
    match node.kind() {
        "use_declaration" => {
            if let Some(arg) = node.child_by_field_name("argument") {
                use_paths(arg, code, prefix, result);
            }
        }
        "scoped_use_list" => {
            let path = node
                .child_by_field_name("path")
                .map(|n| text(n, code))
                .unwrap_or_default();
            let next = if prefix.is_empty() {
                path.to_owned()
            } else {
                format!("{prefix}::{path}")
            };
            if let Some(list) = node.child_by_field_name("list") {
                use_paths(list, code, &next, result);
            }
        }
        "use_list" => {
            for child in children(node) {
                use_paths(child, code, prefix, result);
            }
        }
        "use_as_clause" => {
            if let (Some(path), Some(alias)) = (
                node.child_by_field_name("path"),
                node.child_by_field_name("alias"),
            ) {
                let name = text(path, code);
                let path = if prefix.is_empty() {
                    name.to_owned()
                } else {
                    format!("{prefix}::{name}")
                };
                result.insert(text(alias, code).to_owned(), path);
            }
        }
        "use_wildcard" => {
            let name = text(node, code).strip_suffix("::*").unwrap_or(prefix);
            let path = if prefix.is_empty() || name == prefix {
                name.to_owned()
            } else {
                format!("{prefix}::{name}")
            };
            result.insert(format!("*{}", result.len()), path);
        }
        "identifier" | "scoped_identifier" | "self" => {
            let name = text(node, code);
            let path = if prefix.is_empty() {
                name.to_owned()
            } else if name == "self" {
                prefix.to_owned()
            } else {
                format!("{prefix}::{name}")
            };
            result.insert(
                path.rsplit("::").next().unwrap_or_default().to_owned(),
                path,
            );
        }
        _ => {}
    }
}

fn compact_tokens(node: Node<'_>, code: &str) -> String {
    if node.kind().ends_with("comment") {
        return String::new();
    }
    let children = tokens(node);
    if children.is_empty() {
        return text(node, code).to_owned();
    }
    children
        .into_iter()
        .map(|n| compact_tokens(n, code))
        .collect()
}

const ACCOUNT_MACRO: &str = r#"
macro_rules! account_method {
    ($marker:ident, $name:literal, $params:ty, $result:ty) => {
        pub struct $marker;
        impl Method for $marker {
            const NAME: &'static str = $name;
            const ATTRS: Attrs = Attrs::SHARED;
            type Params = $params;
            type Result = $result;
        }
    };
}
"#;

impl Project {
    pub fn read(root: &Path) -> Result<Self, String> {
        let path = root.join("backend/server/schema/protocol.schema.json");
        let schema: Value = serde_json::from_str(
            &std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?,
        )
        .map_err(|e| e.to_string())?;
        let mut project = Self {
            sources: Vec::new(),
            markers: BTreeMap::new(),
            inventory: BTreeMap::new(),
            schema,
            loaded: BTreeSet::new(),
        };
        for kind in ["methods", "topics", "clientRequests"] {
            let table = project.schema[kind]
                .as_object()
                .ok_or_else(|| format!("schema missing {kind}"))?;
            if table.is_empty() {
                return Err(format!("empty {kind} inventory"));
            }
            project.inventory.insert(
                kind.into(),
                table
                    .iter()
                    .filter(|(_, v)| kind == "clientRequests" || v["attrs"]["webview"] == true)
                    .map(|(name, _)| name.clone())
                    .collect(),
            );
        }
        project.load(
            root,
            &root.join("backend/crates/core/protocol/src/lib.rs"),
            "minicode_protocol",
        )?;
        for app in ["minicode", "minibot"] {
            for entry in ["lib.rs", "main.rs"] {
                let path = root.join(format!("desktop/apps/{app}/src/{entry}"));
                if path.exists() {
                    project.load(root, &path, &format!("{app}_native"))?;
                }
            }
        }
        for directory in ["apps", "crates"] {
            let path = root.join("desktop").join(directory);
            let entries =
                std::fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let mut packages = entries
                .map(|e| e.map(|e| e.path()).map_err(|e| e.to_string()))
                .collect::<Result<Vec<_>, _>>()?;
            packages.sort();
            for package in packages {
                if package.file_name().is_some_and(|n| n == "capabilities") {
                    continue;
                }
                let manifest = package.join("Cargo.toml");
                if !manifest.exists() {
                    continue;
                }
                let manifest = std::fs::read_to_string(&manifest).map_err(|e| e.to_string())?;
                let name = manifest
                    .lines()
                    .find_map(|line| {
                        line.trim()
                            .strip_prefix("name = \"")
                            .and_then(|s| s.strip_suffix('"'))
                    })
                    .ok_or_else(|| format!("{}: missing package name", package.display()))?;
                for entry in ["lib.rs", "main.rs"] {
                    let path = package.join("src").join(entry);
                    if path.exists() {
                        project.load(root, &path, &name.replace('-', "_"))?;
                    }
                }
            }
        }
        for app in ["minicode", "minibot"] {
            let main = root.join(format!("desktop/apps/{app}/src/main.rs"));
            if !project.loaded.contains(&main) {
                return Err(format!("missing app root {}", main.display()));
            }
        }
        for index in 0..project.sources.len() {
            if !project.sources[index]
                .module
                .starts_with("minicode_protocol")
            {
                continue;
            }
            let ranges =
                production_children(project.sources[index].scope(), &project.sources[index].code)
                    .into_iter()
                    .map(|n| n.byte_range())
                    .collect::<Vec<_>>();
            for range in ranges {
                project.declaration(index, range.start, range.end)?;
            }
        }
        for (kind, names) in &project.inventory {
            for name in names {
                if !project
                    .markers
                    .values()
                    .any(|m| m.kind == *kind && m.name == *name)
                {
                    return Err(format!("{kind}: {name}: no protocol marker mapping"));
                }
            }
        }
        Ok(project)
    }

    fn load(&mut self, root: &Path, path: &Path, module: &str) -> Result<(), String> {
        if path.components().any(|c| {
            ["tests", "benches", "examples", "vendor"]
                .iter()
                .any(|name| c.as_os_str() == *name)
        }) {
            return Ok(());
        }
        if !self.loaded.insert(path.to_path_buf()) {
            return Ok(());
        }
        let code = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let tree = parse(&code, path)?;
        let end = code.len();
        let index = self.sources.len();
        self.sources.push(Source {
            path: path.strip_prefix(root).unwrap_or(path).to_path_buf(),
            module: module.into(),
            code,
            tree,
            start: 0,
            end,
            imports: Imports::new(),
        });
        self.modules(root, path, index)
    }

    fn modules(&mut self, root: &Path, path: &Path, index: usize) -> Result<(), String> {
        let source = &self.sources[index];
        let items = production_children(source.scope(), &source.code);
        let mut imports = Imports::new();
        for node in &items {
            if node.kind() == "use_declaration" {
                use_paths(*node, &source.code, "", &mut imports);
            }
        }
        let imports = imports
            .into_iter()
            .map(|(key, value)| (key, source.resolve(&value, &Imports::new())))
            .collect();
        let ranges = items
            .into_iter()
            .filter(|n| n.kind() == "mod_item")
            .map(|n| n.byte_range())
            .collect::<Vec<_>>();
        self.sources[index].imports = imports;
        for range in ranges {
            let source = &self.sources[index];
            let node = source
                .tree
                .root_node()
                .named_descendant_for_byte_range(range.start, range.end)
                .ok_or("missing module")?;
            let name = source.text(field(node, "name")?).to_owned();
            let module = format!("{}::{name}", source.module);
            if let Some(body) = node.child_by_field_name("body") {
                let nested = Source {
                    path: source.path.clone(),
                    module,
                    code: source.code.clone(),
                    tree: source.tree.clone(),
                    start: body.start_byte(),
                    end: body.end_byte(),
                    imports: Imports::new(),
                };
                let next = self.sources.len();
                self.sources.push(nested);
                self.modules(root, path, next)?;
            } else {
                let mut attr = node.prev_named_sibling();
                let mut explicit = None;
                while let Some(attribute) = attr.filter(|a| a.kind() == "attribute_item") {
                    let value = source.text(attribute);
                    if let Some(value) = value
                        .strip_prefix("#[path = \"")
                        .and_then(|v| v.strip_suffix("\"]"))
                    {
                        explicit = Some(value.to_owned());
                    }
                    attr = attribute.prev_named_sibling();
                }
                let parent = path.parent().ok_or("module has no parent")?;
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or("non-UTF8 module")?;
                let base = if ["lib", "main", "mod"].contains(&stem) {
                    parent.to_path_buf()
                } else {
                    parent.join(stem)
                };
                let direct = base.join(format!("{name}.rs"));
                let next = if let Some(explicit) = explicit {
                    parent.join(explicit)
                } else if direct.exists() {
                    direct
                } else {
                    base.join(name).join("mod.rs")
                };
                self.load(root, &next, &module)?;
            }
        }
        Ok(())
    }

    fn add_marker(
        &mut self,
        marker_type: String,
        marker: Marker,
        attrs: Option<&str>,
    ) -> Result<(), String> {
        if self.markers.contains_key(&marker_type)
            || self
                .markers
                .values()
                .any(|m| m.kind == marker.kind && m.name == marker.name)
        {
            return Err(format!(
                "{}: duplicate protocol marker {marker_type} / {}",
                marker.source, marker.name
            ));
        }
        let schema = &self.schema[&marker.kind][&marker.name];
        if schema.is_null() {
            return Err(format!(
                "{}: {} missing from schema",
                marker.source, marker.name
            ));
        }
        if let Some(attrs) = attrs {
            let (webview, remote, command) = match attrs {
                "Attrs::SHARED" => (true, true, false),
                "Attrs::LOCAL" => (true, false, false),
                "Attrs::COMMAND" => (true, true, true),
                "Attrs::LOCAL_COMMAND" => (true, false, true),
                "Attrs::SOCKET_LOCAL" => (false, false, false),
                _ => return Err(format!("{}: unsupported attributes {attrs}", marker.source)),
            };
            if schema["attrs"] != json!({"webview": webview, "remote": remote, "command": command})
            {
                return Err(format!(
                    "{}: {} attributes disagree with schema",
                    marker.source, marker.name
                ));
            }
        }
        self.markers.insert(marker_type, marker);
        Ok(())
    }

    fn declaration(&mut self, index: usize, start: usize, end: usize) -> Result<(), String> {
        let source = &self.sources[index];
        let node = source
            .tree
            .root_node()
            .named_descendant_for_byte_range(start, end)
            .ok_or("missing protocol declaration")?;
        match node.kind() {
            "impl_item" => {
                let Some(trait_node) = node.child_by_field_name("trait") else {
                    return Ok(());
                };
                let kind = match source.text(trait_node) {
                    "Method" => "methods",
                    "Topic" => "topics",
                    "ClientRequestKind" => "clientRequests",
                    _ => return Ok(()),
                };
                let mut name = None;
                let mut attrs = None;
                for entry in production_children(field(node, "body")?, &source.code) {
                    if entry.kind() != "const_item" {
                        continue;
                    }
                    match source.text(field(entry, "name")?) {
                        "NAME" => name = Some(string_literal(field(entry, "value")?, source)?),
                        "ATTRS" => {
                            attrs = Some(compact_tokens(field(entry, "value")?, &source.code))
                        }
                        _ => {}
                    }
                }
                let name = name
                    .ok_or_else(|| format!("{}: missing capability NAME", source.locator(node)))?;
                if kind != "clientRequests" && attrs.is_none() {
                    return Err(format!("{}: missing ATTRS", source.locator(node)));
                }
                let marker_type =
                    source.resolve(source.text(field(node, "type")?), &Imports::new());
                let marker = Marker {
                    kind: kind.into(),
                    name,
                    source: source.locator(node),
                };
                self.add_marker(marker_type, marker, attrs.as_deref())?;
            }
            "macro_definition" => {
                let name = source.text(field(node, "name")?);
                let compact = compact_tokens(node, &source.code);
                let known = match name {
                    "account_method" => {
                        let expected = parse(ACCOUNT_MACRO, Path::new("account_method contract"))?;
                        compact == compact_tokens(expected.root_node(), ACCOUNT_MACRO)
                    }
                    "settings" => {
                        compact.contains("pubenumSettingKey")
                            && compact.contains("pubenumSettingChange")
                            && compact.contains("pubstructSettings")
                    }
                    "open_id" => compact.contains("pubstruct$name(InlineId)"),
                    _ => false,
                };
                if !known
                    || (name != "account_method"
                        && ["Method", "Topic", "ClientRequestKind"]
                            .iter()
                            .any(|trait_name| compact.contains(trait_name)))
                {
                    return Err(format!(
                        "{}: unsupported protocol macro definition {name}",
                        source.locator(node)
                    ));
                }
            }
            "macro_invocation" => {
                let name = source.text(field(node, "macro")?);
                if name == "account_method" {
                    self.account_macro(index, start, end)?;
                } else if !["settings", "open_id"].contains(&name) {
                    return Err(format!(
                        "{}: unsupported protocol macro {name}",
                        source.locator(node)
                    ));
                }
            }
            "expression_statement" => {
                if let Some(child) = children(node)
                    .first()
                    .filter(|n| n.kind() == "macro_invocation")
                {
                    self.declaration(index, child.start_byte(), child.end_byte())?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn account_macro(&mut self, index: usize, start: usize, end: usize) -> Result<(), String> {
        let source = &self.sources[index];
        let node = source
            .tree
            .root_node()
            .named_descendant_for_byte_range(start, end)
            .ok_or("missing account macro")?;
        let token_tree = children(node)
            .into_iter()
            .find(|n| n.kind() == "token_tree")
            .ok_or("missing macro arguments")?;
        let parts = split_arguments(token_tree, &source.code);
        if parts.len() != 4 {
            return Err(format!(
                "{}: unsupported account_method! shape (expected marker, literal, Params, Result)",
                source.locator(node)
            ));
        }
        let expanded = format!(
            "struct {}; const NAME: &str = {}; type Params = {}; type Result = {};",
            parts[0], parts[1], parts[2], parts[3]
        );
        let parsed = parse(&expanded, &source.path).map_err(|e| {
            format!(
                "{}: unsupported account_method! shape: {e}",
                source.locator(node)
            )
        })?;
        let declarations = children(parsed.root_node());
        if declarations.len() != 4
            || declarations[0].kind() != "struct_item"
            || declarations[0].child_by_field_name("body").is_some()
            || declarations[1].kind() != "const_item"
        {
            return Err(format!(
                "{}: unsupported account_method! shape",
                source.locator(node)
            ));
        }
        let literal = field(declarations[1], "value")?;
        let name: String = if literal.kind() == "string_literal" {
            serde_json::from_str(text(literal, &expanded))
                .map_err(|e| format!("{}: {e}", source.locator(node)))?
        } else {
            return Err(format!(
                "{}: account_method! name must be a string literal",
                source.locator(node)
            ));
        };
        let marker_type = source.resolve(
            text(field(declarations[0], "name")?, &expanded),
            &Imports::new(),
        );
        let marker = Marker {
            kind: "methods".into(),
            name,
            source: source.locator(node),
        };
        self.add_marker(marker_type, marker, Some("Attrs::SHARED"))
    }

    fn resolve_marker(
        &self,
        path: String,
        seen: &mut BTreeSet<String>,
        found: &mut BTreeSet<String>,
    ) {
        let path = path.replace(
            "minicode_connection::minicode_protocol::",
            "minicode_protocol::",
        );
        if !seen.insert(path.clone()) {
            return;
        }
        if self.markers.contains_key(&path) {
            found.insert(path);
            return;
        }
        let mut prefix = path.as_str();
        while let Some((module, _)) = prefix.rsplit_once("::") {
            let suffix = &path[module.len() + 2..];
            let mut matched = false;
            for source in self.sources.iter().filter(|s| s.module == module) {
                matched = true;
                let (head, tail) = suffix.split_once("::").unwrap_or((suffix, ""));
                if let Some(import) = source.imports.get(head) {
                    let next = if tail.is_empty() {
                        import.clone()
                    } else {
                        format!("{import}::{tail}")
                    };
                    self.resolve_marker(next, seen, found);
                }
                for (_, import) in source
                    .imports
                    .iter()
                    .filter(|(key, _)| key.starts_with('*'))
                {
                    self.resolve_marker(format!("{import}::{suffix}"), seen, found);
                }
            }
            if matched {
                break;
            }
            prefix = module;
        }
    }

    pub fn callers(&self) -> Result<BTreeMap<String, Vec<Witness>>, String> {
        let mut result = BTreeMap::from([
            ("methods".into(), Vec::new()),
            ("topics".into(), Vec::new()),
            ("clientRequests".into(), Vec::new()),
        ]);
        for source in self
            .sources
            .iter()
            .filter(|s| s.path.starts_with("desktop"))
        {
            self.calls(
                source,
                source.scope(),
                &format!("{}::<module>", source.module),
                &Imports::new(),
                &mut result,
            )?;
        }
        for witnesses in result.values_mut() {
            witnesses.sort_by(|a: &Witness, b| {
                (&a.name, &a.source, &a.function).cmp(&(&b.name, &b.source, &b.function))
            });
            witnesses.dedup_by(|a, b| {
                a.name == b.name && a.source == b.source && a.function == b.function
            });
        }
        Ok(result)
    }

    fn calls(
        &self,
        source: &Source,
        node: Node<'_>,
        function: &str,
        local: &Imports,
        result: &mut BTreeMap<String, Vec<Witness>>,
    ) -> Result<(), String> {
        if node.kind() == "mod_item" {
            return Ok(());
        }
        let function = if node.kind() == "function_item" {
            Cow::Owned(format!(
                "{}::{}",
                source.module,
                source.text(field(node, "name")?)
            ))
        } else {
            Cow::Borrowed(function)
        };
        let mut local = Cow::Borrowed(local);
        let body = production_children(node, &source.code);
        for child in &body {
            if child.kind() == "use_declaration" {
                let mut imports = Imports::new();
                use_paths(*child, &source.code, "", &mut imports);
                for (key, path) in imports {
                    let resolved = source.resolve(&path, &local);
                    local.to_mut().insert(key, resolved);
                }
            }
        }
        if node.kind() == "call_expression" {
            let mut pending = vec![field(node, "function")?];
            while let Some(callee) = pending.pop() {
                if callee.kind() == "call_expression" {
                    continue;
                }
                if callee.kind() == "type_arguments" {
                    for argument in children(callee) {
                        if ![
                            "type_identifier",
                            "scoped_type_identifier",
                            "identifier",
                            "scoped_identifier",
                        ]
                        .contains(&argument.kind())
                        {
                            continue;
                        }
                        let mut found = BTreeSet::new();
                        self.resolve_marker(
                            source.resolve(source.text(argument), &local),
                            &mut BTreeSet::new(),
                            &mut found,
                        );
                        for (_, import) in local.iter().filter(|(key, _)| key.starts_with('*')) {
                            self.resolve_marker(
                                format!("{import}::{}", source.text(argument)),
                                &mut BTreeSet::new(),
                                &mut found,
                            );
                        }
                        if found.len() > 1 {
                            return Err(format!(
                                "{}: ambiguous protocol marker {}",
                                source.locator(argument),
                                source.text(argument)
                            ));
                        }
                        for marker_type in found {
                            let marker = &self.markers[&marker_type];
                            result
                                .get_mut(&marker.kind)
                                .expect("known capability kind")
                                .push(Witness {
                                    name: marker.name.clone(),
                                    source: source.locator(node),
                                    function: function.to_string(),
                                    marker: marker_type,
                                });
                        }
                    }
                } else {
                    pending.extend(children(callee));
                }
            }
        }
        if node.kind() != "macro_invocation" && node.kind() != "macro_definition" {
            for child in body {
                self.calls(source, child, &function, &local, result)?;
            }
        }
        Ok(())
    }
}

fn string_literal(node: Node<'_>, source: &Source) -> Result<String, String> {
    if node.kind() != "string_literal" {
        return Err(format!(
            "{}: expected a string literal",
            source.locator(node)
        ));
    }
    serde_json::from_str(source.text(node)).map_err(|e| format!("{}: {e}", source.locator(node)))
}

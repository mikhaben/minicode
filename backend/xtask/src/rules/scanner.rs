use super::*;

#[derive(Default)]
pub(super) struct Found {
    pub(super) references: Vec<Reference>,
    pub(super) target_os: Vec<usize>,
    pub(super) unsafe_allows: Vec<usize>,
    pub(super) schemas: Vec<SchemaInclude>,
    pub(super) local_paths: Vec<(usize, Vec<String>)>,
    pub(super) aliases: Vec<(String, ModulePath)>,
    pub(super) id_literals: Vec<(usize, String)>,
}

pub(super) struct Reference {
    pub(super) line: usize,
    pub(super) from: ModulePath,
    pub(super) to: ModulePath,
}

pub(super) struct SchemaInclude {
    pub(super) line: usize,
    pub(super) include: String,
}

pub(super) struct Scanner<'c> {
    pub(super) module: ModulePath,
    pub(super) crates: &'c BTreeSet<String>,
    pub(super) found: Found,
}

impl Scanner<'_> {
    fn reference(&mut self, span: Span, raw: &[String]) {
        if let Some(to) = resolve(&self.module, self.crates, raw)
            && to.len() > 1
        {
            self.found.references.push(Reference {
                line: line(span),
                from: self.module.clone(),
                to,
            });
        }
    }

    fn target_os(&mut self, span: Span) {
        self.found.target_os.push(line(span));
    }

    fn use_tree(&mut self, prefix: &mut Vec<String>, tree: &UseTree) {
        match tree {
            UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.use_tree(prefix, &path.tree);
                prefix.pop();
            }
            UseTree::Name(name) => {
                let alias = if name.ident == "self" {
                    prefix.last().cloned()
                } else {
                    Some(name.ident.to_string())
                };
                self.use_leaf(prefix, &name.ident, alias);
            }
            UseTree::Rename(rename) => {
                self.use_leaf(prefix, &rename.ident, Some(rename.rename.to_string()));
            }
            UseTree::Glob(glob) => self.reference(glob.span(), prefix),
            UseTree::Group(group) => {
                for tree in &group.items {
                    self.use_tree(prefix, tree);
                }
            }
        }
    }

    fn use_leaf(&mut self, prefix: &mut Vec<String>, ident: &syn::Ident, alias: Option<String>) {
        let pushed = ident != "self";
        if pushed {
            prefix.push(ident.to_string());
        }
        self.reference(ident.span(), prefix);
        if let (Some(alias), Some(target)) = (alias, resolve(&self.module, self.crates, prefix)) {
            self.found.aliases.push((alias, target));
        }
        if pushed {
            prefix.pop();
        }
    }

    fn id_literal(&mut self, call: &ExprCall) {
        let Expr::Path(func) = &*call.func else {
            return;
        };
        let segments: Vec<String> = func
            .path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();
        let [.., ty, method] = segments.as_slice() else {
            return;
        };
        let literal = matches!(
            call.args.first(),
            Some(Expr::Lit(ExprLit {
                lit: Lit::Str(_),
                ..
            }))
        );
        if literal
            && ID_TYPES.contains(&ty.as_str())
            && matches!(method.as_str(), "new" | "from_str")
        {
            self.found
                .id_literals
                .push((line(func.path.span()), ty.clone()));
        }
    }

    fn parsed_literal(&mut self, call: &ExprMethodCall) {
        let literal = matches!(
            &*call.receiver,
            Expr::Lit(ExprLit {
                lit: Lit::Str(_),
                ..
            })
        );
        let ty = call.turbofish.as_ref().and_then(|turbofish| {
            turbofish.args.iter().find_map(|arg| match arg {
                GenericArgument::Type(ty) if is_id_type(ty) => Some(ty),
                _ => None,
            })
        });
        if literal && call.method == "parse" && ty.is_some() {
            let name = match ty {
                Some(Type::Path(path)) => path
                    .path
                    .segments
                    .last()
                    .map(|segment| segment.ident.to_string())
                    .unwrap_or_default(),
                _ => String::new(),
            };
            self.found
                .id_literals
                .push((line(call.method.span()), name));
        }
    }

    fn attribute(&mut self, meta: &Meta, span: Span) {
        let Meta::List(list) = meta else {
            return;
        };
        let path = &list.path;
        let cfg = path.is_ident("cfg") || path.is_ident("cfg_attr");
        if cfg && contains_ident(list.tokens.clone(), "target_os") {
            self.target_os(span);
        }
        let weakens = path
            .get_ident()
            .is_some_and(|ident| WEAKENING_LEVELS.contains(&ident.to_string().as_str()));
        if (weakens && contains_ident(list.tokens.clone(), "unsafe_code"))
            || (path.is_ident("cfg_attr") && allows_unsafe(list.tokens.clone()))
        {
            self.found.unsafe_allows.push(line(span));
        }
    }

    fn tokens(&mut self, tokens: TokenStream) {
        let tokens: Vec<TokenTree> = tokens.into_iter().collect();
        let punct = |at: usize, ch: char| matches!(tokens.get(at), Some(TokenTree::Punct(p)) if p.as_char() == ch);
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i] {
                TokenTree::Punct(pound) if pound.as_char() == '#' => {
                    let at = i + 1 + usize::from(punct(i + 1, '!'));
                    if let Some(TokenTree::Group(group)) = tokens.get(at)
                        && group.delimiter() == Delimiter::Bracket
                        && let Ok(meta) = syn::parse2::<Meta>(group.stream())
                    {
                        self.attribute(&meta, pound.span());
                        i = at + 1;
                        continue;
                    }
                }
                TokenTree::Ident(ident) if ident == "cfg" && punct(i + 1, '!') => {
                    if let Some(TokenTree::Group(group)) = tokens.get(i + 2)
                        && contains_ident(group.stream(), "target_os")
                    {
                        self.target_os(ident.span());
                    }
                }
                TokenTree::Ident(ident)
                    if ident == "crate"
                        || ident == "super"
                        || self.crates.contains(&ident.to_string()) =>
                {
                    let mut raw = vec![ident.to_string()];
                    let mut at = i + 1;
                    while punct(at, ':')
                        && punct(at + 1, ':')
                        && let Some(TokenTree::Ident(next)) = tokens.get(at + 2)
                    {
                        raw.push(next.to_string());
                        at += 3;
                    }
                    if raw.len() > 1 {
                        self.reference(ident.span(), &raw);
                    }
                    i = at;
                    continue;
                }
                TokenTree::Group(group) => self.tokens(group.stream()),
                _ => {}
            }
            i += 1;
        }
    }
}

impl<'ast> Visit<'ast> for Scanner<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        if !is_test_only(item_attrs(item)) {
            visit::visit_item(self, item);
        }
    }

    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        if !is_test_only(impl_item_attrs(item)) {
            visit::visit_impl_item(self, item);
        }
    }

    fn visit_trait_item(&mut self, item: &'ast TraitItem) {
        if !is_test_only(trait_item_attrs(item)) {
            visit::visit_trait_item(self, item);
        }
    }

    fn visit_item_mod(&mut self, item: &'ast ItemMod) {
        for attr in &item.attrs {
            self.visit_attribute(attr);
        }
        if let Some((_, items)) = &item.content {
            self.module.push(item.ident.to_string());
            for item in items {
                self.visit_item(item);
            }
            self.module.pop();
        }
    }

    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        for attr in &item.attrs {
            self.visit_attribute(attr);
        }
        if item.leading_colon.is_none() {
            self.use_tree(&mut Vec::new(), &item.tree);
        }
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        if path.leading_colon.is_none() {
            let raw: Vec<String> = path
                .segments
                .iter()
                .map(|segment| segment.ident.to_string())
                .collect();
            self.reference(path.span(), &raw);
            let local = !matches!(raw.first().map(String::as_str), Some("crate" | "super"));
            if local && raw.len() >= 2 {
                self.found.local_paths.push((line(path.span()), raw));
            }
        }
        visit::visit_path(self, path);
    }

    fn visit_expr_call(&mut self, call: &'ast ExprCall) {
        self.id_literal(call);
        visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast ExprMethodCall) {
        self.parsed_literal(call);
        visit::visit_expr_method_call(self, call);
    }

    fn visit_visibility(&mut self, _: &'ast Visibility) {}

    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        self.attribute(&attr.meta, attr.span());
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        self.visit_path(&mac.path);
        if mac.path.is_ident("include_str")
            && let Ok(include) = mac.parse_body::<LitStr>()
            && include.value().ends_with(".sql")
        {
            self.found.schemas.push(SchemaInclude {
                line: line(mac.path.span()),
                include: include.value(),
            });
        }
        if mac.path.is_ident("cfg") && contains_ident(mac.tokens.clone(), "target_os") {
            self.target_os(mac.path.span());
        }
        match mac.parse_body_with(Punctuated::<Expr, syn::Token![,]>::parse_terminated) {
            Ok(exprs) => {
                for expr in &exprs {
                    self.visit_expr(expr);
                }
            }
            Err(_) => self.tokens(mac.tokens.clone()),
        }
    }
}

fn resolve(module: &[String], crates: &BTreeSet<String>, raw: &[String]) -> Option<ModulePath> {
    match raw.first().map(String::as_str) {
        Some("crate") => Some(module[..1].iter().chain(&raw[1..]).cloned().collect()),
        Some("super") => {
            let ups = raw.iter().take_while(|segment| *segment == "super").count();
            let kept = module.len().checked_sub(ups).filter(|kept| *kept >= 1)?;
            Some(module[..kept].iter().chain(&raw[ups..]).cloned().collect())
        }
        Some(first) if crates.contains(first) => Some(raw.to_vec()),
        _ => None,
    }
}

pub(super) fn line(span: Span) -> usize {
    span.start().line
}

fn contains_ident(tokens: TokenStream, name: &str) -> bool {
    tokens.into_iter().any(|token| match token {
        TokenTree::Ident(ident) => ident == name,
        TokenTree::Group(group) => contains_ident(group.stream(), name),
        TokenTree::Punct(_) | TokenTree::Literal(_) => false,
    })
}

fn allows_unsafe(tokens: TokenStream) -> bool {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    tokens.iter().enumerate().any(|(i, token)| match token {
        TokenTree::Ident(ident) if WEAKENING_LEVELS.contains(&ident.to_string().as_str()) => {
            matches!(tokens.get(i + 1), Some(TokenTree::Group(group)) if contains_ident(group.stream(), "unsafe_code"))
        }
        TokenTree::Group(group) => allows_unsafe(group.stream()),
        _ => false,
    })
}

pub(super) fn is_test_only(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        let path = attr.path();
        path.segments
            .last()
            .is_some_and(|segment| segment.ident == "test")
            || (path.is_ident("cfg")
                && attr
                    .meta
                    .require_list()
                    .is_ok_and(|list| list.tokens.to_string() == "test"))
    })
}

fn item_attrs(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(i) => &i.attrs,
        Item::Enum(i) => &i.attrs,
        Item::ExternCrate(i) => &i.attrs,
        Item::Fn(i) => &i.attrs,
        Item::ForeignMod(i) => &i.attrs,
        Item::Impl(i) => &i.attrs,
        Item::Macro(i) => &i.attrs,
        Item::Mod(i) => &i.attrs,
        Item::Static(i) => &i.attrs,
        Item::Struct(i) => &i.attrs,
        Item::Trait(i) => &i.attrs,
        Item::TraitAlias(i) => &i.attrs,
        Item::Type(i) => &i.attrs,
        Item::Union(i) => &i.attrs,
        Item::Use(i) => &i.attrs,
        _ => &[],
    }
}

fn impl_item_attrs(item: &ImplItem) -> &[Attribute] {
    match item {
        ImplItem::Const(i) => &i.attrs,
        ImplItem::Fn(i) => &i.attrs,
        ImplItem::Type(i) => &i.attrs,
        ImplItem::Macro(i) => &i.attrs,
        _ => &[],
    }
}

fn trait_item_attrs(item: &TraitItem) -> &[Attribute] {
    match item {
        TraitItem::Const(i) => &i.attrs,
        TraitItem::Fn(i) => &i.attrs,
        TraitItem::Type(i) => &i.attrs,
        TraitItem::Macro(i) => &i.attrs,
        _ => &[],
    }
}

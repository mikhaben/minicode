use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use cargo_metadata::{DependencyKind, MetadataCommand, Package, TargetKind};
use proc_macro2::{Delimiter, Span, TokenStream, TokenTree};
use serde::Deserialize;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{
    Attribute, Expr, ExprCall, ExprLit, ExprMethodCall, GenericArgument, ImplItem, Item, ItemMod,
    ItemUse, Lit, LitStr, Macro, Meta, TraitItem, Type, UseTree, Visibility,
};

mod prerelease;
mod scanner;

use self::scanner::{Found, Scanner, SchemaInclude, is_test_only, line};

const SKIPPED: &[&str] = &["target", "xtask/tests/fixtures"];

const WEAKENING_LEVELS: &[&str] = &["allow", "expect", "warn"];

const ID_TYPES: &[&str] = &["HarnessId", "ForgeId"];

const PROVIDER_FOLDERS: &[&str] = &["crates/core/integrations/src", "crates/features/forges/src"];

const ID_EXEMPT: &[&str] = &[
    "server/src/daemon/compose.rs",
    "crates/core/testkit/",
    "crates/core/protocol/src/accounts.rs",
    "crates/features/accounts/src/lib.rs",
];

pub fn check_architecture(args: &[String], workspace_root: &Path) -> Result<bool> {
    let mut root = None;
    let mut config_path = None;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let slot = match flag.as_str() {
            "--root" => &mut root,
            "--config" => &mut config_path,
            other => bail!("check-architecture: unknown argument {other:?}"),
        };
        let value = args
            .next()
            .with_context(|| format!("check-architecture: {flag} needs a value"))?;
        *slot = Some(PathBuf::from(value));
    }

    let root = root.unwrap_or_else(|| workspace_root.to_path_buf());
    let config_path = config_path.unwrap_or_else(|| root.join("architecture.toml"));
    let text = fs::read_to_string(&config_path)
        .with_context(|| format!("reading {}", config_path.display()))?;
    let config =
        Config::parse(&text).with_context(|| format!("parsing {}", config_path.display()))?;

    let outcome = check(&root, &config)?;
    if outcome.violations.is_empty() {
        println!(
            "architecture: ok ({} files, {} edges)",
            outcome.files, outcome.edges
        );
        return Ok(true);
    }
    for violation in &outcome.violations {
        println!("{violation}");
    }
    Ok(false)
}

type ModulePath = Vec<String>;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct ConfigFile {
    layers: BTreeMap<String, Vec<String>>,
    layer_rules: LayerRulesFile,
    #[serde(default)]
    schema_files: BTreeMap<String, Vec<String>>,
    rules: RulesFile,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct LayerRulesFile {
    order: Vec<String>,
    #[serde(default)]
    within: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    within_dev: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    test_support: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    outside: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RulesFile {
    target_os_cfg_only_in: Vec<String>,
    unsafe_allowed_in: Vec<String>,
    isolated_units_in: Vec<String>,
}

pub struct Config {
    layers: Vec<(String, Vec<String>)>,
    within: BTreeMap<String, Vec<String>>,
    within_dev: BTreeMap<String, Vec<String>>,
    test_support: BTreeMap<String, Vec<String>>,
    outside: BTreeMap<String, Vec<String>>,
    schema_files: BTreeMap<String, Vec<String>>,
    target_os_in: Vec<String>,
    unsafe_in: Vec<String>,
    isolated: Vec<String>,
}

impl Config {
    pub fn parse(text: &str) -> Result<Config> {
        let mut file: ConfigFile = toml::from_str(text)?;
        let mut layers = Vec::new();
        for name in &file.layer_rules.order {
            let members = file
                .layers
                .remove(name)
                .with_context(|| format!("[layer-rules] order names {name:?}, not in [layers]"))?;
            layers.push((name.clone(), members));
        }
        if let Some(name) = file.layers.keys().next() {
            bail!("[layers] {name:?} is missing from [layer-rules] order");
        }
        let config = Config {
            layers,
            within: file.layer_rules.within,
            within_dev: file.layer_rules.within_dev,
            test_support: file.layer_rules.test_support,
            outside: file.layer_rules.outside,
            schema_files: file.schema_files,
            target_os_in: file.rules.target_os_cfg_only_in,
            unsafe_in: file.rules.unsafe_allowed_in,
            isolated: file.rules.isolated_units_in,
        };
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        for pattern in self.target_os_in.iter().chain(&self.unsafe_in) {
            if pattern.strip_suffix("/**").unwrap_or(pattern).contains('*') {
                bail!("file pattern {pattern:?} is neither a file nor <folder>/**");
            }
        }
        Ok(())
    }

    fn layer_of(&self, member: &str) -> Option<(usize, &str)> {
        self.layers
            .iter()
            .enumerate()
            .find(|(_, (_, members))| members.iter().any(|m| m == member))
            .map(|(at, (name, _))| (at, name.as_str()))
    }
}

fn file_matches(patterns: &[String], file: &str) -> bool {
    patterns
        .iter()
        .any(|pattern| match pattern.strip_suffix("/**") {
            Some(dir) => file
                .strip_prefix(dir)
                .is_some_and(|rest| rest.starts_with('/')),
            None => file == pattern,
        })
}

fn layer_violations(config: &Config, packages: &[Package]) -> (Vec<String>, usize) {
    let mut violations = Vec::new();
    let mut edges = BTreeSet::new();
    let names: BTreeSet<String> = packages.iter().map(|p| p.name.to_string()).collect();
    for (layer, members) in &config.layers {
        for member in members {
            if !names.contains(member) {
                violations.push(format!(
                    "[layers] {layer} lists {member}, not a workspace member"
                ));
            }
        }
    }
    for package in packages {
        let from = package.name.to_string();
        let from_layer = config.layer_of(&from);
        let outside = config.outside.get(&from);
        if from_layer.is_none() && outside.is_none() {
            violations.push(format!(
                "{from} is in no layer and not listed in [layer-rules.outside]"
            ));
            continue;
        }
        for dependency in &package.dependencies {
            let to = dependency.name.clone();
            if !names.contains(&to) || dependency.kind == DependencyKind::Build {
                continue;
            }
            edges.insert((from.clone(), to.clone()));
            let dev = dependency.kind == DependencyKind::Development;
            if let Some(allowed) = outside {
                if !allowed.contains(&to) {
                    violations.push(format!("{from} -> {to} not allowed"));
                }
                continue;
            }
            if let Some(allowed) = config.test_support.get(&to) {
                if !dev && !allowed.contains(&from) {
                    violations.push(format!("{from} -> {to} must be a dev-dependency"));
                }
                if dev || !allowed.contains(&from) {
                    continue;
                }
            }
            let Some((from_at, from_name)) = from_layer else {
                continue;
            };
            let Some((to_at, to_name)) = config.layer_of(&to) else {
                violations.push(format!(
                    "{from} ({from_name}) -> {to} not allowed: {to} is outside the layers"
                ));
                continue;
            };
            if to_at > from_at {
                violations.push(format!(
                    "{from} ({from_name}) -> {to} ({to_name}) goes up a layer"
                ));
            } else if to_at == from_at
                && !config
                    .within
                    .get(&from)
                    .is_some_and(|allowed| allowed.contains(&to))
                && !(dev
                    && config
                        .within_dev
                        .get(&from)
                        .is_some_and(|allowed| allowed.contains(&to)))
            {
                violations.push(format!("{from} -> {to} not allowed inside {from_name}"));
            }
        }
    }
    (violations, edges.len())
}

fn resolve_include(dir: &[String], include: &str) -> Vec<String> {
    let mut path = dir.to_vec();
    for part in include.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                path.pop();
            }
            _ => path.push(part.to_owned()),
        }
    }
    path
}

struct MemberDir {
    dir: String,
    name: String,
}

struct Schemas<'c> {
    members: &'c [MemberDir],
    files: &'c BTreeMap<String, Vec<String>>,
}

impl Schemas<'_> {
    fn locate<'p>(&self, file: &'p [String]) -> Option<(&MemberDir, &'p [String])> {
        let joined = file.join("/");
        let member = self
            .members
            .iter()
            .find(|member| joined.starts_with(&format!("{}/src/", member.dir)))?;
        let depth = member.dir.split('/').count() + 1;
        Some((member, &file[depth..]))
    }

    fn placed(&self, file: &[String]) -> Option<&MemberDir> {
        let (member, below) = self.locate(file)?;
        self.files
            .get(&member.name)?
            .iter()
            .any(|allowed| *allowed == below.join("/"))
            .then_some(member)
    }

    fn check(&self, file: &[String], decl: &SchemaInclude) -> Option<String> {
        let declaring = self.locate(file).map(|(member, _)| member.name.as_str());
        let included = resolve_include(&file[..file.len() - 1], &decl.include);
        match self.placed(&included) {
            Some(member) if Some(member.name.as_str()) == declaring => None,
            _ => Some(format!(
                "SQL include {}, outside its crate's schema files ([schema-files])",
                included.join("/")
            )),
        }
    }
}

pub struct Outcome {
    pub violations: Vec<String>,
    pub files: usize,
    pub edges: usize,
}

fn member_dir(root: &Path, package: &Package) -> String {
    let manifest = package.manifest_path.as_std_path();
    let dir = manifest.parent().unwrap_or(manifest);
    relative(root, dir)
}

struct Source {
    rel: String,
    package: String,
    module: Option<ModulePath>,
    ast: syn::File,
}

pub fn check(root: &Path, config: &Config) -> Result<Outcome> {
    let root = root
        .canonicalize()
        .with_context(|| format!("resolving {}", root.display()))?;
    let root = root.as_path();
    let metadata = MetadataCommand::new()
        .manifest_path(root.join("Cargo.toml"))
        .no_deps()
        .other_options(vec!["--offline".to_owned(), "--locked".to_owned()])
        .exec()
        .context("cargo metadata --no-deps --offline --locked")?;
    let (mut violations, edges) = layer_violations(config, &metadata.packages);
    let mut violations: BTreeSet<(String, usize, String)> = violations
        .drain(..)
        .map(|rule| (String::new(), 0, rule))
        .collect();

    let members: Vec<MemberDir> = metadata
        .packages
        .iter()
        .map(|package| MemberDir {
            dir: member_dir(root, package),
            name: package.name.to_string(),
        })
        .collect();
    let crate_idents: BTreeSet<String> = members
        .iter()
        .map(|member| member.name.replace('-', "_"))
        .collect();
    let test_free: BTreeSet<String> = metadata
        .packages
        .iter()
        .filter(|package| {
            package
                .targets
                .iter()
                .any(|target| target.kind.contains(&TargetKind::Lib) && !target.test)
        })
        .map(|package| package.name.to_string())
        .collect();

    let mut sources = Vec::new();
    for (package, member) in metadata.packages.iter().zip(&members) {
        if config.outside.contains_key(&member.name) {
            continue;
        }
        let src = root.join(&member.dir).join("src");
        let ident = package.name.replace('-', "_");
        for path in files(root, &src, "rs")? {
            let rel = relative(root, &path);
            let text =
                fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
            let ast = syn::parse_file(&text).with_context(|| format!("parsing {rel}"))?;
            let below = relative(&src, &path);
            let module = module_path(&below).map(|mut module| {
                module.insert(0, ident.clone());
                module
            });
            sources.push(Source {
                rel,
                package: member.name.clone(),
                module,
                ast,
            });
        }
    }
    let mut test_only = Vec::new();
    for source in &sources {
        if let Some(module) = &source.module {
            test_modules(module, &source.ast.items, &mut test_only);
        }
    }
    let id_constants = id_constants(&sources);
    let units = units(&sources, &config.isolated);
    let schemas = Schemas {
        members: &members,
        files: &config.schema_files,
    };

    let mut checked = 0;
    for source in &sources {
        let Source {
            rel,
            package,
            module,
            ast,
        } = source;
        if test_free.contains(package) {
            let mut tests = TestAttributes::default();
            tests.visit_file(ast);
            for line in tests.lines {
                let rule = format!("#[test] in {package}, whose [lib] has test = false");
                violations.insert((rel.clone(), line, rule));
            }
        }
        let in_test_module = module
            .as_ref()
            .is_some_and(|module| test_only.iter().any(|test| module.starts_with(test)));
        if in_test_module || is_test_only(&ast.attrs) {
            continue;
        }
        checked += 1;
        let mut scanner = Scanner {
            module: module.clone().unwrap_or_default(),
            crates: &crate_idents,
            found: Found::default(),
        };
        scanner.visit_file(ast);
        let found = scanner.found;

        if module.is_some() && config.isolated.contains(package) {
            for reference in &found.references {
                if let Some(rule) = units.crossing(&reference.from, &reference.to) {
                    violations.insert((rel.clone(), reference.line, rule));
                }
            }
        }
        if !file_matches(&config.target_os_in, rel) {
            for line in &found.target_os {
                let rule = format!("cfg(target_os) outside {}", config.target_os_in.join(", "));
                violations.insert((rel.clone(), *line, rule));
            }
        }
        if !file_matches(&config.unsafe_in, rel) {
            for line in &found.unsafe_allows {
                let rule = format!("allow(unsafe_code) outside {}", config.unsafe_in.join(", "));
                violations.insert((rel.clone(), *line, rule));
            }
        }
        let file: Vec<String> = rel.split('/').map(str::to_owned).collect();
        for decl in &found.schemas {
            if let Some(rule) = schemas.check(&file, decl) {
                violations.insert((rel.clone(), decl.line, rule));
            }
        }
        if !names_ids_freely(rel) {
            for (line, rule) in provider_ids(&found, &id_constants) {
                violations.insert((rel.clone(), line, rule));
            }
        }
    }

    for path in files(root, root, "sql")? {
        let rel = relative(root, &path);
        let file: Vec<String> = rel.split('/').map(str::to_owned).collect();
        if schemas.placed(&file).is_none() && !storage_snapshot(&rel) {
            let rule = ".sql outside its crate's schema files ([schema-files])".to_owned();
            violations.insert((rel, 1, rule));
        }
    }
    violations.extend(prerelease::violations(root)?);

    Ok(Outcome {
        violations: violations
            .into_iter()
            .map(|(file, line, rule)| {
                if file.is_empty() {
                    format!("architecture: {rule}")
                } else {
                    format!("architecture: {file}:{line} {rule}")
                }
            })
            .collect(),
        files: checked,
        edges,
    })
}

struct Units(BTreeMap<String, BTreeSet<String>>);

impl Units {
    fn crossing(&self, from: &[String], to: &[String]) -> Option<String> {
        let [krate, from_unit, ..] = from else {
            return None;
        };
        let [to_crate, to_unit, ..] = to else {
            return None;
        };
        let units = self.0.get(krate)?;
        (krate == to_crate && from_unit != to_unit && units.contains(to_unit))
            .then(|| format!("{krate}::{from_unit} -> {krate}::{to_unit} not allowed"))
    }
}

fn units(sources: &[Source], isolated: &[String]) -> Units {
    let mut found: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for source in sources {
        if let Some([krate, unit, ..]) = source.module.as_deref()
            && isolated.contains(&source.package)
        {
            found.entry(krate.clone()).or_default().insert(unit.clone());
        }
    }
    Units(found)
}

#[derive(Default)]
struct TestAttributes {
    lines: Vec<usize>,
}

impl<'ast> Visit<'ast> for TestAttributes {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        let path = attr.path();
        if matches!(attr.meta, Meta::Path(_) | Meta::List(_))
            && path.segments.last().is_some_and(|s| s.ident == "test")
        {
            self.lines.push(line(attr.span()));
        }
    }
}

fn id_constants(sources: &[Source]) -> BTreeSet<ModulePath> {
    let mut found = BTreeSet::new();
    for source in sources {
        let (Some(module), true) = (&source.module, in_provider_folder(&source.rel)) else {
            continue;
        };
        for item in &source.ast.items {
            if let Item::Const(constant) = item
                && is_id_type(&constant.ty)
            {
                let mut path = module.clone();
                path.push(constant.ident.to_string());
                found.insert(path);
            }
        }
    }
    found
}

fn in_provider_folder(rel: &str) -> bool {
    PROVIDER_FOLDERS.iter().any(|folder| {
        rel.strip_prefix(folder)
            .and_then(|rest| rest.strip_prefix('/'))
            .is_some_and(|rest| rest.contains('/'))
    })
}

fn names_ids_freely(rel: &str) -> bool {
    in_provider_folder(rel)
        || ID_EXEMPT
            .iter()
            .any(|exempt| match exempt.strip_suffix('/') {
                Some(folder) => rel.starts_with(exempt) || rel == folder,
                None => rel == *exempt,
            })
}

fn is_id_type(ty: &Type) -> bool {
    matches!(ty, Type::Path(path) if path
        .path
        .segments
        .last()
        .is_some_and(|segment| ID_TYPES.contains(&segment.ident.to_string().as_str())))
}

fn provider_ids(found: &Found, constants: &BTreeSet<ModulePath>) -> Vec<(usize, String)> {
    let mut named = Vec::new();
    for reference in &found.references {
        if constants.contains(&reference.to) {
            named.push((reference.line, reference.to.clone()));
        }
    }
    for (line, path) in &found.local_paths {
        let Some((alias, rest)) = path.split_first() else {
            continue;
        };
        for (name, target) in &found.aliases {
            if name == alias {
                let full: ModulePath = target.iter().chain(rest).cloned().collect();
                if constants.contains(&full) {
                    named.push((*line, full));
                }
            }
        }
    }
    let mut out: Vec<(usize, String)> = named
        .into_iter()
        .map(|(line, path)| {
            (
                line,
                format!("names provider id {} outside its provider", path.join("::")),
            )
        })
        .collect();
    out.extend(found.id_literals.iter().map(|(line, ty)| {
        (
            *line,
            format!("builds a {ty} from a string literal outside a provider"),
        )
    }));
    out
}

fn module_path(rel: &str) -> Option<ModulePath> {
    let mut parts: Vec<&str> = rel.split('/').collect();
    if parts.first() == Some(&"bin") {
        return None;
    }
    let stem = parts.pop()?.strip_suffix(".rs")?;
    let crate_root = parts.is_empty() && stem == "lib";
    if !crate_root && stem != "mod" {
        parts.push(stem);
    }
    Some(parts.into_iter().map(str::to_owned).collect())
}

fn test_modules(module: &[String], items: &[Item], found: &mut Vec<ModulePath>) {
    for item in items {
        let Item::Mod(declared) = item else {
            continue;
        };
        let mut path = module.to_vec();
        path.push(declared.ident.to_string());
        if is_test_only(&declared.attrs) {
            found.push(path);
        } else if let Some((_, inner)) = &declared.content {
            test_modules(&path, inner, found);
        }
    }
}

fn files(root: &Path, dir: &Path, extension: &str) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut entries: Vec<_> = fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .collect::<Result<_, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if hidden || SKIPPED.contains(&relative(root, &path).as_str()) {
                continue;
            }
            found.extend(files(root, &path, extension)?);
        } else if kind.is_file() && path.extension().is_some_and(|e| e == extension) {
            found.push(path);
        }
    }
    Ok(found)
}

fn relative(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn storage_snapshot(path: &str) -> bool {
    path.strip_prefix("server/tests/fixtures/storage/")
        .is_some_and(|relative| {
            let parts: Vec<_> = relative.split('/').collect();
            parts.len() >= 2
                && parts
                    .iter()
                    .all(|part| !part.is_empty() && *part != "." && *part != "..")
                && path.ends_with(".sql")
        })
}

#[cfg(test)]
mod storage_snapshot_tests {
    use super::storage_snapshot;

    #[test]
    fn sql_exception_is_only_for_storage_fixture_descendants() {
        assert!(storage_snapshot(
            "server/tests/fixtures/storage/sessions/v0.sql"
        ));
        assert!(storage_snapshot(
            "server/tests/fixtures/storage/sessions/nested/v1.sql"
        ));
        for path in [
            "server/src/storage/sessions/v0.sql",
            "server/tests/fixtures/storage-other/sessions/v0.sql",
            "server/tests/fixtures/storage/v0.sql",
            "server/tests/fixtures/storage/sessions/../../schema.sql",
            "server/tests/fixtures/storage/sessions/v0.rs",
            "crates/core/platform/src/migrations/v1.sql",
        ] {
            assert!(!storage_snapshot(path), "{path}");
        }
    }
}

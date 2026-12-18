use std::ops::Range;

use crate::spans::highlight;

pub const MAX_FORMAT_CHARS: usize = 512 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditorLanguage {
    JavaScript,
    Jsx,
    TypeScript,
    Tsx,
    Json,
    Jsonc,
    Css,
    Html,
    Markdown,
    Rust,
    Python,
    C,
    Cpp,
    Java,
    Php,
    Sql,
    Xml,
    Yaml,
    CSharp,
    Go,
    Dart,
    Swift,
    Kotlin,
    Ruby,
    Shell,
    Toml,
    Scala,
    Lua,
    R,
    Perl,
    PowerShell,
    ObjectiveC,
    ObjectiveCpp,
    Protobuf,
    Dockerfile,
    Make,
    Nix,
    Luau,
    Zig,
    Dotenv,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditorCategory {
    Keyword,
    Heading,
    Callable,
    String,
    Type,
    Number,
    Comment,
    Property,
    Meta,
    Invalid,
}

impl EditorLanguage {
    pub fn codemirror_name(self) -> &'static str {
        match self {
            EditorLanguage::JavaScript | EditorLanguage::Jsx => "javascript",
            EditorLanguage::TypeScript | EditorLanguage::Tsx => "typescript",
            EditorLanguage::Json | EditorLanguage::Jsonc => "json",
            EditorLanguage::Css => "css",
            EditorLanguage::Html => "html",
            EditorLanguage::Markdown => "markdown",
            EditorLanguage::Rust => "rust",
            EditorLanguage::Python => "python",
            EditorLanguage::C => "c",
            EditorLanguage::Cpp => "cpp",
            EditorLanguage::Java => "java",
            EditorLanguage::Php => "php",
            EditorLanguage::Sql => "sql",
            EditorLanguage::Xml => "xml",
            EditorLanguage::Yaml => "yaml",
            EditorLanguage::CSharp => "csharp",
            EditorLanguage::Go => "go",
            EditorLanguage::Dart => "dart",
            EditorLanguage::Swift => "swift",
            EditorLanguage::Kotlin => "kotlin",
            EditorLanguage::Ruby => "ruby",
            EditorLanguage::Shell => "shell",
            EditorLanguage::Toml => "toml",
            EditorLanguage::Scala => "scala",
            EditorLanguage::Lua => "lua",
            EditorLanguage::R => "r",
            EditorLanguage::Perl => "perl",
            EditorLanguage::PowerShell => "powershell",
            EditorLanguage::ObjectiveC => "objectivec",
            EditorLanguage::ObjectiveCpp => "objectivecpp",
            EditorLanguage::Protobuf => "protobuf",
            EditorLanguage::Dockerfile => "",
            EditorLanguage::Make => "makefile",
            EditorLanguage::Nix => "nix",
            EditorLanguage::Luau => "luau",
            EditorLanguage::Zig => "zig",
            EditorLanguage::Dotenv => "properties",
        }
    }

    pub fn grammar(self) -> &'static str {
        match self {
            EditorLanguage::JavaScript => "javascript",
            EditorLanguage::Jsx => "jsx",
            EditorLanguage::TypeScript => "typescript",
            EditorLanguage::Tsx => "tsx",
            EditorLanguage::Json => "json",
            EditorLanguage::Jsonc => "jsonc",
            EditorLanguage::Css => "css",
            EditorLanguage::Html => "html",
            EditorLanguage::Markdown => "markdown",
            EditorLanguage::Rust => "rust",
            EditorLanguage::Python => "python",
            EditorLanguage::C => "c",
            EditorLanguage::Cpp => "cpp",
            EditorLanguage::Java => "java",
            EditorLanguage::Php => "php",
            EditorLanguage::Sql => "sql",
            EditorLanguage::Xml => "xml",
            EditorLanguage::Yaml => "yaml",
            EditorLanguage::CSharp => "csharp",
            EditorLanguage::Go => "go",
            EditorLanguage::Dart => "dart",
            EditorLanguage::Swift => "swift",
            EditorLanguage::Kotlin => "kotlin",
            EditorLanguage::Ruby => "ruby",
            EditorLanguage::Shell => "shellscript",
            EditorLanguage::Toml => "toml",
            EditorLanguage::Scala => "scala",
            EditorLanguage::Lua => "lua",
            EditorLanguage::R => "r",
            EditorLanguage::Perl => "perl",
            EditorLanguage::PowerShell => "powershell",
            EditorLanguage::ObjectiveC => "objective-c",
            EditorLanguage::ObjectiveCpp => "objective-cpp",
            EditorLanguage::Protobuf => "proto",
            EditorLanguage::Dockerfile => "docker",
            EditorLanguage::Make => "make",
            EditorLanguage::Nix => "nix",
            EditorLanguage::Luau => "luau",
            EditorLanguage::Zig => "zig",
            EditorLanguage::Dotenv => "dotenv",
        }
    }
}

const EXTENSIONS: &[(&[&str], EditorLanguage)] = &[
    (&[".js", ".mjs", ".cjs"], EditorLanguage::JavaScript),
    (&[".jsx"], EditorLanguage::Jsx),
    (&[".ts", ".mts", ".cts"], EditorLanguage::TypeScript),
    (&[".tsx"], EditorLanguage::Tsx),
    (&[".json"], EditorLanguage::Json),
    (&[".jsonc"], EditorLanguage::Jsonc),
    (&[".css"], EditorLanguage::Css),
    (&[".html", ".htm"], EditorLanguage::Html),
    (&[".md", ".mdx", ".markdown"], EditorLanguage::Markdown),
    (&[".rs"], EditorLanguage::Rust),
    (&[".py"], EditorLanguage::Python),
    (&[".c"], EditorLanguage::C),
    (
        &[".h", ".cc", ".cpp", ".cxx", ".hh", ".hpp", ".hxx"],
        EditorLanguage::Cpp,
    ),
    (&[".java"], EditorLanguage::Java),
    (&[".php", ".phtml"], EditorLanguage::Php),
    (&[".sql"], EditorLanguage::Sql),
    (&[".xml", ".svg"], EditorLanguage::Xml),
    (&[".yaml", ".yml"], EditorLanguage::Yaml),
    (&[".cs"], EditorLanguage::CSharp),
    (&[".go"], EditorLanguage::Go),
    (&[".dart"], EditorLanguage::Dart),
    (&[".swift"], EditorLanguage::Swift),
    (&[".kt", ".kts"], EditorLanguage::Kotlin),
    (&[".rb", ".rake"], EditorLanguage::Ruby),
    (&[".sh", ".bash", ".zsh"], EditorLanguage::Shell),
    (&[".toml"], EditorLanguage::Toml),
    (&[".scala", ".sc"], EditorLanguage::Scala),
    (&[".lua"], EditorLanguage::Lua),
    (&[".r"], EditorLanguage::R),
    (&[".pl", ".pm"], EditorLanguage::Perl),
    (&[".ps1", ".psd1", ".psm1"], EditorLanguage::PowerShell),
    (&[".m"], EditorLanguage::ObjectiveC),
    (&[".mm"], EditorLanguage::ObjectiveCpp),
    (&[".proto"], EditorLanguage::Protobuf),
    (&[".mk", ".mak"], EditorLanguage::Make),
    (&[".nix"], EditorLanguage::Nix),
    (&[".luau"], EditorLanguage::Luau),
    (&[".zig"], EditorLanguage::Zig),
];

const NAMES: &[(&str, EditorLanguage)] = &[
    ("package-lock.json", EditorLanguage::Json),
    ("gemfile", EditorLanguage::Ruby),
    ("rakefile", EditorLanguage::Ruby),
    (".bashrc", EditorLanguage::Shell),
    (".bash_profile", EditorLanguage::Shell),
    (".zshrc", EditorLanguage::Shell),
    (".zprofile", EditorLanguage::Shell),
    ("dockerfile", EditorLanguage::Dockerfile),
    ("containerfile", EditorLanguage::Dockerfile),
    ("makefile", EditorLanguage::Make),
    ("gnumakefile", EditorLanguage::Make),
    ("cargo.lock", EditorLanguage::Toml),
    (".env", EditorLanguage::Dotenv),
];

pub fn language_for_path(path: &str) -> Option<EditorLanguage> {
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_lowercase();
    let extension = name.rfind('.').map_or("", |dot| &name[dot..]);
    if name.starts_with(".env.") {
        return Some(EditorLanguage::Dotenv);
    }
    EXTENSIONS
        .iter()
        .find(|(extensions, _)| extensions.contains(&extension))
        .map(|(_, language)| *language)
        .or_else(|| {
            NAMES
                .iter()
                .find(|(file, _)| *file == name)
                .map(|(_, language)| *language)
        })
        .or_else(|| {
            name.starts_with("dockerfile.")
                .then_some(EditorLanguage::Dockerfile)
        })
}

const SCOPE_CATEGORIES: &[(&str, Option<EditorCategory>)] = &[
    ("invalid", Some(EditorCategory::Invalid)),
    ("comment", Some(EditorCategory::Comment)),
    (
        "punctuation.definition.comment",
        Some(EditorCategory::Comment),
    ),
    ("markup.heading", Some(EditorCategory::Heading)),
    ("entity.name.section", Some(EditorCategory::Heading)),
    ("string", Some(EditorCategory::String)),
    (
        "punctuation.definition.string",
        Some(EditorCategory::String),
    ),
    ("constant.character", Some(EditorCategory::String)),
    ("constant.other.character", Some(EditorCategory::String)),
    ("constant.numeric", Some(EditorCategory::Number)),
    ("constant.language", Some(EditorCategory::Keyword)),
    ("variable.language", Some(EditorCategory::Keyword)),
    ("keyword.operator.new", Some(EditorCategory::Keyword)),
    ("keyword.operator.expression", Some(EditorCategory::Keyword)),
    ("keyword.operator.word", Some(EditorCategory::Keyword)),
    (
        "keyword.operator.logical.python",
        Some(EditorCategory::Keyword),
    ),
    ("keyword.operator", None),
    ("keyword", Some(EditorCategory::Keyword)),
    ("storage.type.function.arrow", None),
    ("storage", Some(EditorCategory::Keyword)),
    ("meta.preprocessor", Some(EditorCategory::Meta)),
    ("meta.decorator", Some(EditorCategory::Meta)),
    ("meta.annotation", Some(EditorCategory::Meta)),
    ("entity.name.function.decorator", Some(EditorCategory::Meta)),
    ("entity.name.function", Some(EditorCategory::Callable)),
    ("support.function", Some(EditorCategory::Callable)),
    ("entity.name.label", Some(EditorCategory::Callable)),
    ("entity.name.function.macro", Some(EditorCategory::Callable)),
    ("entity.name.type", Some(EditorCategory::Type)),
    ("entity.name.class", Some(EditorCategory::Type)),
    ("entity.other.inherited-class", Some(EditorCategory::Type)),
    ("entity.name.namespace", Some(EditorCategory::Type)),
    ("entity.name.tag", Some(EditorCategory::Type)),
    ("support.class", Some(EditorCategory::Type)),
    ("support.type.property-name", Some(EditorCategory::Property)),
    ("support.type", Some(EditorCategory::Type)),
    (
        "entity.other.attribute-name",
        Some(EditorCategory::Property),
    ),
    ("variable.other.property", Some(EditorCategory::Property)),
    ("variable.key.dotenv", Some(EditorCategory::Property)),
    (
        "variable.other.object.property",
        Some(EditorCategory::Property),
    ),
    ("meta.object-literal.key", Some(EditorCategory::Property)),
];

fn scope_matches(scope: &str, prefix: &str) -> bool {
    scope == prefix
        || scope
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.'))
}

pub fn scope_category(scope: &str) -> Option<Option<EditorCategory>> {
    SCOPE_CATEGORIES
        .iter()
        .filter(|(prefix, _)| scope_matches(scope, prefix))
        .max_by_key(|(prefix, _)| prefix.len())
        .map(|(_, category)| *category)
}

pub fn categories(language: EditorLanguage, text: &str) -> Vec<(Range<usize>, EditorCategory)> {
    let highlighted = highlight(language.grammar(), text);
    let mut runs: Vec<(Range<usize>, EditorCategory)> = Vec::new();
    for span in highlighted.spans() {
        let scopes: Vec<&str> = span.scopes().collect();
        let Some(category) = scopes
            .iter()
            .rev()
            .find_map(|scope| scope_category(scope))
            .flatten()
        else {
            continue;
        };
        let range = span.range();
        if range.is_empty() {
            continue;
        }
        match runs.last_mut() {
            Some((last, kind)) if *kind == category && last.end == range.start => {
                last.end = range.end;
            }
            _ => runs.push((range, category)),
        }
    }
    runs
}

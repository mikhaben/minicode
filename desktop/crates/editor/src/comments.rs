use minicode_syntax::editor::EditorLanguage as L;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommentTokens {
    pub line: Option<&'static str>,
    pub block: Option<(&'static str, &'static str)>,
}

const C_LIKE: CommentTokens = CommentTokens {
    line: Some("//"),
    block: Some(("/*", "*/")),
};
const HASH: CommentTokens = CommentTokens {
    line: Some("#"),
    block: None,
};
const MARKUP: CommentTokens = CommentTokens {
    line: None,
    block: Some(("<!--", "-->")),
};
const BLOCK_C: CommentTokens = CommentTokens {
    line: None,
    block: Some(("/*", "*/")),
};

pub fn comment_tokens(language: L) -> CommentTokens {
    match language {
        L::JavaScript
        | L::TypeScript
        | L::Jsx
        | L::Tsx
        | L::Jsonc
        | L::Rust
        | L::Cpp
        | L::Java
        | L::C
        | L::CSharp
        | L::Scala
        | L::Kotlin
        | L::ObjectiveC
        | L::ObjectiveCpp
        | L::Dart
        | L::Go
        | L::Swift => C_LIKE,
        L::Python | L::Yaml | L::Ruby | L::Shell | L::Toml | L::R | L::Perl | L::Dockerfile => HASH,
        L::PowerShell => CommentTokens {
            line: Some("#"),
            block: Some(("<#", "#>")),
        },
        L::Lua => CommentTokens {
            line: Some("--"),
            block: Some(("--[[", "]]--")),
        },
        L::Sql => CommentTokens {
            line: Some("--"),
            block: Some(("/*", "*/")),
        },
        L::Css | L::Php => BLOCK_C,
        L::Html | L::Markdown | L::Xml => MARKUP,
        _ => CommentTokens::default(),
    }
}

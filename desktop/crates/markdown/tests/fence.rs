use minicode_markdown::{
    Block, CodeFence, file_name_for_language, language_from_file_name, parse_blocks,
};

fn code_block(markdown: &str) -> (Option<String>, String) {
    match parse_blocks(markdown).as_slice() {
        [(_, Block::Code { language, meta, .. })] => (language.clone(), meta.clone()),
        other => panic!("one code block for {markdown:?}, got {other:?}"),
    }
}

fn fence(info: &str) -> CodeFence {
    let (language, meta) = code_block(&format!("```{info}\nx\n```\n"));
    CodeFence::parse(language.as_deref(), &meta)
}

#[test]
fn the_info_string_splits_into_the_language_word_and_its_meta() {
    assert_eq!(
        code_block("```js  startLine=98   noLineNumbers \nx\n```\n"),
        (Some("js".into()), "startLine=98   noLineNumbers".into())
    );
    assert_eq!(code_block("    indented\n"), (None, String::new()));
}

#[test]
fn a_language_fence_keeps_its_language_and_meta_start_line() {
    assert_eq!(
        fence("rust"),
        CodeFence {
            language: "rust".into(),
            line_numbers: true,
            ..CodeFence::default()
        }
    );
    assert_eq!(fence("js startLine=98").start_line, Some(98));
    assert_eq!(fence("js startLine=98").first_line(), 98);
    assert_eq!(fence("js mystartLine=98").start_line, None);
    assert_eq!(fence("js startLine=x startLine=7").start_line, Some(7));
    assert_eq!(fence("rust").first_line(), 1);
}

#[test]
fn no_line_numbers_must_be_a_whole_word() {
    assert!(!fence("ts noLineNumbers").line_numbers);
    assert!(!fence("ts startLine=3,noLineNumbers").line_numbers);
    assert!(fence("ts noLineNumbersPlease").line_numbers);
    assert!(fence("ts").line_numbers);
}

#[test]
fn a_citation_names_its_file_language_and_first_line() {
    assert_eq!(
        fence("12:13:src/lib.rs startLine=40"),
        CodeFence {
            language: "rust".into(),
            start_line: Some(12),
            file_name: Some("lib.rs".into()),
            file_path: Some("src/lib.rs".into()),
            line_numbers: true,
        }
    );
    assert_eq!(fence("1:2:a:b.py").file_path.as_deref(), Some("a:b.py"));
    assert_eq!(
        fence("1:x:src/a.rs").file_path.as_deref(),
        Some("1:x:src/a.rs")
    );
}

#[test]
fn a_path_fence_shows_the_path_and_keeps_the_meta_start_line() {
    let parsed = fence("src/app/Main.TS startLine=5");
    assert_eq!(parsed.language, "typescript");
    assert_eq!(parsed.file_name.as_deref(), Some("Main.TS"));
    assert_eq!(parsed.file_path.as_deref(), Some("src/app/Main.TS"));
    assert_eq!(parsed.start_line, Some(5));
    assert_eq!(fence(r"C:\work\Dockerfile").language, "dockerfile");
    assert_eq!(fence("dir/").file_name.as_deref(), Some("dir"));
}

#[test]
fn file_names_map_to_languages_like_the_desktop() {
    assert_eq!(language_from_file_name("run.zsh"), "bash");
    assert_eq!(language_from_file_name("Makefile"), "makefile");
    assert_eq!(language_from_file_name("config.yml"), "yaml");
    assert_eq!(language_from_file_name("main.go"), "go");
    assert_eq!(language_from_file_name("README"), "readme");
}

#[test]
fn languages_map_to_icon_file_names_like_the_desktop() {
    assert_eq!(file_name_for_language("TypeScript"), "code.ts");
    assert_eq!(file_name_for_language("c++"), "code.cpp");
    assert_eq!(file_name_for_language("yml"), "code.yaml");
    assert_eq!(file_name_for_language("zsh"), "code.sh");
    assert_eq!(file_name_for_language("text"), "code.text");
    assert_eq!(file_name_for_language("haskell"), "code.haskell");
}

#[test]
fn the_icon_comes_from_the_file_then_the_language_and_an_untagged_fence_has_none() {
    assert_eq!(
        fence("12:13:src/lib.rs").icon_file_name().as_deref(),
        Some("lib.rs")
    );
    assert_eq!(fence("rust").icon_file_name().as_deref(), Some("code.rs"));
    assert_eq!(fence("").icon_file_name(), None);
    assert!(fence("").is_plaintext());
    assert!(fence("TXT").is_plaintext());
    assert!(!fence("rust").is_plaintext());
}

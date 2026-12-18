use minicode_editor::format::{
    FormatOutcome, Formatter, MAX_FORMAT_CHARS, deadline_message, format,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[test]
fn formats_typescript_like_the_desktop() {
    assert_eq!(
        format("x.ts", "a={b:1}", 0),
        FormatOutcome::Formatted {
            text: "a = { b: 1 };\n".into(),
            cursor: 0
        }
    );
}

#[test]
fn cursor_comes_back_as_a_byte_offset() {
    let FormatOutcome::Formatted { text, cursor } = format("x.ts", "const s=\"😀\";x", 13) else {
        panic!("expected formatted");
    };
    assert_eq!(text, "const s = \"😀\";\nx;\n");
    assert!(text[..cursor].ends_with("😀"));
}

#[test]
fn limit_counts_utf16_units_so_cjk_text_still_formats() {
    let source = format!("const s = \"{}\";\n", "漢".repeat(200_000));
    assert!(source.len() > MAX_FORMAT_CHARS);
    assert!(matches!(
        format("x.ts", &source, 0),
        FormatOutcome::Formatted { .. }
    ));
}

#[test]
fn past_the_limit_reports_both_numbers() {
    assert_eq!(
        format("x.ts", &"a".repeat(524_289), 0),
        FormatOutcome::TooLarge {
            limit: 524_288,
            actual: 524_289
        }
    );
}

#[test]
fn syntax_error_and_unknown_language_are_skipped() {
    assert_eq!(format("x.ts", "const = ;", 0), FormatOutcome::Skipped);
    assert_eq!(format("x.rs", "fn main(){}", 0), FormatOutcome::Skipped);
}

#[test]
fn a_bundle_that_never_returns_is_skipped_at_the_deadline_and_logged() {
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    let formatter = Formatter::new(
        "globalThis.minicodeFormat = async () => { for (;;) {} };",
        Duration::from_millis(200),
        Arc::new(move |line| {
            if let Ok(mut lines) = sink.lock() {
                lines.push(line.to_owned());
            }
        }),
    );
    let started = Instant::now();
    assert_eq!(formatter.format("x.ts", "a", 0), FormatOutcome::Skipped);
    assert!(started.elapsed() < Duration::from_secs(5));
    let logged = lines.lock().map(|l| l.clone()).unwrap_or_default();
    assert_eq!(
        logged,
        vec![deadline_message(Duration::from_millis(200), "x.ts")]
    );
    assert_eq!(
        logged[0],
        "format skipped: no result within 200 ms for x.ts"
    );
}

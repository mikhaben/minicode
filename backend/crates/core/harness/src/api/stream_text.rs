use serde_json::Value;

pub fn join_stream_text(existing: &str, incoming: &str) -> String {
    format!("{existing}{incoming}")
}

pub fn snapshot_remainder<'a>(already: &str, snapshot: &'a str) -> &'a str {
    if snapshot.is_empty() || snapshot == already {
        return "";
    }
    if already.is_empty() {
        return snapshot;
    }
    if let Some(rest) = snapshot.strip_prefix(already) {
        return rest;
    }
    if already.starts_with(snapshot) {
        return "";
    }
    snapshot
}

pub fn stream_text_delta(value: Option<&Value>) -> &str {
    value.and_then(Value::as_str).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn fold(chunks: &[&str]) -> String {
        chunks
            .iter()
            .fold(String::new(), |text, chunk| join_stream_text(&text, chunk))
    }

    #[test]
    fn appends_tokens_including_doubled_letters_and_punctuation() {
        assert_eq!(join_stream_text("book", "keeper"), "bookkeeper");
        assert_eq!(join_stream_text("Wait.", ". Next"), "Wait.. Next");
    }

    #[test]
    fn keeps_heading_and_paragraph_on_separate_lines() {
        assert_eq!(
            fold(&["# Result", "\n", "\n", "Here is the answer."]),
            "# Result\n\nHere is the answer."
        );
    }

    #[test]
    fn keeps_table_row_boundaries() {
        assert_eq!(
            fold(&["| a | b |\n", "\n", "| --- | --- |\n", "| 1 | 2 |"]),
            "| a | b |\n\n| --- | --- |\n| 1 | 2 |"
        );
    }

    #[test]
    fn keeps_a_pipe_that_starts_the_next_table_row() {
        assert_eq!(join_stream_text("| a | b |\n", "|"), "| a | b |\n|");
    }

    #[test]
    fn accepts_a_growing_snapshot_without_doubling() {
        assert_eq!(snapshot_remainder("hel", "hello"), "lo");
        assert_eq!(snapshot_remainder("hello", "hello"), "");
    }

    #[test]
    fn keeps_trailing_newlines_when_a_snapshot_trims_them() {
        assert_eq!(snapshot_remainder("hello\n\n", "hello"), "");
    }

    #[test]
    fn repeated_append_chunks_are_never_snapshots() {
        assert_eq!(fold(&["  ", "  ", "hello", "hello"]), "    hellohello");
    }

    #[test]
    fn skips_a_completed_copy_of_text_that_already_streamed() {
        assert_eq!(snapshot_remainder("hello", "hello"), "");
        assert_eq!(snapshot_remainder("hello\n\n", "hello"), "");
    }

    #[test]
    fn emits_only_the_missing_suffix() {
        assert_eq!(snapshot_remainder("hel", "hello"), "lo");
    }

    #[test]
    fn emits_a_later_stretch_after_a_tool() {
        assert_eq!(
            snapshot_remainder("I'll read the file", "Here's what I found"),
            "Here's what I found"
        );
    }

    #[test]
    fn does_not_paste_an_earlier_snapshot_after_later_text() {
        assert_eq!(
            snapshot_remainder(
                "I'll read the fileHere's what I found",
                "I'll read the file"
            ),
            ""
        );
    }

    #[test]
    fn keeps_whitespace_only_body_text() {
        assert_eq!(stream_text_delta(Some(&json!("\n\n"))), "\n\n");
        assert_eq!(stream_text_delta(Some(&json!("  "))), "  ");
        assert_eq!(stream_text_delta(Some(&json!(""))), "");
        assert_eq!(stream_text_delta(None), "");
        assert_eq!(stream_text_delta(Some(&json!(null))), "");
    }
}

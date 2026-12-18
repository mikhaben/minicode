use super::*;

#[test]
fn output_tail_is_optional_and_bounded_by_lines_and_characters() {
    let mut tail = Tail::default();
    tail.push(" \n\t ");
    assert_eq!(tail.text(), None);
    for n in 0..6 {
        tail.push(&format!("line {n}"));
    }
    tail.push(&format!("  {}  ", "🦀".repeat(701)));
    assert_eq!(
        tail.text(),
        Some(format!(
            "line 1\nline 2\nline 3\nline 4\nline 5\n{}",
            "🦀".repeat(700)
        ))
    );
    assert!(!tail.contains("line 0"));
    assert!(tail.contains("line 1"));
}

#[test]
fn an_unanswered_initialize_names_the_limit_and_the_output() {
    let mut tail = Tail::default();
    assert_eq!(
        init_timeout_message(&tail),
        "Claude Code did not answer initialize within 60 s (claude_init_ms=60000)"
    );
    tail.push("waiting for access to Documents");
    assert_eq!(
        init_timeout_message(&tail),
        "Claude Code did not answer initialize within 60 s (claude_init_ms=60000)\n\n\
         Recent Claude Code output:\nwaiting for access to Documents"
    );
}

#[test]
fn exit_messages_mask_credentials() {
    let text = "auth failed: Authorization: Bearer abc.def key=sk-ant-123 \
                    {\"api_key\": \"zzz\"} disk-full ghp_Q1w2";
    let mut tail = Tail::default();
    tail.push(text);
    assert_eq!(
        tail.text().expect("a non-empty tail"),
        "auth failed: Authorization: Bearer [REDACTED] key=[REDACTED] \
             {\"api_key\": \"[REDACTED]\"} disk-full [REDACTED]"
    );
}

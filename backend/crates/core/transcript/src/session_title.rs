use serde_json::{Map, Value};

use super::json_text::{balanced_object, limit_section};

const MESSAGE_CHARS: usize = 8_000;
const TITLE_CHARS: usize = 50;
const BARE_TITLE_WORDS: std::ops::RangeInclusive<usize> = 2..=10;
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

const THREAD_TITLE_PROMPT: &str = r#"Generate a title that will help the user recognize this coding session weeks later.
Also identify one GitHub issue or pull request only when the user explicitly refers to it by number or URL.
Return JSON with exactly two keys: title and workItem.
workItem must be null or an object with exactly two keys: kind ("issue" or "pr") and number (a positive integer copied from the user message).
Never invent a work item number. If the reference is ambiguous or has no number, return null.
Do not call tools. Reply with JSON only.

Before answering, silently reduce the request to:
- Subject: What system, feature, or problem is this really about?
- Outcome: What does the user ultimately want to understand or change?
- Incidental instructions: What only describes how the agent should do the work?

Title the subject and outcome. Discard incidental instructions.

Editorial rules:
- 2-5 words, at most 30 characters.
- Default to a noun phrase naming the topic.
- Start with a verb only when the session changes code or files (Fix, Add, Remove, Rework). Never start with a verb for questions, lookups, or research (List, Show, Check, Explain, Research, Investigate).
- Drop words the topic already implies, such as "harness", "question about", or "how to".
- Use sentence case. Keep product names and acronyms as the user wrote them.
- Capture the umbrella goal when the request lists several symptoms or steps.
- Name the product change, not the mock, plan, report, branch, or PR used to produce it.
- Models, subagents, tools, and output formats do not belong in the title unless they are themselves the topic.
- Do not claim the work is complete.
- Do not copy and truncate the user's message.
- Avoid quotes, labels, filler, and trailing punctuation.

Examples:
- "list packages installed in pi harness" -> Installed Pi packages
- "can u research which local LLMs we could run for self-hosted Zero on the DGX" -> Local LLMs for Zero on DGX
- "the png attachments don't show a preview anymore, fix it pls" -> Fix PNG attachment previews
- "hey can u tell me what tasks are assigned to me in this transcript" -> My tasks from the transcript"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedSessionTitle {
    pub title: String,
    pub work_item: Option<WorkItemHint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkItemHint {
    pub kind: WorkItemHintKind,
    pub number: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkItemHintKind {
    Issue,
    Pr,
}

pub fn build_thread_title_prompt(message: &str) -> String {
    format!(
        "{THREAD_TITLE_PROMPT}\n\nUser message:\n{}",
        limit_section(message, MESSAGE_CHARS)
    )
}

pub fn parse_generated_session_title(raw: &str, message: &str) -> Option<GeneratedSessionTitle> {
    if let Some(object) = extract_json_object(raw)
        .and_then(|json| serde_json::from_str::<Value>(json).ok())
        .and_then(|value| match value {
            Value::Object(object) => Some(object),
            _ => None,
        })
        && let Some(title) = object.get("title")
    {
        let title = sanitize_thread_title(&js_string(title));
        if !title.is_empty() {
            let work_item = object
                .get("workItem")
                .and_then(Value::as_object)
                .and_then(|item| work_item(item, message));
            return Some(GeneratedSessionTitle { title, work_item });
        }
    }
    let fallback = sanitize_thread_title(raw);
    if fallback.is_empty() || fallback.contains(['{', '}']) {
        return None;
    }
    let words = fallback.split(' ').filter(|word| !word.is_empty()).count();
    BARE_TITLE_WORDS
        .contains(&words)
        .then_some(GeneratedSessionTitle {
            title: fallback,
            work_item: None,
        })
}

fn sanitize_thread_title(raw: &str) -> String {
    let line = raw.trim().lines().next().unwrap_or("").trim();
    let unquoted = line.trim_matches(['\'', '"', '`']).trim();
    let normalized = unquoted.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= TITLE_CHARS {
        return normalized;
    }
    let cut: String = normalized.chars().take(TITLE_CHARS - 3).collect();
    format!("{}...", cut.trim_end())
}

fn work_item(item: &Map<String, Value>, message: &str) -> Option<WorkItemHint> {
    let kind = match item.get("kind")?.as_str()? {
        "issue" => WorkItemHintKind::Issue,
        "pr" => WorkItemHintKind::Pr,
        _ => return None,
    };
    let number = item.get("number")?;
    let number = number.as_u64().or_else(|| {
        number
            .as_f64()
            .filter(|n| n.fract() == 0.0 && *n >= 1.0 && *n <= MAX_SAFE_INTEGER as f64)
            .map(|n| n as u64)
    })?;
    (number > 0 && number <= MAX_SAFE_INTEGER && referenced_number(message, number))
        .then_some(WorkItemHint { kind, number })
}

fn referenced_number(message: &str, number: u64) -> bool {
    let digits = number.to_string();
    let bytes = message.as_bytes();
    message.match_indices(&digits).any(|(at, _)| {
        let before = at.checked_sub(1).map(|i| bytes[i]);
        let after = bytes.get(at + digits.len()).copied();
        !before.is_some_and(|b| b.is_ascii_digit()) && !after.is_some_and(|b| b.is_ascii_digit())
    })
}

fn extract_json_object(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let start = trimmed.find('{')?;
    balanced_object(&trimmed[start..])
}

fn js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => js_string(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(title: &str, work_item: Option<WorkItemHint>) -> Option<GeneratedSessionTitle> {
        Some(GeneratedSessionTitle {
            title: title.to_owned(),
            work_item,
        })
    }

    #[test]
    fn asks_the_title_pass_for_one_optional_work_item() {
        let prompt = build_thread_title_prompt("Fix PR #42");
        assert!(prompt.contains("title and workItem"), "{prompt}");
        assert!(prompt.ends_with("User message:\nFix PR #42"), "{prompt}");
    }

    #[test]
    fn accepts_a_referenced_pr_number() {
        assert_eq!(
            parse_generated_session_title(
                r#"{"title":"Fix session links","workItem":{"kind":"pr","number":42}}"#,
                "Please fix PR #42",
            ),
            title(
                "Fix session links",
                Some(WorkItemHint {
                    kind: WorkItemHintKind::Pr,
                    number: 42
                })
            )
        );
    }

    #[test]
    fn drops_a_model_invented_number_without_losing_the_title() {
        assert_eq!(
            parse_generated_session_title(
                r#"{"title":"Fix session links","workItem":{"kind":"issue","number":99}}"#,
                "Please fix the session links",
            ),
            title("Fix session links", None)
        );
        assert_eq!(
            parse_generated_session_title(
                r#"{"title":"Fix session links","workItem":{"kind":"issue","number":42}}"#,
                "Please fix #421 and 1420",
            ),
            title("Fix session links", None)
        );
    }

    #[test]
    fn keeps_compatibility_with_a_bare_generated_title() {
        assert_eq!(
            parse_generated_session_title("Fix session links", "anything"),
            title("Fix session links", None)
        );
    }

    #[test]
    fn a_reply_becomes_one_clean_line_or_nothing() {
        assert_eq!(
            parse_generated_session_title("  \"Fix   login\tredirect\"\nBecause...", "m"),
            title("Fix login redirect", None)
        );
        let long = "Word ".repeat(9) + "averyveryverylongword";
        let parsed = parse_generated_session_title(&long, "m").unwrap();
        assert_eq!(parsed.title.chars().count(), 50);
        assert!(parsed.title.ends_with("..."), "{}", parsed.title);
        for refused in ["Fix", "{not json", "a b c d e f g h i j k", ""] {
            assert_eq!(
                parse_generated_session_title(refused, "m"),
                None,
                "{refused}"
            );
        }
    }

    #[test]
    fn the_first_json_object_counts_with_braces_in_strings_skipped() {
        assert_eq!(
            parse_generated_session_title(
                r#"Sure! {"title":"Handle {braces} \"here\" now","workItem":null} done"#,
                "m"
            ),
            title("Handle {braces} \"here\" now", None)
        );
        assert_eq!(
            parse_generated_session_title(r#"{"title":"  ","workItem":null}"#, "m"),
            None
        );
        assert_eq!(
            parse_generated_session_title(r#"{"title":42}"#, "m"),
            title("42", None)
        );
    }

    #[test]
    fn a_long_message_is_cut_at_its_character_limit() {
        let message = "é".repeat(MESSAGE_CHARS + 5);
        let prompt = build_thread_title_prompt(&message);
        let quoted = prompt.split("User message:\n").nth(1).unwrap();
        assert_eq!(
            quoted,
            format!("{}\n\n[truncated]", "é".repeat(MESSAGE_CHARS))
        );
    }
}

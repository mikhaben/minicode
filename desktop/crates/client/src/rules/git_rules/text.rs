use minicode_display::text::utf16_len;
use minicode_kernel::{js_space, js_trim};
use serde_json::{Map, Value};

type Record = Map<String, Value>;

const GIT_TEXT_KEYS: [&str; 5] = ["subject", "title", "message", "body", "branch"];
const SUBJECT_UNITS: usize = 72;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitMessage {
    pub subject: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrContent {
    pub title: String,
    pub body: String,
}

pub struct CommitPromptInput<'a> {
    pub branch: Option<&'a str>,
    pub staged_summary: &'a str,
    pub staged_patch: &'a str,
}

pub struct PrPromptInput<'a> {
    pub base_branch: &'a str,
    pub head_branch: &'a str,
    pub commit_summary: &'a str,
    pub diff_summary: &'a str,
    pub diff_patch: &'a str,
}

pub fn build_commit_message_prompt(input: &CommitPromptInput) -> String {
    [
        "You write concise git commit messages.",
        "Return a JSON object with keys: subject, body.",
        "Do not call tools. Reply with JSON only.",
        "Rules:",
        "- subject must be imperative, <= 72 chars, and no trailing period",
        "- body can be empty string or short bullet points",
        "- capture the primary user-visible or developer-visible change",
        "",
        &format!("Branch: {}", input.branch.unwrap_or("(detached)")),
        "",
        "Staged files:",
        &limit_section(input.staged_summary, 6_000),
        "",
        "Staged patch:",
        &limit_section(input.staged_patch, 40_000),
    ]
    .join("\n")
}

pub fn build_pr_content_prompt(input: &PrPromptInput) -> String {
    [
        "You write source control change request content.",
        "Return a JSON object with keys: title, body.",
        "Do not call tools. Reply with JSON only.",
        "Rules:",
        "- title should be concise and specific",
        "- body must be markdown and include headings '## Summary' and '## Testing'",
        "- under Summary, provide short bullet points",
        "- under Testing, include bullet points with concrete checks or 'Not run' where appropriate",
        "",
        &format!("Base branch: {}", input.base_branch),
        &format!("Head branch: {}", input.head_branch),
        "",
        "Commits:",
        &limit_section(input.commit_summary, 12_000),
        "",
        "Diff stat:",
        &limit_section(input.diff_summary, 12_000),
        "",
        "Diff patch:",
        &limit_section(input.diff_patch, 40_000),
    ]
    .join("\n")
}

pub fn parse_commit_message(raw: &str) -> Option<CommitMessage> {
    let rec = parse_json_object(raw)?;
    let subject = ["subject", "title", "message"]
        .into_iter()
        .map(|key| string_field(&rec, key))
        .find(|value| !value.is_empty())
        .unwrap_or("");
    let subject = sanitize_commit_subject(subject);
    if subject.is_empty() {
        return None;
    }
    Some(CommitMessage {
        subject,
        body: commit_body(&rec),
    })
}

pub fn format_commit_message(message: &CommitMessage) -> String {
    if message.body.is_empty() {
        message.subject.clone()
    } else {
        format!("{}\n\n{}", message.subject, message.body)
    }
}

pub fn parse_pr_content(raw: &str) -> Option<PrContent> {
    let rec = parse_json_object(raw)?;
    let title = sanitize_pr_title(string_field(&rec, "title"));
    if title.is_empty() {
        return None;
    }
    Some(PrContent {
        title,
        body: js_trim(string_field(&rec, "body")).to_owned(),
    })
}

fn commit_body(rec: &Record) -> String {
    match rec.get("body") {
        Some(Value::String(value)) => js_trim(value).to_owned(),
        Some(Value::Array(items)) => js_trim(
            &items
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .to_owned(),
        _ => String::new(),
    }
}

pub fn sanitize_commit_subject(raw: &str) -> String {
    let without_period = js_trim(first_line(raw).trim_end_matches('.'));
    if utf16_len(without_period) <= SUBJECT_UNITS {
        return without_period.to_owned();
    }
    utf16_prefix(without_period, SUBJECT_UNITS)
        .trim_end_matches(js_space)
        .to_owned()
}

pub fn sanitize_pr_title(raw: &str) -> String {
    first_line(raw).to_owned()
}

fn first_line(raw: &str) -> &str {
    let line = js_trim(raw).split('\n').next().unwrap_or("");
    js_trim(line.strip_suffix('\r').unwrap_or(line))
}

fn utf16_prefix(text: &str, units: usize) -> &str {
    let mut count = 0;
    for (at, c) in text.char_indices() {
        count += c.len_utf16();
        if count > units {
            return &text[..at];
        }
    }
    text
}

pub fn limit_section(value: &str, max_units: usize) -> String {
    if utf16_len(value) <= max_units {
        return value.to_owned();
    }
    format!("{}\n\n[truncated]", utf16_prefix(value, max_units))
}

fn extract_json_object(raw: &str) -> Option<&str> {
    let trimmed = js_trim(raw);
    let start = trimmed.find('{')?;
    let mut depth = 0i64;
    let mut in_string = false;
    let mut escaping = false;
    for (at, c) in trimmed[start..].char_indices() {
        if in_string {
            if escaping {
                escaping = false;
            } else if c == '\\' {
                escaping = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&trimmed[start..=start + at]);
                }
            }
            _ => {}
        }
    }
    None
}

pub fn parse_json_object(raw: &str) -> Option<Record> {
    let trimmed = js_trim(raw);
    let mut search_from = 0;
    let mut fallback = None;
    while search_from < trimmed.len() {
        let Some(offset) = trimmed[search_from..].find('{') else {
            break;
        };
        let start = search_from + offset;
        let Some(json) = extract_json_object(&trimmed[start..]) else {
            break;
        };
        search_from = start + 1;
        let Ok(Value::Object(rec)) = serde_json::from_str::<Value>(json) else {
            continue;
        };
        if GIT_TEXT_KEYS
            .iter()
            .any(|key| matches!(rec.get(*key), Some(Value::String(_))))
        {
            return Some(rec);
        }
        fallback.get_or_insert(rec);
    }
    fallback
}

pub fn string_field<'a>(rec: &'a Record, key: &str) -> &'a str {
    rec.get(key).and_then(Value::as_str).unwrap_or("")
}

use minicode_display::text::utf16_len;
use minicode_kernel::{js_space, js_trim};

const MAX_SUBAGENT_NAME: usize = 56;
const BRIEF_PREFIXES: [&str; 3] = ["agent", "task", "subagent"];
pub const UNNAMED_SUBAGENT: &str = "Subagent";

fn is_js_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn without_prefix(label: &str) -> &str {
    for prefix in BRIEF_PREFIXES {
        let Some(head) = label.get(..prefix.len()) else {
            continue;
        };
        if !head.eq_ignore_ascii_case(prefix) {
            continue;
        }
        let rest = &label[prefix.len()..];
        if rest.chars().next().is_some_and(is_js_word_char) {
            continue;
        }
        return rest.trim_start_matches(|c: char| js_space(c) || matches!(c, ':' | '\u{b7}' | '-'));
    }
    label
}

pub fn subagent_brief(label: &str) -> String {
    let brief = js_trim(without_prefix(js_trim(label)));
    if brief.is_empty() {
        UNNAMED_SUBAGENT.to_owned()
    } else {
        brief.to_owned()
    }
}

pub(crate) fn utf16_prefix(text: &str, units: usize) -> &str {
    let mut taken = 0;
    for (at, c) in text.char_indices() {
        if taken + c.len_utf16() > units {
            return &text[..at];
        }
        taken += c.len_utf16();
    }
    text
}

pub fn subagent_name(label: &str) -> String {
    let brief = subagent_brief(label);
    let sentence = match brief.find(['.', '!', '?']) {
        Some(at) => &brief[..=at],
        None => brief.as_str(),
    };
    let sentence = js_trim(sentence);
    let name = if sentence.is_empty() {
        brief.as_str()
    } else {
        sentence
    };
    if utf16_len(name) <= MAX_SUBAGENT_NAME {
        return name.to_owned();
    }
    let cut = utf16_prefix(name, MAX_SUBAGENT_NAME);
    let kept = match cut.rfind(' ') {
        Some(space) if utf16_len(&cut[..space]) > MAX_SUBAGENT_NAME / 2 => &cut[..space],
        _ => cut,
    };
    let kept = kept.trim_end_matches(|c: char| js_space(c) || matches!(c, ',' | ';' | ':'));
    format!("{kept}\u{2026}")
}

pub fn turn_for_child(turn_starts: &[i64], created_at: i64) -> Option<usize> {
    if turn_starts.is_empty() {
        return None;
    }
    let mut index = 0;
    for (at, start) in turn_starts.iter().enumerate().skip(1) {
        if *start > created_at {
            break;
        }
        index = at;
    }
    Some(index)
}

const UNSPECIFIED_MODELS: [&str; 4] = ["auto", "default", "inherit", "unspecified"];

pub fn subagent_model_name(
    model: Option<&str>,
    models: &[minicode_protocol::sessions::AgentModel],
) -> Option<String> {
    let id = js_trim(model?);
    if id.is_empty()
        || UNSPECIFIED_MODELS
            .iter()
            .any(|unspecified| unspecified.eq_ignore_ascii_case(id))
    {
        return None;
    }
    let named = models
        .iter()
        .find(|item| item.id == id || item.native_id.as_deref() == Some(id))
        .map(|item| item.name.clone());
    Some(
        named
            .or_else(|| claude_model_name(id))
            .unwrap_or_else(|| id.to_owned()),
    )
}

fn is_version(part: &str) -> bool {
    let dotted = !part.is_empty()
        && part
            .split('.')
            .all(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()));
    let date = part.len() == 8 && part.chars().all(|c| c.is_ascii_digit());
    dotted && !date
}

fn claude_model_name(id: &str) -> Option<String> {
    let id = match id.len().checked_sub(4).and_then(|cut| id.get(cut..)) {
        Some(tail) if tail.eq_ignore_ascii_case("[1m]") => &id[..id.len() - 4],
        _ => id,
    };
    let head = id
        .get(..7)
        .filter(|head| head.eq_ignore_ascii_case("claude-"))?;
    let rest = &id[head.len()..];
    if rest.is_empty() {
        return None;
    }
    let parts: Vec<&str> = rest.split('-').collect();
    let start = parts.iter().position(|part| is_version(part))?;
    if start == 0 {
        return None;
    }
    let version: Vec<&str> = parts[start..]
        .iter()
        .take_while(|part| is_version(part))
        .flat_map(|part| part.split('.'))
        .collect();
    let family: Vec<String> = parts[..start]
        .iter()
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or_else(String::new, |first| {
                first
                    .to_uppercase()
                    .chain(chars.flat_map(char::to_lowercase))
                    .collect()
            })
        })
        .collect();
    Some(format!("{} {}", family.join(" "), version.join(".")))
}

pub fn agent_runtime_label(
    harness: &minicode_protocol::HarnessId,
    model: Option<&str>,
    effort: Option<&str>,
    models: &[minicode_protocol::sessions::AgentModel],
) -> String {
    let title = super::accounts::harness_title_text(harness.as_str());
    let Some(id) = subagent_model_name(model, &[]) else {
        return title;
    };
    let raw = model.map(js_trim).unwrap_or_default();
    let known = models
        .iter()
        .filter(|item| &item.harness == harness)
        .find(|item| item.id == raw || item.native_id.as_deref() == Some(raw));
    let name = known.map_or(id.as_str(), |item| item.name.as_str());
    let name = match (harness.as_str(), known) {
        ("claude", Some(_)) => strip_claude(name),
        _ => name,
    };
    let effort = effort.map(js_trim).filter(|value| !value.is_empty());
    let label = effort.map(|value| {
        known
            .into_iter()
            .flat_map(|item| &item.settings)
            .filter(|setting| super::models::is_effort_setting_id(&setting.id))
            .flat_map(|setting| &setting.options)
            .find(|option| option.value == value)
            .map_or(value, |option| option.label.as_str())
    });
    [Some(title.as_str()), Some(name), label]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

fn strip_claude(name: &str) -> &str {
    match name.get(..7) {
        Some(head) if head.eq_ignore_ascii_case("claude ") => &name[7..],
        _ => name,
    }
}

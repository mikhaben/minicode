use minicode_protocol::sessions::{UserQuestion, UserQuestionOption};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

pub const CUSTOM_OPTION_ID: &str = "__custom__";

pub fn raw_questions(input: &Value) -> Option<&Vec<Value>> {
    let nested = ["input", "params", "question"]
        .iter()
        .find_map(|key| input.get(*key).filter(|v| v.is_object()));
    [
        input.get("questions"),
        nested.and_then(|n| n.get("questions")),
        input.is_array().then_some(input),
    ]
    .into_iter()
    .flatten()
    .find_map(Value::as_array)
}

pub fn title(questions: &[UserQuestion]) -> String {
    questions.first().map_or_else(
        || "Question".into(),
        |first| first.header.clone().unwrap_or_else(|| first.prompt.clone()),
    )
}

pub fn parse(input: &Value) -> Vec<UserQuestion> {
    let mut used = HashSet::new();
    raw_questions(input)
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, item)| question(item, index, &mut used))
        .collect()
}

pub fn selected_labels(
    question: &UserQuestion,
    answers: &BTreeMap<String, Vec<String>>,
    custom: &BTreeMap<String, String>,
) -> Vec<String> {
    let written = custom
        .get(&question.id)
        .map(|text| text.trim())
        .filter(|text| !text.is_empty());
    let selected = answers.get(&question.id).map_or(&[][..], Vec::as_slice);
    if selected.is_empty() {
        return match written {
            Some(text) if question.allow_custom => vec![text.to_owned()],
            _ => Vec::new(),
        };
    }
    selected
        .iter()
        .filter_map(|id| {
            if is_custom_selection(question, id) {
                return written.map(str::to_owned);
            }
            let label = question
                .options
                .iter()
                .find(|option| option.id == *id)
                .map(|option| option.label.trim())
                .filter(|label| !label.is_empty())
                .unwrap_or(id.trim());
            Some(label.to_owned()).filter(|label| !label.is_empty())
        })
        .collect()
}

fn is_custom_selection(question: &UserQuestion, id: &str) -> bool {
    id == CUSTOM_OPTION_ID
        || question
            .options
            .iter()
            .find(|option| option.id == id)
            .is_some_and(is_other)
}

fn is_other(option: &UserQuestionOption) -> bool {
    option.id == CUSTOM_OPTION_ID || option.label.trim().eq_ignore_ascii_case("other")
}

fn question(item: &Value, index: usize, used: &mut HashSet<String>) -> Option<UserQuestion> {
    let rec = item.as_object()?;
    let prompt = ["question", "prompt", "text", "header"]
        .iter()
        .find_map(|key| field(item, key));
    let options = options(rec.get("options"));
    let allow_custom = custom_allowed(item, &options);
    if prompt.is_none() && options.is_empty() && !allow_custom {
        return None;
    }
    let header = field(item, "header").or_else(|| field(item, "title"));
    let seed = field(item, "id")
        .or_else(|| prompt.clone())
        .or_else(|| header.clone())
        .unwrap_or_else(|| format!("q{}", index + 1));
    let flag = |key: &str| rec.get(key) == Some(&Value::Bool(true));
    Some(UserQuestion {
        id: unique_id(&seed, used),
        prompt: prompt
            .or_else(|| header.clone())
            .unwrap_or_else(|| format!("Question {}", index + 1)),
        header,
        multi_select: flag("multiSelect") || flag("allowMultiple") || flag("multiple"),
        allow_custom,
        options,
    })
}

fn options(value: Option<&Value>) -> Vec<UserQuestionOption> {
    let mut used = HashSet::new();
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            if let Some(text) = item.as_str() {
                let label = text.trim();
                return (!label.is_empty()).then(|| UserQuestionOption {
                    id: unique_id(label, &mut used),
                    label: label.to_owned(),
                    description: None,
                });
            }
            item.as_object()?;
            let label = ["label", "value", "text", "id"]
                .iter()
                .find_map(|key| field(item, key))?;
            let id = ["id", "optionId", "value"]
                .iter()
                .find_map(|key| field(item, key))
                .unwrap_or_else(|| label.clone());
            Some(UserQuestionOption {
                id: unique_id(&id, &mut used),
                description: field(item, "description").or_else(|| field(item, "detail")),
                label,
            })
        })
        .collect()
}

fn custom_allowed(item: &Value, options: &[UserQuestionOption]) -> bool {
    for key in ["custom", "allowCustom"] {
        if let Some(Value::Bool(flag)) = item.get(key) {
            return *flag;
        }
    }
    if options.iter().any(is_other) {
        return true;
    }
    !(field(item, "prompt").is_some() && field(item, "question").is_none())
}

fn unique_id(seed: &str, used: &mut HashSet<String>) -> String {
    let base = Some(seed.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("option");
    let mut next = base.to_owned();
    let mut n = 2;
    while used.contains(&next) {
        next = format!("{base}:{n}");
        n += 1;
    }
    used.insert(next.clone());
    next
}

fn field(value: &Value, key: &str) -> Option<String> {
    super::json::trimmed(value.get(key))
}

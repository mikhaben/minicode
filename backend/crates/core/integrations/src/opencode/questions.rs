use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use minicode_harness::shared::questions::CUSTOM_OPTION_ID;
use minicode_protocol::sessions::UserQuestion;

pub(crate) fn parse(input: &Value) -> Vec<UserQuestion> {
    let mut parsed = minicode_harness::shared::questions::parse(input);
    if let Some(raw) = input
        .get("questions")
        .and_then(Value::as_array)
        .filter(|raw| raw.len() == parsed.len())
    {
        for (question, field) in parsed.iter_mut().zip(raw) {
            if let Some(id) = field.get("id").and_then(Value::as_str) {
                question.id = id.to_owned();
            }
            if let Some(options) = field
                .get("options")
                .and_then(Value::as_array)
                .filter(|options| options.len() == question.options.len())
            {
                for (option, original) in question.options.iter_mut().zip(options) {
                    if let Some(id) = original.get("id").and_then(Value::as_str) {
                        option.id = id.to_owned();
                    }
                }
            }
        }
    }
    parsed
}

pub(crate) fn title(questions: &[UserQuestion]) -> String {
    questions
        .first()
        .map(|first| first.header.clone().unwrap_or_else(|| first.prompt.clone()))
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| "OpenCode question".into())
}

pub(crate) fn v2_answers(
    questions: &[UserQuestion],
    answers: &BTreeMap<String, Vec<String>>,
    custom: &BTreeMap<String, String>,
) -> Value {
    let mut answer = Map::new();
    for question in questions {
        let written = custom.get(&question.id);
        let mut values: Vec<String> = answers
            .get(&question.id)
            .into_iter()
            .flatten()
            .filter(|value| {
                let custom_choice = value.as_str() == CUSTOM_OPTION_ID
                    || written.is_some()
                        && question.options.iter().any(|option| {
                            option.id == value.as_str()
                                && option.label.trim().eq_ignore_ascii_case("other")
                        });
                !(question.allow_custom && custom_choice)
            })
            .cloned()
            .collect();
        if let Some(text) = written {
            values.push(text.clone());
        }
        if values.is_empty() {
            continue;
        }
        let value = if question.multi_select {
            json!(values)
        } else {
            Value::String(values.swap_remove(0))
        };
        answer.insert(question.id.clone(), value);
    }
    Value::Object(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn question_field_keys_and_option_values_keep_native_whitespace() {
        let input = json!({"questions": [
            {"id": " key ", "prompt": "Same header", "options": [{"id": " value ", "label": "Value"}]},
            {"id": "key", "prompt": "Same header", "options": [{"id": "value", "label": "Value"}]}
        ]});
        let parsed = parse(&input);
        let answers = [
            (" key ".into(), vec![" value ".into()]),
            ("key".into(), vec!["value".into()]),
        ]
        .into();
        assert_eq!(parsed[0].id, " key ");
        assert_eq!(parsed[1].id, "key");
        assert_eq!(parsed[0].options[0].id, " value ");
        assert_eq!(
            v2_answers(&parsed, &answers, &BTreeMap::new()),
            json!({" key ": " value ", "key": "value"})
        );
    }

    #[test]
    fn answers_are_the_forms_values() {
        let questions = parse(&json!({"questions": [
            {"question": "Which directory?", "options": [{"label": "Repo", "description": "Use the repository"}]},
        ]}));
        assert_eq!(title(&questions), "Which directory?");
        assert_eq!(title(&[]), "OpenCode question");
        let form = parse(&json!({"questions": [
            {"id": "color", "prompt": "Color", "header": "Color", "multiSelect": false, "allowCustom": false,
             "options": [{"id": "red", "label": "Red"}]},
            {"id": "notes", "prompt": "Notes", "multiSelect": false, "allowCustom": true, "options": []},
            {"id": "checks", "prompt": "Checks", "multiSelect": true, "allowCustom": false,
             "options": [{"id": "security", "label": "Security"}]},
        ]}));
        let answers = BTreeMap::from([
            ("color".to_owned(), vec!["red".to_owned()]),
            ("checks".to_owned(), vec!["security".to_owned()]),
        ]);
        let custom = BTreeMap::from([("notes".to_owned(), "Review\nsecurity".to_owned())]);
        assert_eq!(
            v2_answers(&form, &answers, &custom),
            json!({"color": "red", "notes": "Review\nsecurity", "checks": ["security"]})
        );
    }

    #[test]
    fn a_custom_choice_sends_the_written_text() {
        let questions = parse(&json!({"questions": [
            {"id": "pick", "prompt": "Pick", "multiSelect": false, "allowCustom": true,
             "options": [{"id": "yes", "label": "Yes"}]},
        ]}));
        let answers = BTreeMap::from([("pick".to_owned(), vec![CUSTOM_OPTION_ID.to_owned()])]);
        let custom = BTreeMap::from([("pick".to_owned(), "my own".to_owned())]);
        assert_eq!(
            v2_answers(&questions, &answers, &custom),
            json!({"pick": "my own"})
        );
    }
}

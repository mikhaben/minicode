use std::collections::{BTreeMap, HashSet};

use serde_json::{Map, Value, json};

use minicode_harness::shared::questions;
use minicode_protocol::sessions::UserQuestion;

pub(crate) const ASK_USER_QUESTION: &str = "AskUserQuestion";

pub(crate) const SKIPPED_MESSAGE: &str = "User cancelled tool execution.";

pub(crate) fn parse(input: &Value) -> Result<Vec<UserQuestion>, String> {
    let mut parsed = questions::parse(input);
    let Some(raw) =
        questions::raw_questions(input).filter(|raw| !raw.is_empty() && raw.len() == parsed.len())
    else {
        return Err("Claude Code sent unsupported questions. The request was declined.".into());
    };
    let mut keys = HashSet::new();
    for (question, original) in parsed.iter_mut().zip(raw) {
        question.allow_custom = true;
        if let Some(prompt) = ["question", "prompt", "text", "header"]
            .iter()
            .find_map(|key| {
                original
                    .get(*key)
                    .and_then(Value::as_str)
                    .filter(|text| !text.trim().is_empty())
            })
        {
            question.prompt = prompt.to_owned();
        }
        if !keys.insert(question.prompt.clone()) {
            return Err("Claude Code sent duplicate question text. Its answers object cannot represent separate answers; the request was declined.".into());
        }
    }
    Ok(parsed)
}

pub(crate) use questions::title;

pub(crate) fn allow_input(
    input: &Value,
    answers: &BTreeMap<String, Vec<String>>,
    custom: &BTreeMap<String, String>,
) -> Result<Value, String> {
    let mut answered = Map::new();
    for question in parse(input)? {
        let labels = questions::selected_labels(&question, answers, custom);
        let Some(first) = labels.first() else {
            continue;
        };
        let text = if question.multi_select {
            labels.join(", ")
        } else {
            first.clone()
        };
        answered.insert(question.prompt, Value::String(text));
    }
    Ok(json!({
        "questions": input.get("questions").cloned().unwrap_or(Value::Null),
        "answers": answered,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_are_found_at_the_top_nested_or_as_a_bare_list() {
        let list = json!([{"question": "  Pick one  ", "options": [{"label": "A"}]}]);
        for input in [
            json!({"questions": list}),
            json!({"input": {"questions": list}}),
            json!({"params": {"questions": list}}),
            json!({"question": {"questions": list}}),
            json!({"questions": "not a list", "input": {"questions": list}}),
            list.clone(),
        ] {
            let parsed = parse(&input).expect("questions");
            assert_eq!(parsed.len(), 1, "{input}");
            assert_eq!(parsed[0].prompt, "  Pick one  ", "{input}");
            assert!(parsed[0].allow_custom, "{input}");
        }
        for input in [
            json!({"questions": []}),
            json!({"other": list}),
            json!({"input": list}),
        ] {
            assert!(parse(&input).is_err(), "{input}");
        }
    }

    #[test]
    fn the_title_is_the_first_header_then_its_prompt_then_question() {
        let asked = |input: Value| minicode_harness::shared::questions::parse(&input);
        assert_eq!(title(&[]), "Question");
        assert_eq!(
            title(&asked(
                json!([{"question": "Pick", "header": "Head"}, {"question": "Second"}])
            )),
            "Head"
        );
        assert_eq!(title(&asked(json!([{"question": "Pick"}]))), "Pick");
        assert_eq!(
            title(&asked(json!([{"question": "Pick", "header": "  "}]))),
            "Pick"
        );
    }

    #[test]
    fn a_multi_select_answer_sends_every_pick_and_the_written_words_in_order() {
        let input = json!({"questions": [{"question": "Which layers?", "multiSelect": true,
            "options": [{"label": "Backend"}, {"label": "Desktop"}, {"label": "Phone"}]}]});
        let parsed = parse(&input).unwrap();
        assert!(parsed[0].multi_select);
        let id = parsed[0].id.clone();
        let pick = |label: &str| {
            parsed[0]
                .options
                .iter()
                .find(|option| option.label == label)
                .unwrap()
                .id
                .clone()
        };
        let answers = [(
            id.clone(),
            vec![
                pick("Phone"),
                pick("Backend"),
                questions::CUSTOM_OPTION_ID.to_owned(),
            ],
        )]
        .into();
        let written = [(id, " Not the widget ".into())].into();
        assert_eq!(
            allow_input(&input, &answers, &written).unwrap()["answers"],
            json!({"Which layers?": "Phone, Backend, Not the widget"})
        );
    }

    #[test]
    fn native_questions_always_offer_free_text_and_deliver_it() {
        for flags in [
            json!({}),
            json!({"allowCustom": false}),
            json!({"custom": false}),
        ] {
            let mut question = json!({"question": "Language?", "options": [{"label": "Other"}]});
            question
                .as_object_mut()
                .unwrap()
                .extend(flags.as_object().unwrap().clone());
            let input = json!({"questions": [question]});
            let parsed = parse(&input).unwrap();
            assert!(parsed[0].allow_custom, "{input}");
            let written = [(parsed[0].id.clone(), "Rust".into())].into();
            for answers in [
                BTreeMap::new(),
                [(parsed[0].id.clone(), vec!["Other".into()])].into(),
            ] {
                assert_eq!(
                    allow_input(&input, &answers, &written).unwrap()["answers"],
                    json!({"Language?": "Rust"})
                );
            }
        }
    }

    #[test]
    fn lenient_questions_keep_unique_ids_and_custom_choices() {
        let questions = json!([
            {"id": "x", "question": " Pick ", "options": [" ", "Yes", "Other", "Yes"]},
            {"id": "x", "prompt": " Next ", "options": [{"label": "  "}, {"label": " No "}]}
        ]);
        for input in [
            questions.clone(),
            json!({"questions": questions}),
            json!({"input": {"questions": questions}}),
            json!({"params": {"questions": questions}}),
            json!({"question": {"questions": questions}}),
        ] {
            let parsed = parse(&input).unwrap();
            assert_eq!(parsed.len(), 2, "{input}");
            assert_eq!(parsed[0].id, "x");
            assert_eq!(parsed[1].id, "x:2");
            assert_eq!(parsed[0].prompt, " Pick ");
            assert!(parsed[0].allow_custom);
            assert!(parsed[1].allow_custom);
            assert_eq!(
                parsed[0]
                    .options
                    .iter()
                    .map(|o| o.id.as_str())
                    .collect::<Vec<_>>(),
                ["Yes", "Other", "Yes:2"]
            );
            assert_eq!(parsed[1].options[0].label, "No");
            let answers = BTreeMap::from([("x".to_owned(), vec!["Other".to_owned()])]);
            let custom = BTreeMap::from([("x".to_owned(), " my own ".to_owned())]);
            assert_eq!(
                questions::selected_labels(&parsed[0], &answers, &custom),
                ["my own"]
            );
        }
    }
}

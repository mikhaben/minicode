use std::collections::HashSet;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::protocol::str_field;
use minicode_harness::api::UserQuestionReply;
use minicode_protocol::sessions::{UserQuestion, UserQuestionOption};

use minicode_harness::shared::questions;

pub(crate) fn parse(params: &Value) -> Result<Vec<UserQuestion>, String> {
    let Some(raw) = params
        .get("questions")
        .and_then(Value::as_array)
        .filter(|raw| !raw.is_empty())
    else {
        return Err("Codex sent an unsupported user-input request.".into());
    };
    if raw
        .iter()
        .any(|question| question.get("isSecret") == Some(&Value::Bool(true)))
    {
        return Err(
            "Codex requested secret input. Minicode cannot collect secret answers securely.".into(),
        );
    }
    let questions = raw
        .iter()
        .map(question)
        .collect::<Option<Vec<UserQuestion>>>()
        .ok_or_else(|| "Codex sent an unsupported user-input question.".to_owned())?;
    let ids: HashSet<&str> = questions.iter().map(|q| q.id.as_str()).collect();
    if ids.len() != questions.len() {
        return Err("Codex sent duplicate user-input question IDs.".into());
    }
    Ok(questions)
}

fn question(item: &Value) -> Option<UserQuestion> {
    let id = item.get("id")?.as_str()?;
    if id.trim().is_empty() || id != id.trim() {
        return None;
    }
    let prompt = str_field(item, "question")?.trim().to_owned();
    let options = match item.get("options") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(options)) => options_of(options)?,
        Some(_) => return None,
    };
    let allow_custom = item.get("isOther") == Some(&Value::Bool(true)) || options.is_empty();
    let header = str_field(item, "header")
        .or_else(|| str_field(item, "title"))
        .map(|header| header.trim().to_owned());
    Some(UserQuestion {
        id: id.to_owned(),
        header,
        prompt,
        multi_select: item.get("multiSelect") == Some(&Value::Bool(true)),
        allow_custom,
        options,
    })
}

fn options_of(raw: &[Value]) -> Option<Vec<UserQuestionOption>> {
    let mut used = HashSet::new();
    raw.iter()
        .map(|option| {
            let label = str_field(option, "label")?.trim().to_owned();
            let mut id = label.clone();
            let mut n = 2;
            while !used.insert(id.clone()) {
                id = format!("{label}:{n}");
                n += 1;
            }
            Some(UserQuestionOption {
                id,
                description: str_field(option, "description").map(|d| d.trim().to_owned()),
                label,
            })
        })
        .collect()
}

pub(crate) use minicode_harness::shared::questions::title;

pub(crate) fn blocking(params: &Value) -> bool {
    params.get("isBlocking") != Some(&Value::Bool(false))
}

pub(crate) fn auto_resolve(params: &Value) -> Option<Duration> {
    params
        .get("autoResolutionMs")
        .and_then(Value::as_u64)
        .map(Duration::from_millis)
}

pub(crate) fn response(questions: &[UserQuestion], reply: &UserQuestionReply) -> Value {
    let UserQuestionReply::Answered { answers, custom } = reply else {
        return skipped();
    };
    let mut by_id = Map::new();
    for question in questions {
        let labels = if question.allow_custom {
            questions::selected_labels(question, answers, custom)
        } else {
            answers
                .get(&question.id)
                .into_iter()
                .flatten()
                .filter_map(|id| {
                    question
                        .options
                        .iter()
                        .find(|option| option.id == *id)
                        .map(|option| option.label.clone())
                })
                .collect()
        };
        if !labels.is_empty() {
            by_id.insert(question.id.clone(), json!({"answers": labels}));
        }
    }
    json!({"answers": by_id})
}

pub(crate) fn skipped() -> Value {
    json!({"answers": {}})
}

#[cfg(test)]
mod tests {
    use super::*;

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
    use minicode_harness::shared::questions::CUSTOM_OPTION_ID;
    use std::collections::BTreeMap;

    #[test]
    fn other_labels_obey_the_native_question_free_text_flag() {
        for allow_custom in [false, true] {
            let questions = parse(
                &json!({"questions": [{"id": "q", "question": "Language?", "isOther": allow_custom,
                "options": [{"label": "Other"}]}]}),
            )
            .unwrap();
            assert_eq!(questions[0].allow_custom, allow_custom);
            let actual: Vec<_> = [BTreeMap::new(), [("q".into(), "Rust".into())].into()]
                .into_iter()
                .map(|custom| {
                    response(
                        &questions,
                        &UserQuestionReply::Answered {
                            answers: [("q".into(), vec!["Other".into()])].into(),
                            custom,
                        },
                    )
                })
                .collect();
            let expected = if allow_custom {
                vec![
                    json!({"answers": {}}),
                    json!({"answers": {"q": {"answers": ["Rust"]}}}),
                ]
            } else {
                vec![json!({"answers": {"q": {"answers": ["Other"]}}}); 2]
            };
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn question_replies_preserve_long_unicode_native_ids() {
        let id = "界🙂\"quoted\":?!".repeat(60);
        let questions = parse(&json!({"questions": [{"id": id, "question": "Choose\ncarefully", "options": [{"label": "Yes"}]}]})).unwrap();
        assert_eq!(questions[0].id, id);
        let reply = UserQuestionReply::Answered {
            answers: [(id.clone(), vec!["Yes".into()])].into(),
            custom: BTreeMap::new(),
        };
        assert_eq!(
            response(&questions, &reply),
            json!({"answers": {(id): {"answers": ["Yes"]}}})
        );
    }

    #[test]
    fn selected_labels_and_free_text_go_back_under_the_provider_ids() {
        let questions = parse(&json!({"questions": [
            {"id": "scope", "question": "Which scope?", "isOther": true, "options": [{"label": "Workspace"}]},
            {"id": "reason", "question": "Why?", "isOther": false, "options": null},
            {"id": "skipped", "question": "Anything else?", "options": null},
        ]}))
        .expect("questions");
        let reply = UserQuestionReply::Answered {
            answers: [("scope".to_owned(), vec![CUSTOM_OPTION_ID.to_owned()])].into(),
            custom: [
                ("scope".to_owned(), "Selected folder".to_owned()),
                ("reason".to_owned(), "Read docs".to_owned()),
            ]
            .into(),
        };
        assert_eq!(
            response(&questions, &reply),
            json!({"answers": {
                "scope": {"answers": ["Selected folder"]},
                "reason": {"answers": ["Read docs"]},
            }})
        );
        assert_eq!(
            response(&questions, &UserQuestionReply::Skipped),
            json!({"answers": {}})
        );
    }

    #[test]
    fn a_closed_question_takes_no_free_text() {
        let questions = parse(&json!({"questions": [
            {"id": "q", "question": "Continue?", "isOther": false, "options": [{"label": "Yes"}, {"label": "No"}]},
        ]}))
        .expect("questions");
        assert!(!questions[0].allow_custom);
        let reply = UserQuestionReply::Answered {
            answers: [("q".to_owned(), vec!["No".to_owned()])].into(),
            custom: BTreeMap::new(),
        };
        assert_eq!(
            response(&questions, &reply),
            json!({"answers": {"q": {"answers": ["No"]}}})
        );
        assert_eq!(title(&questions), "Continue?");
    }

    #[test]
    fn unsupported_input_is_refused() {
        for bad in [
            json!({"questions": []}),
            json!({"questions": [{"question": "Missing ID"}]}),
            json!({"questions": [{"id": "a", "question": "One"}, {"id": "a", "question": "Two"}]}),
            json!({"questions": [{"id": " key ", "question": "Invalid ID"}]}),
            json!({"questions": [{"id": "q", "question": "Malformed choices", "options": {}}]}),
            json!({"questions": [{"id": "q", "question": "Missing choice label", "options": [{}]}]}),
            json!({"questions": [{"id": "q", "question": "Secret", "isSecret": true}]}),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse(&json!({"questions": [{"id": "q", "question": "Secret", "isSecret": true}]})),
            Err(
                "Codex requested secret input. Minicode cannot collect secret answers securely."
                    .into()
            )
        );
    }
}

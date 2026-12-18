use minicode_app_client::rules::questions::{CUSTOM_OPTION_ID, display_options};
use minicode_protocol::sessions::UserQuestion;

fn question(allow_custom: bool, labels: &[&str]) -> UserQuestion {
    serde_json::from_value(serde_json::json!({
        "id": "spacing", "prompt": "Which spacing?", "multiSelect": false,
        "allowCustom": allow_custom,
        "options": labels.iter().enumerate()
            .map(|(index, label)| serde_json::json!({ "id": format!("o{index}"), "label": label }))
            .collect::<Vec<_>>(),
    }))
    .expect("a question")
}

fn labels(question: &UserQuestion) -> Vec<String> {
    display_options(question)
        .into_iter()
        .map(|option| option.label)
        .collect()
}

#[test]
fn a_question_that_takes_a_written_answer_ends_its_options_with_other() {
    let shown = display_options(&question(true, &["Compact", "Comfortable"]));
    assert_eq!(
        shown.last().map(|option| option.id.as_str()),
        Some(CUSTOM_OPTION_ID)
    );
    assert_eq!(
        labels(&question(true, &["Compact", "Comfortable"])),
        ["Compact", "Comfortable", "Other"]
    );
}

#[test]
fn other_is_not_added_twice_nor_to_a_closed_or_option_less_question() {
    assert_eq!(
        labels(&question(true, &["Small", " other "])),
        ["Small", " other "]
    );
    assert_eq!(labels(&question(false, &["Small"])), ["Small"]);
    assert!(
        labels(&question(true, &[])).is_empty(),
        "a written-only question shows its field alone"
    );
}

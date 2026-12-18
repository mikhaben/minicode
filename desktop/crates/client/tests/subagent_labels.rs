use minicode_app_client::rules::native_agents::{
    native_interaction_label, native_interaction_request,
};
use minicode_app_client::rules::requests::TurnRequest;
use minicode_app_client::rules::subagents::{agent_runtime_label, subagent_model_name};
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{AgentModel, NativeInteraction};
use serde_json::json;

fn catalog() -> Vec<AgentModel> {
    serde_json::from_value(json!([
        { "id": "claude:haiku-4-5", "harness": "claude", "name": "Haiku 4.5", "nativeId": "claude-haiku-4-5", "settings": [] }
    ]))
    .expect("a synthetic catalog")
}

#[test]
fn a_runs_model_reads_as_the_catalog_names_it_else_as_claudes_family_and_version() {
    let models = catalog();
    let name = |model: Option<&str>, models: &[AgentModel]| subagent_model_name(model, models);
    assert_eq!(
        name(Some("claude-haiku-4-5"), &models).as_deref(),
        Some("Haiku 4.5")
    );
    assert_eq!(
        name(Some("claude:haiku-4-5"), &models).as_deref(),
        Some("Haiku 4.5")
    );
    assert_eq!(
        name(Some("custom-model-v2"), &models).as_deref(),
        Some("custom-model-v2")
    );
    for unnamed in [
        None,
        Some(""),
        Some(" "),
        Some("auto"),
        Some("inherit"),
        Some("Default"),
    ] {
        assert_eq!(name(unnamed, &models), None, "{unnamed:?} has no name");
    }
    assert_eq!(
        name(Some("claude-opus-5-5"), &[]).as_deref(),
        Some("Opus 5.5")
    );
    assert_eq!(
        name(Some("claude-haiku-4-5-20251001"), &[]).as_deref(),
        Some("Haiku 4.5"),
        "a date part is not a version"
    );
    assert_eq!(
        name(Some("claude-opus-5-5[1m]"), &[]).as_deref(),
        Some("Opus 5.5")
    );
    assert_eq!(
        name(Some("claude-fable-5"), &[]).as_deref(),
        Some("Fable 5")
    );
    assert_eq!(
        name(Some("claude-next"), &[]).as_deref(),
        Some("claude-next")
    );
}

#[test]
fn an_approval_reads_as_its_command_and_a_question_as_its_title() {
    let interaction: NativeInteraction = serde_json::from_value(json!({
        "requestId": "r1", "kind": "approval", "title": "Find *.md", "command": "find . -name '*.md'", "executionId": "e1"
    }))
    .expect("a synthetic interaction");
    assert_eq!(
        native_interaction_label(&interaction),
        "find . -name '*.md'"
    );
    let untitled = NativeInteraction {
        command: None,
        title: "Shell".into(),
        ..interaction.clone()
    };
    assert_eq!(native_interaction_label(&untitled), "Shell");
    let question = NativeInteraction {
        kind: minicode_protocol::sessions::NativeInteractionKind::Question,
        ..interaction
    };
    assert_eq!(native_interaction_label(&question), "Find *.md");
}

#[test]
fn a_runtime_label_names_harness_model_and_effort_as_the_catalog_words_them() {
    let models: Vec<AgentModel> = serde_json::from_value(json!([
        { "id": "claude:opus", "harness": "claude", "name": "Claude Opus 5.5", "nativeId": "claude-opus-5-5",
            "settings": [{ "id": "effort", "label": "Effort", "kind": "select", "value": "high",
                "options": [{ "value": "xhigh", "label": "Extra high" }] }] }
    ]))
    .expect("a synthetic catalog");
    let claude = HarnessId::new("claude");
    assert_eq!(
        agent_runtime_label(&claude, Some("claude-opus-5-5"), Some("xhigh"), &models),
        "Claude Code \u{b7} Opus 5.5 \u{b7} Extra high",
        "a known Claude model drops its family word and the effort reads as its option"
    );
    assert_eq!(
        agent_runtime_label(
            &HarnessId::new("codex"),
            Some("gpt-6"),
            Some("high"),
            &models
        ),
        "Codex \u{b7} gpt-6 \u{b7} high",
        "outside the catalog the model and effort read as sent"
    );
    assert_eq!(
        agent_runtime_label(&claude, Some("inherit"), Some("high"), &models),
        "Claude Code",
        "an unspecified model leaves only the harness, as React's label does"
    );
}

#[test]
fn a_native_interaction_becomes_the_request_the_cards_draw() {
    let approval: NativeInteraction = serde_json::from_value(json!({
        "requestId": "r1", "kind": "approval", "title": "Shell", "command": "rm -rf build", "executionId": "e1"
    }))
    .expect("a synthetic approval");
    match native_interaction_request(&approval) {
        Some(TurnRequest::Approval(request)) => {
            assert_eq!(request.request_id.0, "r1");
            assert_eq!(request.command.as_deref(), Some("rm -rf build"));
            assert_eq!(request.run_id, None);
        }
        other => panic!("an approval becomes an approval request: {other:?}"),
    }
    let question: NativeInteraction = serde_json::from_value(json!({
        "requestId": "q1", "kind": "question", "title": "Which branch?", "executionId": "e1",
        "questions": [{ "id": "branch", "prompt": "Which branch?", "multiSelect": false, "allowCustom": true,
            "options": [{ "id": "main", "label": "main" }] }]
    }))
    .expect("a synthetic question");
    match native_interaction_request(&question) {
        Some(TurnRequest::Question { run_id, question }) => {
            assert_eq!(run_id, None);
            assert_eq!(question.title.as_deref(), Some("Which branch?"));
            assert_eq!(question.questions.len(), 1, "its questions travel with it");
        }
        other => panic!("a question becomes a question request: {other:?}"),
    }
    let unknown = NativeInteraction {
        kind: minicode_protocol::sessions::NativeInteractionKind::Unknown,
        ..approval
    };
    assert_eq!(native_interaction_request(&unknown), None);
}

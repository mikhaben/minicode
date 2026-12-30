use minicode_harness::api::{
    Admission, Continuity, FreshReason, HarnessSignal, OpenRequest, ResumeRef,
};
use minicode_integrations::antigravity;

use super::antigravity::{Lab, MODEL, new_lab, open_run, text};
use super::{model_config, prompt};

fn forked_request(lab: &Lab, name: &str, scenario: &str, source: &str) -> OpenRequest {
    OpenRequest {
        fork_from: Some(ResumeRef(source.into())),
        ..lab.request(name, scenario, model_config(MODEL))
    }
}

#[tokio::test]
async fn a_native_fork_resumes_forks_closes_source_and_prompts_the_fork() {
    let lab = new_lab();
    let mut run = open_run(forked_request(
        &lab,
        "fork-resume",
        "54-fork-resume",
        "agy_src",
    ))
    .await
    .expect("open native fork");
    assert_eq!(run.continuity, Continuity::Resumed);
    assert_eq!(run.turn("Continue please").await, Admission::Accepted);
    let signals = run.settled().await;
    assert!(
        matches!(&signals[0], HarnessSignal::Bound { resume, .. } if resume.0 == "agy_fork"),
        "{signals:#?}"
    );
    assert_eq!(text(&signals), "Continued from fork.");
    run.close().await;
    let frames = lab.stdin("fork-resume");
    let methods: Vec<&str> = frames
        .iter()
        .filter_map(|frame| frame.get("method").and_then(|value| value.as_str()))
        .collect();
    let resume_pos = methods
        .iter()
        .position(|method| *method == "session/resume")
        .expect("session/resume must run before session/fork");
    let fork_pos = methods
        .iter()
        .position(|method| *method == "session/fork")
        .expect("session/fork must run after session/resume");
    assert!(resume_pos < fork_pos, "{methods:?}");
    assert!(!methods.contains(&"session/new"), "{methods:?}");
    assert!(
        frames.iter().any(|frame| {
            frame.get("method").and_then(|m| m.as_str()) == Some("session/close")
                && frame
                    .pointer("/params/sessionId")
                    .and_then(|id| id.as_str())
                    == Some("agy_src")
        }),
        "source session must be closed after resume+fork: {frames:#?}"
    );
}

#[tokio::test]
async fn a_fork_closes_resumed_source_and_falls_back_when_session_fork_fails() {
    let lab = new_lab();
    let mut run = open_run(forked_request(
        &lab,
        "fork-after-resume-error",
        "55-fork-after-resume-error",
        "agy_src",
    ))
    .await
    .expect("open fallback after fork error");
    assert_eq!(
        run.continuity,
        Continuity::Fresh {
            reason: FreshReason::ConversationMissing
        }
    );
    assert_eq!(run.turn("Continue please").await, Admission::Accepted);
    let signals = run.settled().await;
    assert!(
        matches!(&signals[0], HarnessSignal::Bound { resume, .. } if resume.0 == "agy_fresh_after_err"),
        "{signals:#?}"
    );
    assert_eq!(text(&signals), "Recovered after fork error.");
    run.close().await;
    let frames = lab.stdin("fork-after-resume-error");
    assert!(
        frames.iter().any(|frame| {
            frame.get("method").and_then(|m| m.as_str()) == Some("session/close")
                && frame
                    .pointer("/params/sessionId")
                    .and_then(|id| id.as_str())
                    == Some("agy_src")
        }),
        "source session must still be closed when session/fork fails: {frames:#?}"
    );
}

#[tokio::test]
async fn a_fork_falls_back_to_a_fresh_session_when_fork_or_resume_is_not_advertised() {
    let lab = new_lab();
    let mut run = open_run(forked_request(
        &lab,
        "fork-unsupported",
        "56-fork-unsupported",
        "agy_src",
    ))
    .await
    .expect("open fallback fresh session");
    assert_eq!(
        run.continuity,
        Continuity::Fresh {
            reason: FreshReason::ResumeFailed
        }
    );
    assert_eq!(run.turn("Continue please").await, Admission::Accepted);
    let signals = run.settled().await;
    assert!(
        matches!(&signals[0], HarnessSignal::Bound { resume, .. } if resume.0 == "agy_fresh"),
        "{signals:#?}"
    );
    assert_eq!(text(&signals), "Fresh fallback.");
    run.close().await;
    let frames = lab.stdin("fork-unsupported");
    let methods: Vec<&str> = frames
        .iter()
        .filter_map(|frame| frame.get("method").and_then(|value| value.as_str()))
        .collect();
    assert!(!methods.contains(&"session/fork"), "{methods:?}");
    assert!(!methods.contains(&"session/resume"), "{methods:?}");
    assert!(methods.contains(&"session/new"), "{methods:?}");

    let no_resume_scenario = lab.path("fork-no-resume.jsonl");
    std::fs::write(
        &no_resume_scenario,
        [
            r#"{"expect_args_contain": ["acp"]}"#,
            r#"{"expect_stdin": {"jsonrpc": "2.0", "method": "initialize"}}"#,
            r#"{"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"protocolVersion": 1, "agentInfo": {"name": "Antigravity ACP Server"}, "agentCapabilities": {"loadSession": true, "promptCapabilities": {"image": true}, "sessionCapabilities": {"fork": {}}}, "authMethods": [{"id": "oauth-personal", "name": "Log in with Google"}]}}}"#,
            r#"{"expect_stdin": {"method": "session/new"}}"#,
            r#"{"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"sessionId": "agy_no_resume", "configOptions": [{"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "gemini-3.5-pro", "options": [{"value": "gemini-3.5-pro", "name": "Gemini 3.5 Pro"}]}, {"id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{"value": "default", "name": "Default"}]}]}}}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    let run = open_run(OpenRequest {
        fork_from: Some(ResumeRef("agy_src".into())),
        ..lab.request_at("fork-no-resume", &no_resume_scenario, model_config(MODEL))
    })
    .await
    .expect("open fallback when resume capability is absent");
    assert_eq!(
        run.continuity,
        Continuity::Fresh {
            reason: FreshReason::ResumeFailed
        }
    );
    run.close().await;
    let frames = lab.stdin("fork-no-resume");
    let methods: Vec<&str> = frames
        .iter()
        .filter_map(|frame| frame.get("method").and_then(|value| value.as_str()))
        .collect();
    assert!(!methods.contains(&"session/fork"), "{methods:?}");
    assert!(!methods.contains(&"session/resume"), "{methods:?}");
    assert!(methods.contains(&"session/new"), "{methods:?}");
}

#[tokio::test]
async fn a_fork_falls_back_to_a_fresh_session_when_resume_errors() {
    let lab = new_lab();
    let mut run = open_run(forked_request(
        &lab,
        "fork-error",
        "57-fork-error-fallback",
        "agy_src",
    ))
    .await
    .expect("open fallback after error");
    assert_eq!(
        run.continuity,
        Continuity::Fresh {
            reason: FreshReason::ConversationMissing
        }
    );
    assert_eq!(run.turn("Continue please").await, Admission::Accepted);
    let signals = run.settled().await;
    assert!(
        matches!(&signals[0], HarnessSignal::Bound { resume, .. } if resume.0 == "agy_fresh2"),
        "{signals:#?}"
    );
    assert_eq!(text(&signals), "Recovered fresh.");
    run.close().await;
    let frames = lab.stdin("fork-error");
    let methods: Vec<&str> = frames
        .iter()
        .filter_map(|frame| frame.get("method").and_then(|value| value.as_str()))
        .collect();
    assert!(methods.contains(&"session/resume"), "{methods:?}");
    assert!(!methods.contains(&"session/fork"), "{methods:?}");
    assert!(methods.contains(&"session/new"), "{methods:?}");
}

#[tokio::test]
async fn a_fork_rejects_a_server_returning_the_source_session_id() {
    let lab = new_lab();
    let mut run = open_run(forked_request(
        &lab,
        "fork-same-id",
        "58-fork-same-id-rejected",
        "agy_src",
    ))
    .await
    .expect("open fallback when same id returned");
    assert_eq!(
        run.continuity,
        Continuity::Fresh {
            reason: FreshReason::ConversationMissing
        }
    );
    assert_eq!(run.turn("Continue please").await, Admission::Accepted);
    let signals = run.settled().await;
    assert!(
        matches!(&signals[0], HarnessSignal::Bound { resume, .. } if resume.0 == "agy_safe"),
        "{signals:#?}"
    );
    assert_eq!(text(&signals), "Safe fresh.");
    run.close().await;
    let frames = lab.stdin("fork-same-id");
    assert!(
        frames.iter().any(|frame| {
            frame.get("method").and_then(|m| m.as_str()) == Some("session/close")
                && frame
                    .pointer("/params/sessionId")
                    .and_then(|id| id.as_str())
                    == Some("agy_src")
        }),
        "source session must be closed after same-id rejection: {frames:#?}"
    );
}

#[tokio::test]
async fn a_poisoned_conversation_is_never_forked_natively() {
    let lab = new_lab();
    let harness = antigravity::harness();
    let poison_scenario = lab.path("poison-first.jsonl");
    std::fs::write(
        &poison_scenario,
        [
            r#"{"expect_args_contain": ["acp"]}"#,
            r#"{"expect_stdin": {"jsonrpc": "2.0", "method": "initialize"}}"#,
            r#"{"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"protocolVersion": 1, "agentInfo": {"name": "Antigravity ACP Server"}, "agentCapabilities": {"loadSession": true, "promptCapabilities": {"image": true}, "sessionCapabilities": {"resume": {}, "close": {}, "fork": {}}}, "authMethods": [{"id": "oauth-personal", "name": "Log in with Google"}]}}}"#,
            r#"{"expect_stdin": {"method": "session/new"}}"#,
            r#"{"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"sessionId": "agy_poisoned", "configOptions": [{"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "gemini-3.5-pro", "options": [{"value": "gemini-3.5-pro", "name": "Gemini 3.5 Pro"}]}, {"id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{"value": "default", "name": "Default"}]}]}}}"#,
            r#"{"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_poisoned"}}}"#,
            r#"{"respond": {"jsonrpc": "2.0", "id": "$id", "error": {"code": -32603, "message": "INVALID_ARGUMENT (code 400): Corrupted thought signature"}}}"#,
            r#"{"expect_stdin": {"method": "session/close", "params": {"sessionId": "agy_poisoned"}}}"#,
            r#"{"respond": {"jsonrpc": "2.0", "id": "$id", "result": {}}}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    let opened = harness
        .open(lab.request_at("poison-1", &poison_scenario, model_config(MODEL)))
        .await
        .expect("open poisoned session");
    let admission = opened
        .session
        .submit(prompt("Trigger poison", model_config(MODEL)))
        .await;
    assert!(
        matches!(admission, Admission::Rejected { .. }),
        "{admission:?}"
    );
    opened.session.close().await;

    let fresh_scenario = lab.path("poison-fork.jsonl");
    std::fs::write(
        &fresh_scenario,
        [
            r#"{"expect_args_contain": ["acp"]}"#,
            r#"{"expect_stdin": {"jsonrpc": "2.0", "method": "initialize"}}"#,
            r#"{"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"protocolVersion": 1, "agentInfo": {"name": "Antigravity ACP Server"}, "agentCapabilities": {"loadSession": true, "promptCapabilities": {"image": true}, "sessionCapabilities": {"resume": {}, "close": {}, "fork": {}}}, "authMethods": [{"id": "oauth-personal", "name": "Log in with Google"}]}}}"#,
            r#"{"expect_stdin": {"method": "session/new"}}"#,
            r#"{"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"sessionId": "agy_clean", "configOptions": [{"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "gemini-3.5-pro", "options": [{"value": "gemini-3.5-pro", "name": "Gemini 3.5 Pro"}]}, {"id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{"value": "default", "name": "Default"}]}]}}}"#,
            r#"{"expect_stdin": {"method": "session/close", "params": {"sessionId": "agy_clean"}}}"#,
            r#"{"respond": {"jsonrpc": "2.0", "id": "$id", "result": {}}}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    let opened = harness
        .open(OpenRequest {
            fork_from: Some(ResumeRef("agy_poisoned".into())),
            ..lab.request_at("poison-fork", &fresh_scenario, model_config(MODEL))
        })
        .await
        .expect("poisoned fork falls back to fresh");
    assert_eq!(
        opened.continuity,
        Continuity::Fresh {
            reason: FreshReason::ConversationMissing
        }
    );
    opened.session.close().await;
    let frames = lab.stdin("poison-fork");
    let methods: Vec<&str> = frames
        .iter()
        .filter_map(|frame| frame.get("method").and_then(|value| value.as_str()))
        .collect();
    assert!(!methods.contains(&"session/fork"), "{methods:?}");
    assert!(!methods.contains(&"session/resume"), "{methods:?}");
    assert!(methods.contains(&"session/new"), "{methods:?}");
}

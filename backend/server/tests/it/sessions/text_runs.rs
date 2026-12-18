use std::time::Duration;

use minicode_harness::api::{
    Admission, HarnessEvent, HarnessSignal, TextRunRequest, TextRunSignal, TextRunSpec, TurnOutcome,
};
use minicode_protocol::Method;
use minicode_protocol::sessions::SessionStatus;
use minicode_testkit::{Call, ScriptStep, ScriptedHarness, TextStep};
use serde_json::json;

use super::Engine;

fn spec() -> TextRunSpec {
    TextRunSpec {
        timeout: Duration::from_secs(45),
        threads: true,
        default_model: Some("claude-haiku-4-5".to_owned()),
        borrowable: true,
        model_pick: None,
    }
}

fn turn() -> Vec<ScriptStep> {
    vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }),
    ]
}

fn answer(text: &str) -> Vec<TextStep> {
    vec![
        TextStep::Emit(TextRunSignal::Event(HarnessEvent::MessageDelta {
            text: text.into(),
        })),
        TextStep::Return(Ok(text.to_owned())),
    ]
}

fn text_runs(calls: &[Call]) -> Vec<&TextRunRequest> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::TextRun(request) => Some(request),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_first_turn_is_named_by_its_harness_and_a_refresh_names_it_again() {
    let named = r#"{"title":"Fix login redirect","workItem":null}"#;
    let three_turns = [turn(), turn(), turn()].concat();
    let engine =
        Engine::start(ScriptedHarness::new(three_turns).with_text_runs(spec(), answer(named)))
            .await;
    let session = engine.create("create-1").await;
    engine
        .send(&session, "send-1", "Fix the login redirect bug")
        .await
        .unwrap();
    engine
        .until(&session, "the generated title", |value| {
            value.session.title == "claude · Fix login redirect"
        })
        .await;
    let calls = engine.harness.calls();
    let [title] = text_runs(&calls)[..] else {
        panic!("one title run: {calls:#?}");
    };
    assert!(
        title.prompt.contains("title and workItem")
            && title
                .prompt
                .ends_with("User message:\nFix the login redirect bug"),
        "{}",
        title.prompt
    );
    assert_eq!(title.timeout, Duration::from_secs(45));
    assert_eq!(title.cwd.to_string_lossy(), engine.fixture.project.cwd);

    engine
        .until(&session, "the first turn to end", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    engine
        .send(&session, "send-2", "And the logout")
        .await
        .unwrap();
    engine
        .until(&session, "the second turn to end", |value| {
            value.status == SessionStatus::Idle && value.session.blocks.len() == 2
        })
        .await;
    assert_eq!(text_runs(&engine.harness.calls()).len(), 1);
    let params = json!({ "sessionId": session, "text": "Event: CI failed", "refreshTitle": true });
    engine
        .command(
            minicode_protocol::sessions::SessionsSend::NAME,
            "send-3",
            params,
        )
        .await
        .unwrap();
    let calls = engine
        .calls_until("the refreshed title run", |calls| {
            text_runs(calls).len() == 2
        })
        .await;
    assert!(
        text_runs(&calls)[1]
            .prompt
            .ends_with("User message:\nEvent: CI failed")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn text_runs_on_all_four_composed_harnesses_stream_folded_views() {
    use crate::flow::command;
    use crate::support::{daemon::Daemon, fake::Fake};
    use minicode_client::Step;
    use minicode_protocol::text_runs::{TextRun, TextRunRef, TextRunStatus, TextRunTopic};

    let claude = Fake::claude(&[]).with_text_runs(&["claude/27-isolated-text.jsonl"]);
    let codex = Fake::new("codex", &[]).with_text_runs(&["codex/20-text-run.jsonl"]);
    let opencode = Fake::new("opencode", &[]).with_text_runs(&["opencode/v2/08-isolated.jsonl"]);
    let pi = Fake::new("pi", &[]).with_text_runs(&["pi/text-run.jsonl"]);
    let mut options = Fake::options_all(&[&claude, &codex, &opencode, &pi]);
    options
        .env
        .push(("MINICODE_FAKE_VERSION_OPENCODE".into(), "2.0.22".into()));
    let mut daemon = Daemon::start(options);
    let client = daemon.connect().await;
    let cwd = daemon.sandbox().root().join("project");
    std::fs::create_dir(&cwd).unwrap();
    opencode.fill_text_run_cwd(1, &cwd);
    for (id, model, prompt, answer, fake) in [
        (
            "claude",
            "claude:haiku-5-5",
            "contract text run",
            "fix-login-redirect",
            &claude,
        ),
        (
            "codex",
            "codex:gpt-6-luna",
            "contract isolated",
            "Short answer.",
            &codex,
        ),
        (
            "opencode",
            "opencode:openai/gpt-5",
            "contract isolated",
            "A title",
            &opencode,
        ),
        (
            "pi",
            "pi:anthropic/claude-haiku-4-5",
            "contract isolated",
            "Partial answer",
            &pi,
        ),
    ] {
        let run_id = format!("text-{id}");
        let started = command::<TextRun>(
            &client,
            &run_id,
            json!({"harness":id, "model":model, "cwd":cwd, "prompt":prompt, "purpose":"branch"}),
        )
        .await
        .unwrap();
        assert_eq!(started.run_id, run_id);
        let mut view = client
            .subscribe::<TextRunTopic>(TextRunRef { run_id })
            .await
            .unwrap();
        loop {
            let value = match view.next().await {
                Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
                other => panic!("{id} text topic ended: {other:?}"),
            };
            assert_ne!(value.status, TextRunStatus::Error, "{id}: {value:?}");
            if value.status == TextRunStatus::Done {
                assert_eq!(value.text, answer, "{id}");
                assert!(value.blocks.iter().any(|block| matches!(&**block, minicode_protocol::sessions::Block::Assistant(assistant) if assistant.text == answer)), "{id} must fold text for the client: {value:#?}");
                break;
            }
        }
        assert_eq!(
            fake.text_starts().len(),
            1,
            "{id} used its own text scenario exactly once"
        );
        assert!(
            fake.starts().is_empty(),
            "{id} did not consume session scenarios"
        );
    }
    daemon.stop();
}

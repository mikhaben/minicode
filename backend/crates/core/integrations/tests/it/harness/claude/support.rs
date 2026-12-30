use super::*;

pub(super) fn turn_opening() -> Vec<String> {
    vec![
        r#"{"expect_stdin": {"type": "control_request", "request": {"subtype": "initialize"}}}"#
            .to_owned(),
        r#"{"emit": {"type": "control_response", "response": {"subtype": "success", "request_id": "mc_1", "response": {}}}}"#.to_owned(),
        r#"{"expect_stdin": {"type": "user"}}"#.to_owned(),
        format!(
            r#"{{"emit": {{"type": "system", "subtype": "init", "session_id": "{SESSION_ID}", "model": "{MODEL}"}}}}"#
        ),
        format!(
            r#"{{"emit": {{"type": "system", "subtype": "session_state_changed", "state": "running", "session_id": "{SESSION_ID}"}}}}"#
        ),
    ]
}

pub(super) fn turn_closing() -> [String; 2] {
    [
        format!(
            r#"{{"emit": {{"type": "result", "subtype": "success", "is_error": false, "session_id": "{SESSION_ID}", "usage": {{"input_tokens": 5, "output_tokens": 2}}}}}}"#
        ),
        format!(
            r#"{{"emit": {{"type": "system", "subtype": "session_state_changed", "state": "idle", "session_id": "{SESSION_ID}"}}}}"#
        ),
    ]
}

pub(super) async fn run_turn(name: &str, start: Start, action: Action) -> Run {
    run(Setup::turn(name, action).start(start)).await
}

pub(super) fn transcript(home: &Path, cwd: &Path, id: &str) -> Option<PathBuf> {
    let folder: String = cwd
        .to_str()
        .unwrap()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    Some(
        home.join(".claude/projects")
            .join(folder)
            .join(format!("{id}.jsonl")),
    )
}

pub(super) fn run_transcript(run: &Run, id: &str) -> Option<PathBuf> {
    transcript(&run.home, run.home.parent().unwrap(), id)
}

pub(super) fn count(signals: &[HarnessSignal], wanted: impl Fn(&HarnessSignal) -> bool) -> usize {
    signals.iter().filter(|signal| wanted(signal)).count()
}

pub(super) fn completed_turn() -> HarnessSignal {
    HarnessSignal::TurnSettled {
        outcome: TurnOutcome::Completed,
    }
}

pub(super) fn last_update<'a>(
    signals: &'a [HarnessSignal],
    call: &str,
) -> (&'a str, Option<&'a str>, Option<PreviewKind>) {
    signals
        .iter()
        .rev()
        .find_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                detail,
                preview,
                ..
            }) if call_id == call => Some((
                status.as_str(),
                detail.as_deref(),
                preview.as_ref().map(|p| p.kind),
            )),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no ToolUpdated with a status for {call} in {signals:#?}"))
}

pub(super) fn wakes(signals: &[HarnessSignal]) -> Vec<&Wake> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::TurnStarted { wake } => Some(wake),
            _ => None,
        })
        .collect()
}

pub(super) fn streamed(signals: &[HarnessSignal]) -> String {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::MessageDelta { text }) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

pub(super) fn background(signals: &[HarnessSignal]) -> Vec<(usize, &Vec<String>)> {
    signals
        .iter()
        .enumerate()
        .filter_map(|(at, signal)| match signal {
            HarnessSignal::Event(HarnessEvent::BackgroundUpdated { tasks, .. }) => {
                Some((at, tasks))
            }
            _ => None,
        })
        .collect()
}

pub(super) fn missing_transcript_cli(lab: &Lab) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let cli = lab.path("claude");
    std::fs::write(
        &cli,
        format!(
            "#!/bin/sh\nfor arg in \"$@\"; do\n  if [ \"$arg\" = --resume ]; then\n    {SCENARIO_ENV}='{}'; export {SCENARIO_ENV}\n  fi\ndone\nexec '{}' \"$@\"\n",
            scenario_path("resume-missing").display(),
            fake_harness().display()
        ),
    )
    .expect("write fake cli");
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    cli
}

pub(super) fn work_place(lab: &Lab) -> AccountBinding {
    AccountBinding {
        account_id: None,
        resume: None,
        usage: None,
        place_id: "work".into(),
        folder: Some(lab.path(".claude-work")),
        oauth_token: None,
    }
}

pub(super) fn restored_tasks(conversation: &str) -> RestoreState {
    RestoreState {
        task_lists: vec![TasksBlock {
            id: "tasks".into(),
            text: String::new(),
            key: Some("claude-tasks".into()),
            provider_session_id: Some(conversation.into()),
            explanation: None,
            items: vec![
                TaskItem {
                    id: Some("1".into()),
                    text: "Write tests".into(),
                    status: TaskStatus::Pending,
                },
                TaskItem {
                    id: Some("2".into()),
                    text: "Ship it".into(),
                    status: TaskStatus::Pending,
                },
            ],
        }],
    }
}

pub(super) fn opening_on(conversation: &str) -> Vec<String> {
    vec![
        r#"{"expect_stdin": {"type": "control_request", "request": {"subtype": "initialize"}}}"#
            .to_owned(),
        r#"{"emit": {"type": "control_response", "response": {"subtype": "success", "request_id": "mc_1", "response": {}}}}"#.to_owned(),
        r#"{"expect_stdin": {"type": "user"}}"#.to_owned(),
        json!({"emit": {"type": "system", "subtype": "init", "session_id": conversation}})
            .to_string(),
        json!({"emit": {"type": "system", "subtype": "session_state_changed", "state": "running", "session_id": conversation}})
            .to_string(),
    ]
}

pub(super) fn idle_on(conversation: &str) -> String {
    json!({"emit": {"type": "system", "subtype": "session_state_changed", "state": "idle", "session_id": conversation}})
        .to_string()
}

pub(super) fn turn_on(conversation: &str, body: Vec<String>) -> Vec<String> {
    let mut lines = opening_on(conversation);
    lines.extend(body);
    lines.extend([
        json!({"emit": {"type": "result", "subtype": "success", "is_error": false, "session_id": conversation}})
            .to_string(),
        idle_on(conversation),
    ]);
    lines
}

pub(super) type ShownList<'a> = (Option<&'a str>, Vec<(&'a str, &'a str, TaskStatus)>);

pub(super) fn task_lists(signals: &[HarnessSignal]) -> Vec<ShownList<'_>> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::TasksUpdated {
                key,
                provider_session_id,
                items,
                authoritative,
                ..
            }) if key.as_deref() == Some("claude-tasks") => {
                assert!(*authoritative, "{signal:?}");
                Some((
                    provider_session_id.as_deref(),
                    items
                        .iter()
                        .map(|item| {
                            (
                                item.id.as_deref().unwrap_or_default(),
                                item.text.as_str(),
                                item.status,
                            )
                        })
                        .collect(),
                ))
            }
            _ => None,
        })
        .collect()
}

pub(super) fn turn_with(text: &str, config: TurnConfig) -> TurnInput {
    TurnInput {
        config,
        ..prompt(text)
    }
}

pub(super) fn live_control(id: &str, request: Value, success: bool) -> Vec<String> {
    vec![json!({"expect_stdin":{"type":"control_request","request_id":id,"request":request}}).to_string(),
        json!({"emit":{"type":"control_response","response":{"subtype":if success {"success"} else {"error"},"request_id":id,"response":{},"error":"Control refused"}}}).to_string()]
}

pub(super) fn live_lines(lab: &Lab) -> Vec<Value> {
    scenario::read_log(&lab.path("turn.log"))
        .unwrap()
        .into_iter()
        .filter_map(|record| match record {
            FakeLogRecord::Stdin { stdin, .. } => {
                Some(serde_json::from_str::<Value>(&stdin).unwrap())
            }
            _ => None,
        })
        .filter(|line| line["request"]["subtype"] != "get_context_usage")
        .collect()
}

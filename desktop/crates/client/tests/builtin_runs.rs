use minicode_app_client::rules::builtin_runs::{BuiltinRunState, builtin_runs_of};
use minicode_protocol::sessions::HostSession;
use serde_json::{Value, json};

fn ask(id: &str, started_at: i64) -> Value {
    json!({"id": id, "role": "user", "text": id, "turn": {"runId": id, "state": "settled"},
        "startedAt": started_at})
}

fn restart(id: &str, title: &str, status: &str) -> Value {
    json!({"id": id, "role": "tool", "title": title, "kind": "agent", "status": status,
        "callId": format!("call-{id}"), "agentRun": {"name": title, "steps": []}})
}

#[test]
fn a_native_agent_restarted_by_later_calls_stays_one_row_at_its_newest_call_named_as_spawned() {
    let value: HostSession = serde_json::from_value(json!({
        "projectId": "p", "app": "minicode", "revision": 1, "status": "idle", "createdAt": 0, "updatedAt": 0,
        "session": {
            "id": "s", "harness": "claude", "model": "opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "T", "cwd": "/w",
            "blocks": [
                ask("u1", 1000),
                restart("first", "Lane B mobile rail projects", "completed"),
                ask("u2", 2000),
                restart("second", "Editing ~/.minicode/worktrees/lane-b/rail.rs", "completed"),
                ask("u3", 3000),
                restart("third", "Lane B mobile rail projects", "in_progress"),
            ],
            "nativeAgents": [{
                "id": "lane-b", "name": "Lane B mobile rail projects", "profile": "stop_only",
                "availability": "addressable",
                "sourceCallIds": ["call-first", "call-second", "call-third"],
                "execution": {"id": "exec-third", "state": "running"}
            }]
        }
    }))
    .expect("a session with one restarted subagent");
    let runs: Vec<_> = builtin_runs_of(&value)
        .into_iter()
        .map(|run| (run.id, run.block_id, run.name, run.state))
        .collect();
    assert_eq!(
        runs,
        vec![(
            "lane-b".to_owned(),
            Some("third".to_owned()),
            "Lane B mobile rail projects".to_owned(),
            BuiltinRunState::Working
        )]
    );
}

#[test]
fn a_runs_brief_is_the_prompt_its_parent_sent_else_its_label() {
    let asked = "Unify the phone's model controls into one button.\n\nKeep effort per model.";
    let spawn = |id: &str, prompt: Option<&str>| {
        let mut block = restart(id, "Mobile unified model picker", "in_progress");
        if let Some(prompt) = prompt {
            block["agentRun"]["prompt"] = json!(prompt);
        }
        block
    };
    let value: HostSession = serde_json::from_value(json!({
        "projectId": "p", "app": "minicode", "revision": 1, "status": "running", "createdAt": 0, "updatedAt": 0,
        "session": {
            "id": "s", "harness": "claude", "model": "opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "T", "cwd": "/w", "busy": true,
            "blocks": [ask("u1", 1000), spawn("asked", Some(asked)), spawn("bare", None)],
            "nativeAgents": [{
                "id": "na", "name": "Mobile unified model picker", "profile": "read_only",
                "availability": "addressable", "sourceCallIds": ["call-asked"],
                "execution": {"id": "ne", "state": "running"}
            }]
        }
    }))
    .expect("a session with two subagent calls");
    let briefs: Vec<_> = builtin_runs_of(&value)
        .into_iter()
        .map(|run| (run.id, run.brief))
        .collect();
    assert_eq!(
        briefs,
        vec![
            ("na".to_owned(), asked.to_owned()),
            ("bare".to_owned(), "Mobile unified model picker".to_owned()),
        ]
    );
}

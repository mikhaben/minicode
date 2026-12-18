use std::collections::BTreeMap;
use std::fmt::Debug;
use std::sync::Arc;

use minicode_protocol::AppId;
use minicode_protocol::HarnessId;
use minicode_protocol::auth::DeviceKind;
use minicode_protocol::sessions::{
    AgentModel, AgentRun, AgentStep, AgentStepKind, ApprovalBlock, ApprovalDecision,
    AssistantBlock, Attachment, AttachmentKind, AttachmentOrigin, Block, CommandReceipt,
    ContextUsage, HostModelCatalog, HostProject, HostSession, HostSessionSummary, ImageBlock,
    ImageRef, Interjection, InterjectionSeverity, LatestTurn, LinkedWorkItem, ModelProvider,
    ModelSetting, ModelSettingKind, ModelSettingOption, NoticeKind, PendingQuestion, PreviewKind,
    PreviewLine, PreviewLineKind, QuestionAnswer, QuestionAnswerItem, QueueStatus, QueuedMessage,
    ReasoningBlock, RequestId, RuntimeMode, Session, SessionAttention, SessionAttentionKind,
    SessionStatus, SessionSync, SessionsListEvent, SystemBlock, TaskItem, TaskStatus, TasksBlock,
    ToolApproval, ToolBlock, ToolPreview, TurnMetrics, TurnModel, TurnState, UnknownBlock,
    UsageLimit, UserBlock, UserQuestion, UserQuestionOption, WorkItemKind,
};
use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn assert_wire<T>(value: &T, expected: Value)
where
    T: Serialize + DeserializeOwned + JsonSchema + PartialEq + Debug,
{
    let actual = serde_json::to_value(value).unwrap();
    assert_eq!(actual, expected, "wire shape of {value:?}");
    assert_no_null(&actual, "");
    let schema = serde_json::to_value(schemars::schema_for!(T)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator
        .iter_errors(&actual)
        .map(|error| format!("at {:?}: {error}", error.instance_path().as_str()))
        .collect();
    assert!(
        errors.is_empty(),
        "{actual} breaks its schema:\n{}",
        errors.join("\n")
    );
    let decoded: T = serde_json::from_value(actual).unwrap();
    assert_eq!(&decoded, value);
}

fn assert_no_null(value: &Value, at: &str) {
    match value {
        Value::Null => panic!("null at {at:?}"),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                assert_no_null(item, &format!("{at}/{index}"));
            }
        }
        Value::Object(fields) => {
            for (key, item) in fields {
                assert_no_null(item, &format!("{at}/{key}"));
            }
        }
        _ => {}
    }
}

fn s(text: &str) -> String {
    text.to_owned()
}

fn preview_line(number: Option<u32>, kind: PreviewLineKind, text: &str) -> PreviewLine {
    PreviewLine {
        number,
        kind,
        text: s(text),
    }
}

fn every_block() -> Vec<(Block, Value)> {
    vec![
        (
            Block::User(UserBlock {
                id: s("u1"),
                text: s("Fix the build"),
                attachments: vec![
                    Attachment {
                        blob_id: Some(s("blob-1")),
                        path: None,
                        name: s("shot.png"),
                        mime_type: s("image/png"),
                        kind: AttachmentKind::Image,
                        size: 2048,
                        origin: Some(AttachmentOrigin {
                            kind: DeviceKind::Mobile,
                            device_id: Some(s("device-1")),
                        }),
                    },
                    Attachment {
                        blob_id: None,
                        path: Some(s("/work/app/notes.md")),
                        name: s("notes.md"),
                        mime_type: s("text/markdown"),
                        kind: AttachmentKind::File,
                        size: 12,
                        origin: Some(AttachmentOrigin {
                            kind: DeviceKind::Desktop,
                            device_id: None,
                        }),
                    },
                ],
                started_at: Some(1_760_000_000_000),
                duration_ms: Some(4200),
                turn_model: Some(TurnModel {
                    harness: HarnessId::new("claude"),
                    id: s("opus"),
                    name: s("Opus"),
                }),
                provider_turn_id: Some(s("turn-7")),
                turn_metrics: Some(TurnMetrics {
                    input_tokens: Some(1200),
                    output_tokens: Some(300),
                    cache_read_tokens: Some(1000),
                    cache_write_tokens: Some(50),
                    cache_hit_percent: Some(83.5),
                }),
                ..UserBlock::default()
            }),
            json!({
                "role": "user", "id": "u1", "text": "Fix the build",
                "attachments": [
                    { "blobId": "blob-1", "name": "shot.png", "mimeType": "image/png", "kind": "image", "size": 2048,
                      "origin": { "kind": "mobile", "deviceId": "device-1" } },
                    { "path": "/work/app/notes.md", "name": "notes.md", "mimeType": "text/markdown", "kind": "file", "size": 12,
                      "origin": { "kind": "desktop" } },
                ],
                "startedAt": 1_760_000_000_000_i64, "durationMs": 4200,
                "turnModel": { "harness": "claude", "id": "opus", "name": "Opus" },
                "providerTurnId": "turn-7",
                "turnMetrics": { "inputTokens": 1200, "outputTokens": 300, "cacheReadTokens": 1000, "cacheWriteTokens": 50, "cacheHitPercent": 83.5 },
            }),
        ),
        (
            Block::Assistant(AssistantBlock {
                id: s("a1"),
                text: s("Done."),
                streaming: true,
            }),
            json!({ "role": "assistant", "id": "a1", "text": "Done.", "streaming": true }),
        ),
        (
            Block::Image(ImageBlock {
                id: s("i1"),
                image: ImageRef {
                    blob_id: s("blob-2"),
                    name: s("chart.png"),
                    mime_type: s("image/png"),
                    size: 4096,
                    alt: Some(s("A chart")),
                },
            }),
            json!({
                "role": "image", "id": "i1",
                "image": { "blobId": "blob-2", "name": "chart.png", "mimeType": "image/png", "size": 4096, "alt": "A chart" },
            }),
        ),
        (
            Block::Reasoning(ReasoningBlock {
                id: s("r1"),
                text: s("Checking the config"),
                streaming: true,
            }),
            json!({ "role": "reasoning", "id": "r1", "text": "Checking the config", "streaming": true }),
        ),
        (
            Block::Tool(ToolBlock {
                id: s("t1"),
                call_id: Some(s("call-1")),
                title: s("Edit src/app.ts"),
                kind: Some(s("edit")),
                status: Some(s("in_progress")),
                detail: Some(s("old -> new")),
                preview: Some(ToolPreview {
                    kind: PreviewKind::Write,
                    command: None,
                    title: Some(s("Edit")),
                    path: Some(s("/work/app/src/app.ts")),
                    file_name: Some(s("app.ts")),
                    start_line: Some(10),
                    additions: Some(1),
                    deletions: Some(1),
                    content_only: true,
                    query: Some(s("needle")),
                    lines: Some(vec![
                        preview_line(Some(10), PreviewLineKind::Del, "old"),
                        preview_line(None, PreviewLineKind::Add, "new"),
                    ]),
                    output: Some(s("ok")),
                }),
                background: true,
                streaming: true,
                approval: Some(ToolApproval {
                    request_id: RequestId(s("req-1")),
                    decided: Some(ApprovalDecision::Allow),
                }),
                agent_run: Some(AgentRun {
                    name: s("Review"),
                    prompt: Some(s("Review the auth change.")),
                    agent_type: Some(s("code-reviewer")),
                    model: Some(s("sonnet")),
                    agent_ids: vec![s("na-1")],
                    steps: vec![AgentStep {
                        id: s("step-1"),
                        kind: AgentStepKind::Tool,
                        text: s("Read a.ts"),
                        tool_kind: Some(s("read")),
                        status: Some(s("completed")),
                        detail: Some(s("12 lines")),
                        preview: Some(ToolPreview {
                            path: Some(s("a.ts")),
                            ..ToolPreview::new(PreviewKind::Read)
                        }),
                    }],
                }),
            }),
            json!({
                "role": "tool", "id": "t1", "callId": "call-1", "title": "Edit src/app.ts", "kind": "edit",
                "status": "in_progress", "detail": "old -> new",
                "preview": {
                    "kind": "write", "title": "Edit", "path": "/work/app/src/app.ts", "fileName": "app.ts",
                    "startLine": 10, "additions": 1, "deletions": 1, "contentOnly": true, "query": "needle",
                    "lines": [{ "number": 10, "kind": "del", "text": "old" }, { "kind": "add", "text": "new" }],
                    "output": "ok",
                },
                "background": true, "streaming": true,
                "approval": { "requestId": "req-1", "decided": "allow" },
                "agentRun": {
                    "name": "Review", "prompt": "Review the auth change.", "agentType": "code-reviewer", "model": "sonnet",
                    "steps": [{
                        "id": "step-1", "kind": "tool", "text": "Read a.ts", "toolKind": "read", "status": "completed",
                        "detail": "12 lines", "preview": { "kind": "read", "path": "a.ts" },
                    }],
                    "agentIds": ["na-1"],
                },
            }),
        ),
        (
            Block::Approval(ApprovalBlock {
                id: s("p1"),
                text: s("Run rm -rf build?"),
                request_id: RequestId(s("req-2")),
                decided: Some(ApprovalDecision::Deny),
            }),
            json!({ "role": "approval", "id": "p1", "text": "Run rm -rf build?", "requestId": "req-2", "decided": "deny" }),
        ),
        (
            Block::Tasks(TasksBlock {
                id: s("k1"),
                text: s("◐ Write tests\n○ Ship"),
                key: Some(s("claude-tasks")),
                provider_session_id: Some(s("native-9")),
                explanation: Some(s("Two steps")),
                items: vec![
                    TaskItem {
                        id: Some(s("1")),
                        text: s("Write tests"),
                        status: TaskStatus::InProgress,
                    },
                    TaskItem {
                        id: None,
                        text: s("Ship"),
                        status: TaskStatus::Pending,
                    },
                ],
            }),
            json!({
                "role": "tasks", "id": "k1", "text": "◐ Write tests\n○ Ship", "key": "claude-tasks",
                "providerSessionId": "native-9", "explanation": "Two steps",
                "items": [{ "id": "1", "text": "Write tests", "status": "in_progress" }, { "text": "Ship", "status": "pending" }],
            }),
        ),
        (
            Block::System(SystemBlock {
                id: s("y1"),
                text: s("Stop: this breaks the API"),
                notice: Some(NoticeKind::Error),
                interjection: Some(Interjection {
                    custom_type: s("advisor"),
                    severity: Some(InterjectionSeverity::Blocker),
                }),
                auth_required: false,
                start_timed_out: false,
                question_answer: None,
            }),
            json!({
                "role": "system", "id": "y1", "text": "Stop: this breaks the API", "notice": "error",
                "interjection": { "customType": "advisor", "severity": "blocker" },
            }),
        ),
        (
            Block::System(SystemBlock {
                id: s("y2"),
                text: s("Not logged in"),
                notice: Some(NoticeKind::Error),
                interjection: None,
                auth_required: true,
                start_timed_out: false,
                question_answer: None,
            }),
            json!({
                "role": "system", "id": "y2", "text": "Not logged in", "notice": "error",
                "authRequired": true,
            }),
        ),
        (
            Block::System(SystemBlock {
                id: s("y3"),
                text: s("could not start the harness: Codex did not answer initialize"),
                notice: Some(NoticeKind::Error),
                interjection: None,
                auth_required: false,
                start_timed_out: true,
                question_answer: None,
            }),
            json!({
                "role": "system", "id": "y3",
                "text": "could not start the harness: Codex did not answer initialize",
                "notice": "error", "startTimedOut": true,
            }),
        ),
        (
            Block::System(SystemBlock {
                id: s("y4"),
                text: s("Answered question"),
                notice: None,
                interjection: None,
                auth_required: false,
                start_timed_out: false,
                question_answer: Some(QuestionAnswer {
                    title: Some(s("Clarification")),
                    agent_id: Some(s("na-1")),
                    agent_name: Some(s("Explorer")),
                    answered_at: 1_700_000_000_123,
                    items: vec![QuestionAnswerItem {
                        header: Some(s("Scope")),
                        prompt: s("Which package?"),
                        selected: vec![s("Backend")],
                        custom: Some(s("Keep it minimal")),
                        files: vec![s("notes.md")],
                    }],
                }),
            }),
            json!({
                "role": "system", "id": "y4", "text": "Answered question",
                "questionAnswer": {
                    "title": "Clarification",
                    "agentId": "na-1",
                    "agentName": "Explorer",
                    "answeredAt": 1_700_000_000_123_i64,
                    "items": [{
                        "header": "Scope",
                        "prompt": "Which package?",
                        "selected": ["Backend"],
                        "custom": "Keep it minimal",
                        "files": ["notes.md"],
                    }],
                },
            }),
        ),
    ]
}

#[test]
fn absent_values_are_left_out() {
    assert_wire(
        &Block::Assistant(AssistantBlock {
            id: s("a2"),
            text: String::new(),
            streaming: false,
        }),
        json!({ "role": "assistant", "id": "a2", "text": "" }),
    );
    assert_wire(
        &Block::Tool(ToolBlock {
            id: s("t2"),
            call_id: None,
            title: s("Shell"),
            kind: None,
            status: None,
            detail: None,
            preview: None,
            background: false,
            streaming: false,
            approval: Some(ToolApproval {
                request_id: RequestId(s("req-4")),
                decided: None,
            }),
            agent_run: None,
        }),
        json!({ "role": "tool", "id": "t2", "title": "Shell", "approval": { "requestId": "req-4" } }),
    );
    assert_wire(
        &Block::User(UserBlock {
            id: s("u2"),
            text: s("hi"),
            attachments: Vec::new(),
            started_at: None,
            duration_ms: None,
            turn_model: None,
            provider_turn_id: None,
            turn_metrics: Some(TurnMetrics::default()),
            ..UserBlock::default()
        }),
        json!({ "role": "user", "id": "u2", "text": "hi", "turnMetrics": {} }),
    );
}

fn session(blocks: Vec<Arc<Block>>) -> Session {
    Session {
        id: s("s1"),
        harness: HarnessId::new("claude"),
        model: s("opus"),
        model_settings: BTreeMap::from([(s("effort"), s("high"))]),
        runtime_mode: RuntimeMode::AutoAcceptEdits,
        title: s("Fix the build"),
        cwd: s("/work/app"),
        busy: true,
        background_tasks: vec![s("npm test")],
        background_agents: 0,
        native_agents: Vec::new(),
        provider_retry: Some(s("Retrying (2/5)")),
        pending_agent_messages: Vec::new(),
        queued_messages: vec![QueuedMessage {
            id: s("q1"),
            text: s("then ship"),
            attachments: vec![Attachment {
                blob_id: Some(s("blob-3")),
                path: None,
                name: s("log.txt"),
                mime_type: s("text/plain"),
                kind: AttachmentKind::File,
                size: 10,
                origin: Some(AttachmentOrigin {
                    kind: DeviceKind::Web,
                    device_id: Some(s("device-2")),
                }),
            }],
            note_card: None,
            ci_context: None,
            follow_up: None,
            agent_messages: Vec::new(),
            actor: Some(Box::new(minicode_protocol::sessions::Actor::user())),
            wake: None,
        }],
        sending: Vec::new(),
        queue_status: Some(QueueStatus::Paused),
        queue_pause: None,
        uncertain_queue_ids: Vec::new(),
        editing_queued_message_id: Some(s("q1")),
        usage_limit: Some(UsageLimit {
            resets_at: Some(1_760_000_100_000),
            resume_at_reset: true,
            rotation_error: None,
            account_block: None,
        }),
        provider_session_id: Some(s("native-1")),
        provider_transcript: None,
        handoff: None,
        context: Some(ContextUsage {
            used: 5000,
            window: Some(200_000),
        }),
        linked_work_item: Some(LinkedWorkItem {
            kind: WorkItemKind::Pr,
            repo: s("me/app"),
            number: 7,
            url: s("https://github.com/me/app/pull/7"),
        }),
        pending_question: Some(PendingQuestion {
            request_id: RequestId(s("req-3")),
            title: Some(s("Pick one")),
            questions: vec![UserQuestion {
                id: s("which"),
                header: Some(s("Which")),
                prompt: s("Which approach?"),
                multi_select: false,
                allow_custom: true,
                options: vec![UserQuestionOption {
                    id: s("a"),
                    label: s("A"),
                    description: Some(s("the first")),
                }],
            }],
            auto_resolve_at: Some(1_760_000_200_000),
        }),
        branch: None,
        worktree_cwd: None,
        workspace_mode: None,
        worktree_base: None,
        worktree_removed: true,
        automation_id: Some(s("automation-1")),
        inbox_ask: None,
        blocks,
        parent_session_id: None,
        fallback_disabled: false,
        fallback_models: Vec::new(),
    }
}

fn session_json(blocks: Vec<Value>) -> Value {
    let mut value = json!({
        "id": "s1", "harness": "claude", "model": "opus", "modelSettings": { "effort": "high" },
        "runtimeMode": "auto-accept-edits", "title": "Fix the build", "cwd": "/work/app", "busy": true,
        "backgroundTasks": ["npm test"], "providerRetry": "Retrying (2/5)",
        "queuedMessages": [{
            "id": "q1", "text": "then ship",
            "attachments": [{ "blobId": "blob-3", "name": "log.txt", "mimeType": "text/plain", "kind": "file", "size": 10,
                              "origin": { "kind": "web", "deviceId": "device-2" } }],
            "actor": { "kind": "user" },
        }],
        "queueStatus": "paused", "editingQueuedMessageId": "q1",
        "usageLimit": { "resetsAt": 1_760_000_100_000_i64, "resumeAtReset": true },
        "providerSessionId": "native-1", "context": { "used": 5000, "window": 200_000 },
        "linkedWorkItem": { "kind": "pr", "repo": "me/app", "number": 7, "url": "https://github.com/me/app/pull/7" },
        "pendingQuestion": {
            "requestId": "req-3", "title": "Pick one", "autoResolveAt": 1_760_000_200_000_i64,
            "questions": [{
                "id": "which", "header": "Which", "prompt": "Which approach?", "multiSelect": false, "allowCustom": true,
                "options": [{ "id": "a", "label": "A", "description": "the first" }],
            }],
        },
        "worktreeRemoved": true, "automationId": "automation-1",
    });
    if !blocks.is_empty() {
        value["blocks"] = Value::Array(blocks);
    }
    value
}

fn host_session(blocks: Vec<Arc<Block>>) -> HostSession {
    HostSession {
        app: AppId::MINICODE,
        attributes: Default::default(),
        project_id: s("p1"),
        revision: 42,
        run_id: Some(s("run-1")),
        status: SessionStatus::Running,
        created_at: 1_760_000_000_000,
        updated_at: 1_760_000_300_000,
        archived: true,
        archived_at: None,
        archived_by: None,
        seen_at: None,
        checkpoint: None,
        auto_worktree_branch: None,
        session: session(blocks),
        agent_mode: None,
        objectives: Vec::new(),
    }
}

fn host_session_json(blocks: Vec<Value>) -> Value {
    json!({
        "projectId": "p1", "app": "minicode", "revision": 42, "runId": "run-1", "status": "running",
        "createdAt": 1_760_000_000_000_i64, "updatedAt": 1_760_000_300_000_i64, "archived": true,
        "session": session_json(blocks),
    })
}

#[test]
fn a_full_host_session_round_trips() {
    let (blocks, expected): (Vec<Block>, Vec<Value>) = every_block().into_iter().unzip();
    let value = host_session(blocks.into_iter().map(Arc::new).collect());
    assert_wire(&value, host_session_json(expected));
}

#[test]
fn an_unknown_role_decodes_as_unknown_and_keeps_its_fields() {
    let raw = json!({ "role": "chart", "id": "c1", "series": [1, 2], "title": "Load" });
    let block: Block = serde_json::from_value(raw.clone()).unwrap();
    let Block::Unknown(UnknownBlock { id, role, fields }) = &block else {
        panic!("expected an unknown block, got {block:?}");
    };
    assert_eq!((id.as_str(), role.as_str()), ("c1", "chart"));
    assert_eq!(fields.len(), 2);
    assert_eq!(block.id(), "c1");
    assert_wire(&block, raw);
}

#[test]
fn a_known_role_with_a_bad_field_fails_naming_it() {
    let error = serde_json::from_value::<Block>(json!({ "role": "tool", "id": "t1" })).unwrap_err();
    assert!(error.to_string().contains("title"), "{error}");
    let error = serde_json::from_value::<Block>(json!({ "id": "t1" })).unwrap_err();
    assert!(error.to_string().contains("role"), "{error}");

    let schema = serde_json::to_value(schemars::schema_for!(Block)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for (_, expected) in every_block() {
        let bare = json!({ "role": expected["role"], "id": "x" });
        assert!(
            serde_json::from_value::<Block>(bare.clone()).is_err(),
            "{bare}"
        );
        assert!(!validator.is_valid(&bare), "the schema takes {bare}");
    }
    assert!(validator.is_valid(&json!({ "role": "chart", "id": "x" })));
}

fn summary() -> HostSessionSummary {
    HostSessionSummary {
        id: s("s1"),
        project_id: s("p1"),
        revision: 42,
        run_id: Some(s("run-1")),
        status: SessionStatus::Idle,
        created_at: 1,
        updated_at: 2,
        archived: false,
        archived_at: None,
        archived_by: None,
        title: s("Fix the build"),
        harness: HarnessId::new("codex"),
        cwd: s("/work/app"),
        model: s("gpt-5"),
        model_settings: BTreeMap::new(),
        runtime_mode: RuntimeMode::Supervised,
        provider_session_id: Some(s("thread-1")),
        linked_work_item: Some(LinkedWorkItem {
            kind: WorkItemKind::Issue,
            repo: s("me/app"),
            number: 3,
            url: s("https://github.com/me/app/issues/3"),
        }),
        needs_input: true,
        draft: true,
        context: Some(ContextUsage {
            used: 10,
            window: None,
        }),
        latest_turn: Some(LatestTurn {
            run_id: s("run-1"),
            state: TurnState::Failed,
            error: Some(s("provider exited")),
            dispatched_at: None,
            accepted_at: None,
            ..LatestTurn::default()
        }),
        attention: Some(SessionAttention {
            kind: SessionAttentionKind::Approval,
            title: s("npm test"),
        }),
        seen_at: Some(3),
        branch: Some(s("mc/fix-build")),
        automation_id: Some(s("nightly")),
        agent_mode: None,
        attributes: Default::default(),
        parent_session_id: None,
        background_tasks: None,
        background_agents: None,
        running_subagents: None,
        scheduled_resume_at: None,
        sending: false,
        open_ask: None,
        last_user_change: None,
    }
}

#[test]
fn sync_list_and_catalog_payloads_round_trip() {
    assert_wire(
        &SessionSync::Unchanged { revision: 42 },
        json!({ "kind": "unchanged", "revision": 42 }),
    );
    let changed = Arc::new(Block::Assistant(AssistantBlock {
        id: s("a1"),
        text: s("Done."),
        streaming: false,
    }));
    assert_wire(
        &SessionSync::Delta {
            base: 40,
            value: host_session(Vec::new()),
            block_ids: Some(vec![s("u1"), s("a1")]),
            blocks: vec![changed.clone()],
            appends: Vec::new(),
        },
        json!({
            "kind": "delta", "base": 40, "value": host_session_json(Vec::new()), "blockIds": ["u1", "a1"],
            "blocks": [{ "role": "assistant", "id": "a1", "text": "Done." }],
        }),
    );
    assert_wire(
        &SessionSync::Snapshot {
            value: host_session(vec![changed]),
            window: None,
        },
        json!({
            "kind": "snapshot",
            "value": host_session_json(vec![json!({ "role": "assistant", "id": "a1", "text": "Done." })]),
        }),
    );
    assert_wire(
        &SessionsListEvent::Upsert {
            session: Box::new(summary()),
        },
        json!({
            "kind": "upsert",
            "session": {
                "id": "s1", "projectId": "p1", "revision": 42, "runId": "run-1", "status": "idle",
                "createdAt": 1, "updatedAt": 2, "title": "Fix the build", "harness": "codex",
                "cwd": "/work/app", "model": "gpt-5", "runtimeMode": "supervised", "providerSessionId": "thread-1",
                "linkedWorkItem": { "kind": "issue", "repo": "me/app", "number": 3, "url": "https://github.com/me/app/issues/3" },
                "needsInput": true, "draft": true, "context": { "used": 10 },
                "latestTurn": { "runId": "run-1", "state": "failed", "error": "provider exited" },
                "attention": { "kind": "approval", "title": "npm test" }, "seenAt": 3,
                "branch": "mc/fix-build", "automationId": "nightly",
            },
        }),
    );
    assert_wire(
        &SessionsListEvent::Remove {
            session_id: s("s1"),
        },
        json!({ "kind": "remove", "sessionId": "s1" }),
    );
    assert_wire(
        &CommandReceipt {
            command_id: s("cmd-1"),
            session_id: s("s1"),
            revision: 43,
        },
        json!({ "commandId": "cmd-1", "sessionId": "s1", "revision": 43 }),
    );
    assert_wire(
        &HostProject {
            id: s("p1"),
            cwd: s("/work/app"),
            name: s("app"),
            ..HostProject::default()
        },
        json!({ "id": "p1", "cwd": "/work/app", "name": "app" }),
    );
    assert_wire(
        &HostModelCatalog {
            models: BTreeMap::from([(
                HarnessId::new("claude"),
                vec![AgentModel {
                    id: s("opus"),
                    harness: HarnessId::new("claude"),
                    name: s("Opus"),
                    native_id: Some(s("claude-opus")),
                    provider: Some(ModelProvider {
                        id: s("anthropic"),
                        name: s("Anthropic"),
                    }),
                    settings: vec![ModelSetting {
                        id: s("effort"),
                        label: s("Effort"),
                        kind: ModelSettingKind::Select,
                        value: s("high"),
                        options: vec![ModelSettingOption {
                            value: s("high"),
                            label: s("High"),
                        }],
                        description: Some(s("How hard it thinks")),
                    }],
                    context_window: Some(200_000),
                }],
            )]),
            errors: BTreeMap::from([(HarnessId::new("pi"), s("pi: not installed"))]),
        },
        json!({
            "models": { "claude": [{
                "id": "opus", "harness": "claude", "name": "Opus", "nativeId": "claude-opus",
                "provider": { "id": "anthropic", "name": "Anthropic" },
                "settings": [{
                    "id": "effort", "label": "Effort", "kind": "select", "value": "high",
                    "options": [{ "value": "high", "label": "High" }], "description": "How hard it thinks",
                }],
                "contextWindow": 200_000,
            }] },
            "errors": { "pi": "pi: not installed" },
        }),
    );
}

#[test]
fn values_from_a_newer_peer_decode_as_unknown() {
    let sync: SessionSync =
        serde_json::from_value(json!({ "kind": "chunked", "transfer": "x", "length": 3 })).unwrap();
    assert_eq!(sync, SessionSync::Unknown);
    let mode: RuntimeMode = serde_json::from_value(json!("yolo")).unwrap();
    assert_eq!(mode, RuntimeMode::Unknown);
    let item: TaskItem =
        serde_json::from_value(json!({ "text": "x", "status": "blocked", "owner": "me" })).unwrap();
    assert_eq!(item.status, TaskStatus::Unknown);
}

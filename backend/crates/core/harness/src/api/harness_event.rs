use std::collections::BTreeMap;

use minicode_protocol::accounts::{LimitWindowKind, UsageFailureReason};
use minicode_protocol::sessions::{
    AgentStepKind, ApprovalDecision, FallbackReason, RequestId, TaskItem, ToolPreview, TurnMetrics,
    UserQuestion,
};

#[derive(Debug, Clone, PartialEq)]
pub enum HarnessEvent {
    ObjectivesDelivered {
        hash: Option<String>,
    },
    Error {
        message: String,
        continues: bool,
        auth_required: bool,
        unavailable: Option<FallbackReason>,
    },
    TurnStarted {
        provider_turn_id: String,
    },
    ConfigChanged {
        model: Option<String>,
        model_settings: BTreeMap<String, String>,
    },
    Status {
        text: String,
    },
    UsageLimited {
        resets_at: Option<i64>,
        window: Option<LimitWindowKind>,
    },
    AccountBlocked {
        reason: UsageFailureReason,
    },
    BackgroundUpdated {
        tasks: Vec<String>,
        agents: usize,
    },
    RetryUpdated {
        text: Option<String>,
    },
    MessageDelta {
        text: String,
    },
    MessageSnapshot {
        text: String,
    },
    MessageCompleted,
    ImageGenerated {
        item_id: String,
        name: String,
        alt: Option<String>,
        image: GeneratedImage,
    },
    ReasoningDelta {
        text: String,
    },
    ReasoningSnapshot {
        text: String,
    },
    ReasoningCompleted,
    ToolStarted {
        call_id: String,
        title: String,
        kind: Option<String>,
        status: Option<String>,
        background: bool,
        preview: Option<ToolPreview>,
        paths: Vec<String>,
        agent_model: Option<String>,
    },
    ToolUpdated {
        call_id: String,
        title: Option<String>,
        kind: Option<String>,
        status: Option<String>,
        detail: Option<String>,
        preview: Option<ToolPreview>,
        paths: Vec<String>,
        agent_model: Option<String>,
    },
    AgentStep {
        call_id: String,
        step_id: String,
        kind: AgentStepKind,
        text: String,
        tool_kind: Option<String>,
        status: Option<String>,
        detail: Option<String>,
        preview: Option<ToolPreview>,
        agent_name: Option<String>,
        agent_type: Option<String>,
    },
    AgentPrompt {
        call_id: String,
        prompt: String,
    },
    ApprovalRequested {
        request_id: RequestId,
        title: String,
        kind: Option<String>,
        call_id: Option<String>,
        preview: Option<ToolPreview>,
    },
    ApprovalResolved {
        request_id: RequestId,
        decision: ApprovalDecision,
    },
    QuestionAsked {
        request_id: RequestId,
        title: Option<String>,
        questions: Vec<UserQuestion>,
        call_id: Option<String>,
        auto_resolve_at: Option<i64>,
    },
    QuestionUpdated {
        request_id: RequestId,
        auto_resolve_at: Option<i64>,
    },
    QuestionResolved {
        request_id: RequestId,
        decision: QuestionDecision,
    },
    TasksUpdated {
        key: Option<String>,
        explanation: Option<String>,
        merge: bool,
        authoritative: bool,
        provider_session_id: Option<String>,
        items: Vec<TaskItem>,
    },
    Context {
        used: Option<u64>,
        window: Option<u64>,
    },
    ContextUnknown,
    TurnMetrics(TurnMetrics),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GeneratedImage {
    Inline {
        data: String,
    },
    Saved {
        blob_id: String,
        mime_type: String,
        size: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionDecision {
    Answered,
    Skipped,
    Cancelled,
}

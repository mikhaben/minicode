use super::*;

/// One of the harness's own subagents, as its session's conversation knows it (D305). `id` is the
/// daemon's, stable for this subagent in this session, across processes and edits; it is neither
/// a tool call's id nor the harness's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeAgent {
    pub id: String,
    /// The subagent that started this one, when a subagent did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_agent_id: Option<String>,
    /// The tool calls that started or resumed it (`ToolBlock.callId`); an edit can remove their
    /// rows and leave the ids.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_call_ids: Vec<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The reasoning effort it runs at, in its harness's own words (`high`), when the daemon can
    /// tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// What its harness lets the user do with it (D312).
    pub profile: NativeControlProfile,
    /// Whether the session's process can reach it now.
    pub availability: NativeAvailability,
    /// Its latest run; absent before the harness reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<NativeExecution>,
    /// The approvals and questions it waits on the user for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interactions: Vec<NativeInteraction>,
    /// The user's latest operation on it and what came of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_operation: Option<NativeOperation>,
}

/// One run of a native subagent: from its start until it settles, fails or is stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeExecution {
    /// The daemon's id for this run, which a Stop names.
    pub id: String,
    pub state: NativeExecutionState,
    /// In ms since the Unix epoch, as the daemon observed them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    /// Who stopped it, when the daemon stopped it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<Actor>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NativeExecutionState {
    Starting,
    Running,
    /// Waits for the user's approval or answer.
    Waiting,
    Settled,
    Stopped,
    Failed,
    Interrupted,
    #[default]
    #[serde(other)]
    Unknown,
}

impl NativeExecutionState {
    /// The run hasn't ended.
    pub fn live(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Waiting)
    }
}

/// Whether the session's process can reach a native subagent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NativeAvailability {
    Addressable,
    /// The harness names no address for it, so nothing can target it.
    Unaddressable,
    /// The process that ran it is gone; a later process that reports it again makes it
    /// addressable.
    ProcessGone,
    #[default]
    #[serde(other)]
    Unknown,
}

/// The fixed controls a native subagent's harness offers (D312). Clients render these, never a
/// harness or model picker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NativeControlProfile {
    /// Nothing to control.
    ReadOnly,
    /// Stop its running execution.
    StopOnly,
    /// Stop, and steer a message into its running execution.
    RunningSteer,
    /// Stop, steer, and start a new execution with a message once it ended.
    DirectConversation,
    /// Read only, as an unknown profile is.
    #[default]
    #[serde(other)]
    Unknown,
}

impl NativeControlProfile {
    pub fn stops(self) -> bool {
        matches!(
            self,
            Self::StopOnly | Self::RunningSteer | Self::DirectConversation
        )
    }

    pub fn steers(self) -> bool {
        matches!(self, Self::RunningSteer | Self::DirectConversation)
    }

    pub fn starts(self) -> bool {
        self == Self::DirectConversation
    }
}

/// An approval or a question a native subagent waits on the user for, answered with
/// `sessions.nativeAgents.approve` or `.answer` whether or not the session runs a turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeInteraction {
    pub request_id: RequestId,
    pub kind: NativeInteractionKind,
    /// What it asks: the tool or command for an approval, the question's title.
    pub title: String,
    /// The complete literal command this approval authorizes, never cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<UserQuestion>,
    /// The execution that asks.
    pub execution_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NativeInteractionKind {
    Approval,
    Question,
    #[serde(other)]
    Unknown,
}

/// The user's latest operation on a native subagent, under its command id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeOperation {
    pub operation_id: String,
    pub action: NativeOperationKind,
    pub actor: Actor,
    /// When the daemon admitted it, in ms since the Unix epoch.
    pub at: i64,
    /// The execution it targets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_id: Option<String>,
    pub admission: NativeAdmissionState,
    /// Who tells the session's agent what came of it: the harness or the daemon, fixed before
    /// it is sent and never both.
    pub reported_by: NativeReporter,
    /// Why the harness refused it, or why its delivery is uncertain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NativeOperationKind {
    Stop,
    Steer,
    Start,
    Approve,
    Answer,
    #[serde(other)]
    Unknown,
}

/// What the harness made of an operation, which says nothing yet of how the subagent ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NativeAdmissionState {
    /// Sent, with no answer yet.
    Requested,
    Accepted,
    Refused,
    /// It may or may not have reached the harness; it is never sent again.
    Uncertain,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NativeReporter {
    Harness,
    Daemon,
    #[serde(other)]
    Unknown,
}

use super::*;

/// An image a harness generated, saved as a blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImageRef {
    pub blob_id: String,
    pub name: String,
    pub mime_type: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
}

/// The model a user turn was sent to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TurnModel {
    pub harness: HarnessId,
    pub id: String,
    pub name: String,
}

/// The harness's token accounting for one user turn.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TurnMetrics {
    /// The turn's uncached input tokens, for every harness: input served from the prompt cache
    /// counts in `cache_read_tokens`, never here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    /// The share of input served from cache, in percent, as the harness computes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_hit_percent: Option<f64>,
}

/// One block of a transcript, tagged by `role`. A role this build doesn't know decodes as
/// [`Block::Unknown`] with its id and fields kept.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(tag = "role", rename_all = "lowercase")]
#[allow(
    clippy::large_enum_variant,
    reason = "a transcript holds each block once, behind an `Arc`; the user block's provenance is \
              boxed already, and boxing the whole variant would cost every block reader for \
              about 24 bytes a block"
)]
pub enum Block {
    User(UserBlock),
    Assistant(AssistantBlock),
    Image(ImageBlock),
    Reasoning(ReasoningBlock),
    Tool(ToolBlock),
    Approval(ApprovalBlock),
    Tasks(TasksBlock),
    System(SystemBlock),
    Visual(VisualBlock),
    #[serde(untagged)]
    Unknown(UnknownBlock),
}

impl Block {
    pub fn id(&self) -> &str {
        match self {
            Block::User(block) => &block.id,
            Block::Assistant(block) => &block.id,
            Block::Image(block) => &block.id,
            Block::Reasoning(block) => &block.id,
            Block::Tool(block) => &block.id,
            Block::Approval(block) => &block.id,
            Block::Tasks(block) => &block.id,
            Block::System(block) => &block.id,
            Block::Visual(block) => &block.id,
            Block::Unknown(block) => &block.id,
        }
    }
}

/// Decodes by `role` first, so a known role with a bad field fails naming the field instead of
/// passing as [`Block::Unknown`].
impl<'de> Deserialize<'de> for Block {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Block, D::Error> {
        fn decode<T: serde::de::DeserializeOwned, E: serde::de::Error>(
            value: Value,
        ) -> Result<T, E> {
            serde_json::from_value(value).map_err(E::custom)
        }
        let value = Value::deserialize(deserializer)?;
        let role = match value.get("role") {
            Some(Value::String(role)) => role.clone(),
            Some(_) => return Err(D::Error::custom("block `role` is not a string")),
            None => return Err(D::Error::missing_field("role")),
        };
        match role.as_str() {
            "user" => decode(value).map(Block::User),
            "assistant" => decode(value).map(Block::Assistant),
            "image" => decode(value).map(Block::Image),
            "reasoning" => decode(value).map(Block::Reasoning),
            "tool" => decode(value).map(Block::Tool),
            "approval" => decode(value).map(Block::Approval),
            "tasks" => decode(value).map(Block::Tasks),
            "system" => decode(value).map(Block::System),
            "visual" => decode(value).map(Block::Visual),
            _ => decode(value).map(Block::Unknown),
        }
    }
}

/// A message the user sent: one turn, or a draft saved for later.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserBlock {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// When the turn started, in ms since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    /// How long the agent worked on the turn, in ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_model: Option<TurnModel>,
    /// The harness's id for the turn, which a rewind names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_metrics: Option<TurnMetrics>,
    /// Saved, not sent; a session holds at most one, and the next turn removes it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub draft: bool,
    /// The note sent with the turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_card: Option<NoteCard>,
    /// CI evidence sent with the turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci_context: Option<String>,
    /// The turn this block started and how it ended (D206): its run and `running`, then
    /// `settled`, `failed` with its error, `stopped` or `interrupted`. A daemon that advertises
    /// `session-turn-v1` records it on every turn it starts; steers and drafts have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<LatestTurn>,
    /// A steer's handover: when the daemon handed it to the harness, in ms since the Unix epoch,
    /// saved before the handover; absent, the harness never got it, or refused it. A turn's
    /// block records its handover in `turn` instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatched_at: Option<i64>,
    /// When the harness accepted the steer, in ms since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_at: Option<i64>,
    /// Who sent this input, a turn's or a steer's (D307); absent on blocks saved before the
    /// daemon kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<Box<Actor>>,
    /// Who sent the turn when another session or an automation did, or the reports it delivers
    /// (D162, D237, D368). Nonempty marks a block that isn't the user's: its text is the envelope
    /// the harness got, and these say who said what.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_messages: Vec<AgentMessage>,
    /// The conversation the turn handed over from the harness the session switched from
    /// (D243).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<TurnHandoff>,
    /// Set on the block of a turn nobody typed: the agent woke itself, or the daemon woke it,
    /// after its background work finished. A client shows it as one status line, never a
    /// message; `text` is empty, or what the daemon told the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<Wake>,
    /// Set on the block of a turn the harness ran as a compaction, whose `text` is `/compact`:
    /// who started it. A `sessions.send` of the text `/compact` has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<Compaction>,
}

/// Who started a compaction turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Compaction {
    pub origin: CompactionOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CompactionOrigin {
    /// A client sent `sessions.compact`.
    User,
    /// The daemon compacted an idle conversation (the `sessions.idleCompaction` setting).
    Automatic,
    #[serde(other)]
    Unknown,
}

/// Why a turn started without a user message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Wake {
    pub reason: WakeReason,
    /// What finished, as the harness or the daemon summed it up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WakeReason {
    /// Background work the agent started finished.
    Background,
    /// The harness started the turn for a reason of its own.
    Harness,
    /// The daemon continued a turn its model couldn't serve on the next fallback model.
    Fallback,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssistantBlock {
    pub id: String,
    pub text: String,
    /// More text may still arrive.
    #[serde(default, skip_serializing_if = "is_false")]
    pub streaming: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImageBlock {
    pub id: String,
    pub image: ImageRef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningBlock {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub streaming: bool,
}

/// A tool call, with the approval it waits on and, for a delegated run, the subagent's trail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolBlock {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    /// The row's label, such as `Read src/app.ts` or the command it runs.
    pub title: String,
    /// The harness's kind for the tool (`execute`, `edit`, `read`, `search`, …), open-ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The harness's status for the call (`pending`, `in_progress`, `completed`, `failed`, …),
    /// open-ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// At most 8,000 characters of the call's input or result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<ToolPreview>,
    /// Left running by the agent when it yielded; the turn waits on it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub background: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub streaming: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ToolApproval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_run: Option<AgentRun>,
}

/// A permission request attached to a tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolApproval {
    pub request_id: RequestId,
    /// Absent while the request waits for the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided: Option<ApprovalDecision>,
}

/// How a permission request ended. `cancelled`: decided without the user (a hook, or the turn
/// ended first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalDecision {
    Allow,
    Deny,
    Cancelled,
    #[serde(other)]
    Unknown,
}

/// What a subagent did inside a delegated run, held on the parent tool call.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentRun {
    pub name: String,
    /// What the parent asked the subagent: the call's prompt, at most 8,000 characters; longer
    /// text is cut and ends with `\n…`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_type: Option<String>,
    /// The subagent's model, which may differ from its parent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The latest 300 steps.
    pub steps: Vec<AgentStep>,
    /// The `Session.nativeAgents` this call started, in the order they appeared; one call can
    /// start several.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentStep {
    /// The harness's id for the step; a repeat updates the step.
    pub id: String,
    pub kind: AgentStepKind,
    /// The tool's label, or at most 2,000 characters the subagent wrote.
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<ToolPreview>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AgentStepKind {
    Tool,
    Message,
    Reasoning,
    #[serde(other)]
    Unknown,
}

/// A permission request with no tool call to attach to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalBlock {
    pub id: String,
    pub text: String,
    pub request_id: RequestId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided: Option<ApprovalDecision>,
}

/// An agent's task list. `text` is the list as plain text, for search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TasksBlock {
    pub id: String,
    pub text: String,
    /// The harness's id for the list; a later list with the same key replaces it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The harness conversation the list belongs to, when its task ids are scoped to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
    pub items: Vec<TaskItem>,
}

/// A line about the session: a status, an error, an interruption or a harness interjection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SystemBlock {
    pub id: String,
    pub text: String,
    /// A line the reader must not miss, unlike a status line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<NoticeKind>,
    /// Set when the harness itself inserted the line mid-turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interjection: Option<Interjection>,
    /// The error says the harness needs the user to sign in again, so a client can offer
    /// sign-in.
    #[serde(default, skip_serializing_if = "is_false")]
    pub auth_required: bool,
    /// The harness did not answer before its startup deadline.
    #[serde(default, skip_serializing_if = "is_false")]
    pub start_timed_out: bool,
    /// A clarifying question the user answered in Minicode, kept for inline read-only display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_answer: Option<QuestionAnswer>,
}

/// A clarifying question the user answered in Minicode, kept on a system block for inline
/// read-only display. Never sent back to a harness, included in handoffs, or searched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QuestionAnswer {
    /// The question card's title, when the harness supplied one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The native subagent that asked, when answered through `sessions.nativeAgents.answer`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// The native subagent's display name when it was answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    /// When the answer was accepted, in ms since the Unix epoch.
    pub answered_at: i64,
    /// Answered prompts, in the order the harness asked them.
    pub items: Vec<QuestionAnswerItem>,
}

/// One answered prompt inside a [`QuestionAnswer`] card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QuestionAnswerItem {
    /// Short header label above the prompt, when supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    /// The question text shown to the user.
    pub prompt: String,
    /// Labels of chosen predefined options, in the order chosen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected: Vec<String>,
    /// The user's written answer text, before any local file-path expansion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<String>,
    /// Safe display names of files attached to the answer, never paths or contents.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NoticeKind {
    Error,
    Interrupt,
    /// The user reset the conversation here (D336): no prompt carries what came before.
    Reset,
    #[serde(other)]
    Unknown,
}

/// A message the harness's own advisor or extension inserted mid-turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Interjection {
    /// The harness's name for the kind of message, such as `advisor`.
    pub custom_type: String,
    /// The highest severity among its notes, when any is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<InterjectionSeverity>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum InterjectionSeverity {
    Nit,
    Concern,
    Blocker,
    #[serde(other)]
    Unknown,
}

/// The roles [`Block`] knows, which an [`UnknownBlock`]'s role never is.
const KNOWN_ROLES: [&str; 9] = [
    "user",
    "assistant",
    "image",
    "reasoning",
    "tool",
    "approval",
    "tasks",
    "system",
    "visual",
];

/// A block whose role this build doesn't know, kept whole so it survives a read and a write.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UnknownBlock {
    pub id: String,
    #[schemars(schema_with = "unknown_role")]
    pub role: String,
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

/// Any role but a known one, so a malformed known block fails the schema instead of passing as
/// an unknown one.
fn unknown_role(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "string",
        "not": { "enum": KNOWN_ROLES },
    })
}

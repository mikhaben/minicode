use super::*;

/// A conversation with one harness: its settings, its live state and its transcript.
///
/// `blocks` are shared (D98): a copy of a session shares every block it didn't change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub harness: HarnessId,
    pub model: String,
    pub model_settings: BTreeMap<String, String>,
    pub runtime_mode: RuntimeMode,
    pub title: String,
    /// The project folder.
    pub cwd: String,
    /// A turn is running.
    #[serde(default, skip_serializing_if = "is_false")]
    pub busy: bool,
    /// The background work the agent started that still runs once it yielded, in a turn or
    /// between turns, until it ends or the harness process goes (W6, W14). Empty while the agent
    /// works on a turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub background_tasks: Vec<String>,
    /// How many of `backgroundTasks`, from the first, are the agent's own subagents and
    /// workflows, which report back to it; the rest are commands. Absent when none are.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub background_agents: u32,
    /// The harness's own subagents this session's conversation started, each with its identity,
    /// lifecycle and the controls its harness offers (D305, D312). They outlive the turn that
    /// started them and an edit of its transcript.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub native_agents: Vec<NativeAgent>,
    /// The harness's current request retry, shown on the running turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_retry: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued_messages: Vec<QueuedMessage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_agent_messages: Vec<AgentMessage>,
    /// The user's messages in their Undo window, in the order they came (D276).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sending: Vec<SendingMessage>,
    /// Absent with an empty queue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_status: Option<QueueStatus>,
    /// Why a `paused` queue is paused, when the daemon knows; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_pause: Option<QueuePause>,
    /// The queued messages whose delivery is uncertain (D214): the harness may have them, so they
    /// aren't sent again and the queue doesn't resume past them until the user removes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncertain_queue_ids: Vec<String>,
    /// The queued message a client holds while it edits it; a held head isn't sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editing_queued_message_id: Option<String>,
    /// The last turn stopped at a usage limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_limit: Option<UsageLimit>,
    /// The session never continues on the machine's fallback models (`models.fallbacks`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub fallback_disabled: bool,
    /// The models the session continues on instead of the machine's `models.fallbacks`, in
    /// order, as its creator chose (D425); empty, the machine's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_models: Vec<FallbackModel>,
    /// The harness's own id for the conversation, which a later turn resumes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_session_id: Option<String>,
    /// The file the harness keeps `providerSessionId`'s conversation in, when it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_transcript: Option<String>,
    /// The conversation of the harness the session switched from, which the next turn hands to
    /// `harness` (D243). Set when the harness changes after a turn was sent; while a turn still
    /// runs on `from`, the switch takes effect when that turn ends. The first turn the new
    /// harness accepts clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<SessionHandoff>,
    /// How full the harness's context window is; absent until it reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_work_item: Option<LinkedWorkItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_question: Option<PendingQuestion>,
    /// The branch of the worktree the session works in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The worktree the session works in, or worked in before it was removed; absent when that
    /// is `cwd` itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_cwd: Option<String>,
    /// For a conversation not started yet: where its first message runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_mode: Option<WorkspaceMode>,
    /// With `workspaceMode: worktree`, the commit-ish the worktree starts at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_base: Option<String>,
    /// The session's worktree was removed, so its conversation is never resumed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub worktree_removed: bool,
    /// The automation that launched the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation_id: Option<String>,
    /// The session that started this one through `minicode-cli` as its child (D237). Deleting
    /// the parent stops the child and clears this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    /// The inbox item an Ask conversation discusses (D185): set by `sessions.create` only. Its
    /// turns carry the inbox instructions and the item; it lists nowhere, raises no banner, takes
    /// no checkpoint and no agent mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_ask: Option<InboxAskContext>,
    /// Absent in a `delta` sync, which sends the block order and changed blocks beside it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<Arc<Block>>,
}

/// The conversation a session's previous harness held (D243).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionHandoff {
    /// The harness the conversation ran on.
    pub from: HarnessId,
    /// The model its latest turn ran on.
    pub model: String,
    /// That harness's id for the conversation; switching back to `from` before a turn is sent
    /// resumes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// The file that harness keeps the conversation in, when it said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    /// Why the next turn hands over: a harness switch, or a conversation the harness started
    /// fresh (D334).
    #[serde(default)]
    pub reason: HandoffReason,
}

/// What a turn handed over of the session's earlier conversation, after a harness switch (D243)
/// or a fresh start (D334): the latest messages of the session's ended turns, sent before the
/// turn's own text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TurnHandoff {
    /// The harness the conversation ran on before.
    pub from: HarnessId,
    /// The model its latest turn ran on.
    pub model: String,
    /// Messages handed over.
    pub messages: u32,
    /// Older messages left out to fit the budget.
    pub omitted: u32,
    /// Why the turn handed over: a harness switch, or a conversation the harness started fresh
    /// in place of the one it was asked to resume (D334).
    #[serde(default)]
    pub reason: HandoffReason,
}

/// Why a turn carried a handoff.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum HandoffReason {
    /// The session switched harness.
    #[default]
    Switch,
    /// The harness started a new conversation in place of the stored one.
    Fresh,
    #[serde(other)]
    Unknown,
}

/// The inbox item an Ask conversation is about (`MC/src/shared/transcript/inboxAskTypes.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxAskContext {
    /// The item's stable key, which finds the item's one Ask conversation.
    pub key: String,
    pub title: String,
    pub url: String,
    pub provider: ForgeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// The harness refused the last turn until its usage window resets, or until someone acts on
/// the account (`accountBlock`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageLimit {
    /// When the window resets, in ms since the Unix epoch, once known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
    /// Send a continue turn once the window resets.
    #[serde(default, skip_serializing_if = "is_false")]
    pub resume_at_reset: bool,
    /// Why automatic account switching can't continue this turn on another login, as one short
    /// sentence to show with the limit, for example "Couldn't switch account: Developer is in use
    /// by Pi". Present only while account rotation is on for the session's provider and is stuck
    /// for the folder the session runs in, or after a switch whose continue failed; the daemon
    /// updates and clears it as that changes. It names logins by the user's label, never an email.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation_error: Option<String>,
    /// Why the account itself refused the turn until someone acts: `creditsExhausted` when its
    /// credits, budget or spend cap are used up, `noSubscription` when its plan lacks the
    /// product, `accountRestricted` when the provider restricted the account. Such a limit has
    /// no reset time and the session never continues by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_block: Option<crate::accounts::UsageFailureReason>,
}

/// Tokens in the harness's context after its latest request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    pub used: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
}

/// A session as the daemon holds it: where it belongs, its revision and run state, and the session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostSession {
    pub project_id: String,
    /// The app that owns the session, set when it is created and never changed (K1).
    pub app: AppId,
    /// What apps and modules noted on the session, by writer namespace (`app:<id>` or
    /// `module:<id>`), then key (K7). The core never reads them; a child starts with none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: Attributes,
    /// Dense per session: every saved change adds one.
    pub revision: u64,
    /// The running or last turn's run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub status: SessionStatus,
    /// What the session's agent may do through `minicode-cli` (D237); absent is `orchestrate`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_mode: Option<AgentModeSetting>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objectives: Vec<SessionObjective>,
    /// In ms since the Unix epoch.
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    /// When the session was last archived, in ms since the Unix epoch; absent while it isn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<i64>,
    /// Who archived it, when that wasn't the user: the daemon's auto-archive or an agent. Absent
    /// while it isn't archived, or when the user did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_by: Option<Actor>,
    /// When a client last showed the session, in ms since the Unix epoch (`sessions.markSeen`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<i64>,
    pub session: Session,
    /// The review of the files the session's edit tools changed in its folder, as
    /// `checkpoints.status` answers it; absent until a turn or a review action records one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<CheckpointStatus>,
    /// The temporary `mc/<8 characters>` branch of the worktree the session was created in; its
    /// first message names the branch, which then replaces it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_worktree_branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionObjective {
    pub id: String,
    pub text: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Where a conversation that hasn't started works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceMode {
    /// In the project's checkout.
    Current,
    /// In a new worktree, made when its first message is sent.
    Worktree,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SessionStatus {
    Idle,
    Running,
    /// The daemon stopped while a turn ran.
    Interrupted,
    #[serde(other)]
    Unknown,
}

/// A session's row in a list: what lists, search and recovery read, without the transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostSessionSummary {
    pub id: String,
    pub project_id: String,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub status: SessionStatus,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    /// When the session was last archived, in ms since the Unix epoch; absent while it isn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<i64>,
    /// Who archived it, when that wasn't the user: the daemon's auto-archive or an agent. Absent
    /// while it isn't archived, or when the user did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_by: Option<Actor>,
    pub title: String,
    pub harness: HarnessId,
    pub cwd: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_settings: BTreeMap<String, String>,
    pub runtime_mode: RuntimeMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_work_item: Option<LinkedWorkItem>,
    /// An approval or a question waits for the user.
    #[serde(default, skip_serializing_if = "is_false")]
    pub needs_input: bool,
    /// What waits for the user, present exactly when `needsInput` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<SessionAttention>,
    #[schemars(
        description = "The oldest open async question (`question`) or decision (`approval`) among the session's notes, with its text as the title, cut as `attention`'s is. The agent works on while it waits, so `needsInput` doesn't count it. Only `sessions.list` rows carry it; absent on an archived session."
    )]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_ask: Option<SessionAttention>,
    /// A user block of the session is a draft.
    #[serde(default, skip_serializing_if = "is_false")]
    pub draft: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_turn: Option<LatestTurn>,
    /// When a client last showed the session, in ms since the Unix epoch (`sessions.markSeen`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<i64>,
    /// The branch of the worktree the session works in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The automation that launched the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation_id: Option<String>,
    /// What the session's agent may do through `minicode-cli` (D237); absent is `orchestrate`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_mode: Option<AgentModeSetting>,
    /// The session that started this one as its child (D237).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    /// As `HostSession.attributes`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: Attributes,
    /// How many of `Session.backgroundTasks` still run; absent when none do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_tasks: Option<u32>,
    /// How many of those are the agent's own subagents and workflows, as
    /// `Session.backgroundAgents`; absent when none are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_agents: Option<u32>,
    /// How many runs of the harness's own subagents the session's latest turn still has open
    /// while it works; absent when none do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_subagents: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_resume_at: Option<i64>,
    /// A message of the user's waits out its Undo window (`Session.sending`, D276), one the machine
    /// refused excepted.
    #[serde(default, skip_serializing_if = "is_false")]
    pub sending: bool,
    /// The user's last change of the session's settings, until its next turn starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_user_change: Option<LastUserChange>,
}

/// What a waiting session waits on, for its row in a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionAttention {
    pub kind: SessionAttentionKind,
    /// The first waiting permission request's tool or text, or the question's title (else its
    /// first question's header, else its prompt); at most 200 characters, longer text cut to 199
    /// and `…`.
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SessionAttentionKind {
    Approval,
    Question,
    #[serde(other)]
    Unknown,
}

/// The session's latest turn and how it ended, as the daemon recorded it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LatestTurn {
    pub run_id: String,
    pub state: TurnState,
    /// What a `failed` turn ended with; absent in every other state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// When the daemon handed the turn's input to the harness, in ms since the Unix epoch, saved
    /// before the handover: absent, the harness never got it. Only a user block's record has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatched_at: Option<i64>,
    /// When the harness accepted the turn's input, in ms since the Unix epoch. Absent after a
    /// handover, the harness may or may not have it. Only a user block's record has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_at: Option<i64>,
    /// Who started the turn and the exchange it belongs to (D307); absent on turns recorded
    /// before the daemon kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<Box<TurnProvenance>>,
    /// Who stopped a `stopped` turn, when the daemon saved the stop; absent when it couldn't
    /// (D12: the stop reaches the harness before it is saved).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<Box<Actor>>,
    /// When the turn started, in ms since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    /// When the turn ended, in ms since the Unix epoch; absent while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    /// When the harness accepted the latest input the user sent into the turn, its first message
    /// or a steer, in ms since the Unix epoch; absent when it took none of theirs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_user_input_at: Option<i64>,
    /// Set on a turn whose model couldn't serve it, which the session continued on the
    /// next model of its fallback list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<TurnFallback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota: Option<TurnQuota>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TurnQuota {
    pub reason: TurnQuotaReason,
    #[schemars(
        description = "The pool account the turn ran on (`AccountView.id`), absent when the daemon knows none for the login."
    )]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[schemars(description = "The usage window that ran out, when the harness names it.")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<crate::accounts::LimitWindowKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_at_reset: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_block: Option<crate::accounts::UsageFailureReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TurnQuotaReason {
    UsageLimit,
    AccountBlocked,
    #[serde(other)]
    Unknown,
}

/// A turn its model couldn't serve, continued on another model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TurnFallback {
    pub reason: FallbackReason,
    /// The model the failed turn ran on.
    pub from: TurnModel,
    /// The model the session continued on.
    pub to: TurnModel,
    /// The id of the user block that starts the continuing turn.
    pub continued_as: String,
}

/// Why a turn's model couldn't serve it, as the harness reported it by code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FallbackReason {
    /// The provider was overloaded or failed with a server error after the harness's retries.
    Overloaded,
    /// The harness couldn't reach the provider after its retries.
    Unreachable,
    /// The provider's rate limit refused the request after the harness's retries.
    RateLimited,
    /// The account's usage window is spent.
    UsageLimit,
    /// The provider doesn't offer the model to this account.
    ModelUnavailable,
    /// The harness needs the user to sign in again.
    SignIn,
    /// The account's billing or standing refused the request.
    Billing,
    /// The harness's CLI isn't installed on this machine.
    NotInstalled,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TurnState {
    Idle,
    Submitted,
    Running,
    Settled,
    Failed,
    Stopped,
    Interrupted,
    /// The harness may or may not have taken the turn, so it is never resent; also any state
    /// from a newer peer.
    #[default]
    #[serde(other)]
    Unknown,
}

/// A text extension of an Assistant or Reasoning block (CH23).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionAppend {
    pub block_id: String,
    /// The text length the subscriber must hold, in UTF-16 code units.
    pub from: u64,
    pub append: String,
}

/// What a `session` subscriber receives for a cursor, tagged by `kind`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum SessionSync {
    /// Nothing changed since `revision`.
    Unchanged { revision: u64 },
    /// The session; on a windowed subscription only its latest turns' blocks, from `window`'s
    /// first block.
    Snapshot {
        value: HostSession,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<SnapshotWindow>,
    },
    /// The changes since `base`: the session without its blocks, the whole block order when it
    /// changed since `base` (absent, the order is the base's), and the blocks that changed.
    Delta {
        base: u64,
        value: HostSession,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        block_ids: Option<Vec<String>>,
        blocks: Vec<Arc<Block>>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        appends: Vec<SessionAppend>,
    },
    #[serde(other)]
    Unknown,
}

/// Which blocks a windowed snapshot holds (D335): those from `firstBlockId`, absent for a session
/// without blocks. `hasOlder` says blocks come before it, which `sessions.history` pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotWindow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_block_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_older: bool,
}

/// A change to the session list, tagged by `kind`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum SessionsListEvent {
    Upsert {
        session: Box<HostSessionSummary>,
    },
    Remove {
        session_id: String,
    },
    #[serde(other)]
    Unknown,
}

/// The result of a session command: the revision it produced (D81).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CommandReceipt {
    pub command_id: String,
    pub session_id: String,
    pub revision: u64,
}

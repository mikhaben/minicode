use super::*;

/// `sessions.create` params: a session for a project, optionally with its first message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionCreateParams {
    #[schemars(length(min = 1, max = 128))]
    pub project_id: String,
    pub harness: HarnessId,
    #[schemars(length(min = 1, max = 200))]
    pub model: String,
    /// At most 20 settings. Keys are letters and digits starting with a letter, at most 64
    /// characters; values are at most 128 characters.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(extend("maxProperties" = 20))]
    pub model_settings: BTreeMap<String, String>,
    pub runtime_mode: RuntimeMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_message: Option<SessionMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<SessionPresentation>,
    /// The checkout the session works in: one of the project's registered worktrees whose folder
    /// exists. Absent, empty or the project's own folder, the session works in the project's
    /// folder. Fails `bad_request` with reason `worktree_cwd_invalid` for a value holding NUL and
    /// `worktree_unavailable` for a folder that isn't an available worktree of the project, and
    /// `conflict` with reason `project_moved` when the project's folder changed meanwhile. A
    /// selected create is answered once its worktree is checked and the session admitted, without
    /// holding the connection's later commands; a repeat of its `commandId` replays the first
    /// outcome, also once the worktree is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 4096))]
    pub worktree_cwd: Option<String>,
    /// With `worktreeCwd`, the worktree's temporary `mc/<8 lowercase letters or digits>` branch,
    /// which the first message's generated name replaces. Fails `bad_request` with reason
    /// `auto_worktree_branch_invalid` for another form or without `worktreeCwd`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_worktree_branch: Option<String>,
    /// The session's agent mode from its creation on, so an `initialMessage` already runs in it;
    /// absent, `orchestrate`. A child another session starts takes the mode its parent gave it
    /// instead. Fails `invalid_params` for an unknown mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_mode: Option<AgentModeSetting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objectives: Option<Vec<String>>,
    /// Attributes the session starts with in the caller's namespace, `app:<app>` (K7), written
    /// with the session before its first message is admitted. Limits as on `sessions.update`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, AttrValue>,
    /// The session never continues on the machine's fallback models (`models.fallbacks`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub fallback_disabled: bool,
    /// The models the session continues on instead of the machine's `models.fallbacks`, in
    /// order (D425); empty, the machine's. At most 5, else `limit_exceeded`
    /// (`fallback_models`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_models: Vec<FallbackModel>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.selectWorktree` params: exactly one of `worktreePath` and `mode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionSelectWorktreeParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    /// A registered worktree of the session's project whose folder exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 4096))]
    pub worktree_path: Option<String>,
    /// For a conversation not started yet: where its first message runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<WorkspaceMode>,
    /// With `mode: worktree`, the commit-ish its worktree starts at; `HEAD` when never given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 4096))]
    pub base: Option<String>,
    /// With `worktreePath`, the worktree's temporary `mc/<8 lowercase letters or digits>` branch:
    /// prepares an unstarted conversation's first message in it, keeping its draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_worktree_branch: Option<String>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// An attribute value (K7): a string, a signed 64-bit integer or a boolean. Decimals, larger
/// integers, arrays, objects and null fail decoding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum AttrValue {
    Bool(bool),
    Int(i64),
    Text(String),
}

/// A session's attributes: writer namespace, then key, then value (K7).
pub type Attributes = BTreeMap<String, BTreeMap<String, AttrValue>>;

/// An exact match on one attribute; values of another type never match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AttributeFilter {
    pub namespace: String,
    pub key: String,
    pub value: AttrValue,
}

/// What a new session starts with besides its settings: its own title, the work item it is
/// linked to, and the inbox item an Ask conversation is about.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionPresentation {
    /// A title no first message replaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 200))]
    pub title: Option<String>,
    /// Makes the session the Ask conversation of this inbox item (D185).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_ask: Option<InboxAskContext>,
    /// The issue or pull request the session is linked to before its first message, as
    /// `sessions.update` sets it; fails `bad_request` with reason `work_item_mismatch` when it
    /// isn't the item its URL names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_work_item: Option<LinkedWorkItem>,
}

/// A message to send: text, attachments, a note card, or several of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionMessage {
    #[schemars(length(max = 256_000))]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 20))]
    pub attachments: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<MessagePresentation>,
    /// As on `sessions.send`: the first message waits out its Undo window; the session is created
    /// at once (D276).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_ms: Option<u32>,
}

/// `sessions.send` params: a turn for the session. It needs text, an attachment, a draft or a
/// card. A harness that runs `/name` commands itself gets such a message as typed, without its
/// cards.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionSendParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(max = 256_000))]
    pub text: String,
    /// Ignored when `draftBlockId` names a draft with attachments, which go instead.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 20))]
    pub attachments: Vec<Attachment>,
    /// The draft this message sends; every draft is removed either way. Fails `not_found` for a
    /// block that isn't a draft of the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 128))]
    pub draft_block_id: Option<String>,
    /// A note card and context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<MessagePresentation>,
    /// Asks for a new title from this message after the first turn.
    #[serde(default, skip_serializing_if = "is_false")]
    pub refresh_title: bool,
    /// The sending device's follow-up choice, which the message keeps if it goes back to the
    /// queue; absent, the machine's `sessions.followUpBehavior` decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<FollowUpBehavior>,
    /// The user's Undo window in ms, 1 to 10,000 (D276): the machine checks the message now,
    /// keeps it as `Session.sending` and sends it only once the window ends, as this command
    /// would then. Only a person's own message has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_ms: Option<u32>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.configure` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionConfigureParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 200))]
    pub model: String,
    /// At most 20 settings, as in `sessions.create`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(extend("maxProperties" = 20))]
    pub model_settings: BTreeMap<String, String>,
    pub runtime_mode: RuntimeMode,
    /// Absent keeps the session's harness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessId>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.draft` params: text, attachments or both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionDraftParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(max = 256_000))]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 20))]
    pub attachments: Vec<Attachment>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.removeDraft` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionRemoveDraftParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub draft_block_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.compact` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionCompactParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.editLastTurn` params: the replacement message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionEditLastTurnParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(max = 256_000))]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 20))]
    pub attachments: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<MessagePresentation>,
    /// As on `sessions.send` (D276).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_ms: Option<u32>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.keepQuestionOpen` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionKeepQuestionOpenParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub run_id: String,
    pub request_id: RequestId,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.usageLimit.update` params: at least one change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionUsageLimitUpdateParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    /// Clears the limit.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dismiss: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_at_reset: Option<bool>,
    /// In ms since the Unix epoch; ignored when the harness reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// A field that is present, `null` included: `Some(None)` for `null`, `Some(Some(_))` for a value.
/// An absent field stays `None` through `#[serde(default)]`.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(deserializer).map(Some)
}

/// `sessions.queue` params: text, attachments, a note card, or several of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionQueueParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(max = 256_000))]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 20))]
    pub attachments: Vec<Attachment>,
    /// Its note card goes with it; other fields are ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<MessagePresentation>,
    /// Whether it joins a running turn (`steer`) or waits for it (`queue`), as the sending device
    /// chose; absent, the machine's `sessions.followUpBehavior` decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<FollowUpBehavior>,
    /// As on `sessions.send` (D276).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_ms: Option<u32>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.steer` params: text, attachments, a note card, or several of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionSteerParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(max = 256_000))]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 20))]
    pub attachments: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<MessagePresentation>,
    /// As on `sessions.send` (D276).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_ms: Option<u32>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.queue.update` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionQueueUpdateParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub queue_id: String,
    #[schemars(length(max = 256_000))]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 20))]
    pub attachments: Option<Vec<Attachment>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<QueuedMessageBaseline>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionQueueMoveParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub queue_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 128))]
    pub before_queue_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.queue.remove` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionQueueRemoveParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub queue_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<QueuedMessageBaseline>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// The queued message an edit started from: the command goes through only while the message
/// still has this text and these files, in this order. A file is the same when its `blobId` and
/// `path` are; its name, type and size don't count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueuedMessageBaseline {
    #[schemars(length(max = 256_000))]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 20))]
    pub attachments: Vec<Attachment>,
}

/// The params of the commands that name one queued message: `sessions.queue.hold`, `.release`,
/// `.steer` and `.forceSteer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionQueueEntryParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub queue_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.queue.resume` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionQueueResumeParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.cancel` params: stops the session's running turn `runId`, or, without it, whatever
/// the session runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionCancelParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 128))]
    pub run_id: Option<String>,
    /// Also stops whatever each attached session below it runs, its agents and theirs (D283).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<bool>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.approve` params: allows or denies a permission request of turn `runId`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionApproveParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub run_id: String,
    pub request_id: RequestId,
    /// `allow` or `deny`.
    pub decision: ApprovalDecision,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.nativeAgents.stop` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionNativeStopParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub agent_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub execution_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.nativeAgents.message` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionNativeMessageParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub agent_id: String,
    pub intent: NativeMessageIntent,
    /// For `steer` the running execution, for `start` the ended one it follows.
    #[schemars(length(min = 1, max = 128))]
    pub execution_id: String,
    pub text: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NativeMessageIntent {
    Steer,
    Start,
    /// Refused, never guessed.
    #[serde(other)]
    Unknown,
}

/// `sessions.nativeAgents.approve` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionNativeApproveParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub agent_id: String,
    /// The execution that asks.
    #[schemars(length(min = 1, max = 128))]
    pub execution_id: String,
    pub request_id: RequestId,
    /// `allow` or `deny`.
    pub decision: ApprovalDecision,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.nativeAgents.answer` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionNativeAnswerParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub agent_id: String,
    /// The execution that asks.
    #[schemars(length(min = 1, max = 128))]
    pub execution_id: String,
    pub request_id: RequestId,
    pub reply: QuestionReply,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.answer` params: answers or skips a question of turn `runId`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionAnswerParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub run_id: String,
    pub request_id: RequestId,
    pub reply: QuestionReply,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// The user's reply to a question, tagged by `kind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum QuestionReply {
    Skipped,
    Answered {
        /// The chosen option ids per question id. Keys, option ids and entry counts are bounded
        /// by the harness input record size and must match the pending questions.
        answers: BTreeMap<String, Vec<String>>,
        /// Written answers per question id, at most 10,000 characters each.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        custom: BTreeMap<String, String>,
        /// Files that go with a written answer, per question id, at most 20 each, shaped as a
        /// message's attachments. The agent reads their paths on this machine after the written
        /// text, as it does a message's files.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        files: BTreeMap<String, Vec<Attachment>>,
    },
    #[serde(other)]
    Unknown,
}

/// `sessions.update` params: the session, and the fields that change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionUpdateParams {
    #[schemars(length(min = 1, max = 128))]
    pub project_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    /// Not blank, at most 200 characters; stored trimmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 200))]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    /// The user approved stopping work: with `archived: true`, the daemon first stops the session
    /// and the attached sessions below it, and archives them once they have stopped. Without it,
    /// archiving a session where any of them works fails `conflict` with reason `session_working`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_working: Option<bool>,
    /// `null` clears the link.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub linked_work_item: Option<Option<LinkedWorkItem>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub fallback_models: Option<Option<Vec<FallbackModel>>>,
    /// Keys of the caller's namespace, `app:<app>` (K7), to set, or with `null` to remove.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, Option<AttrValue>>,
    /// The revision the patch is for; another stored revision fails `conflict` with reason
    /// `revision_mismatch` and the stored revision as `current`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.delete` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionDeleteParams {
    #[schemars(length(min = 1, max = 128))]
    pub project_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// The session `sessions.delete` deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionDeleteResult {
    pub session_id: String,
    pub deleted: bool,
    /// The automations the delete turned off because they deliver into the session or an
    /// attached session below it (D423).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paused_automations: Vec<AutomationSender>,
}

/// `sessions.update`'s answer: the session's summary, and with an archive the automations it
/// turned off because they deliver into the session or an attached session below it (D423).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionUpdateResult {
    #[serde(flatten)]
    pub session: HostSessionSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paused_automations: Vec<AutomationSender>,
}

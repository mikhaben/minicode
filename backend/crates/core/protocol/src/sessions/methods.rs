use super::*;

/// `sessions.create`: a session for a project, and with `initialMessage` its first turn, in one
/// admission under one receipt. Answers once the admission is saved, with the session's id and
/// revision. Fails `busy` with reason `update_reserved` while an update is reserved, `not_found`
/// for an unknown project, `unavailable` with reason `harness_unavailable` when this machine
/// doesn't run the harness, `bad_request` with `model_harness_mismatch` for a model id prefixed
/// with another harness this machine runs and `model_missing` for a bare prefix (`codex:`), and
/// for a first turn as `sessions.send` does. A model id the catalog doesn't list is accepted.
pub struct SessionsCreate;

impl Method for SessionsCreate {
    const NAME: &'static str = "sessions.create";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionCreateParams;
    type Result = CommandReceipt;
}

/// `sessions.selectWorktree` (`MC/host/modules/sessions/engine.ts:870-930`): moves a session to
/// a registered worktree of its project, or records where an unstarted conversation's first
/// message runs. An unstarted conversation, or one whose worktree was removed, changes in place:
/// a removed one keeps its transcript and starts a fresh harness conversation.
/// A started conversation stays where it is and the receipt names a new session there. Git
/// checks the worktree after admission, so the connection's next command doesn't wait for it; a
/// repeated `commandId` replays the first outcome, also once the worktree is gone. Fails
/// `bad_request` with reason `select_worktree_invalid` for params that name neither or both of
/// `worktreePath` and `mode`, `worktree_unavailable` for a folder that isn't a present registered
/// worktree of the project, `auto_worktree_branch_mismatch` when an automatic branch isn't the
/// worktree's or the conversation started, and `workspace_mode_fixed` for a mode change once the
/// conversation's workspace is fixed; `busy` with reason `session_changed` while the session
/// moved projects or its project switches branch, `session_busy` while it or an attached session
/// runs, or it holds queued messages, and while a removal holds the folder; `not_found` for an
/// unknown session.
pub struct SessionsSelectWorktree;

impl Method for SessionsSelectWorktree {
    const NAME: &'static str = "sessions.selectWorktree";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionSelectWorktreeParams;
    type Result = CommandReceipt;
}

/// `sessions.send`: a turn for the session; its user block's id is the `commandId`. Answers once
/// the turn is admitted, not when it ends. Fails `busy` with reason `session_running` while a turn
/// runs, `busy` with `update_reserved` while an update is reserved, `conflict` with
/// `resume_in_use` when another live session holds its harness conversation, `conflict` with
/// `block_id_in_use` when a block of the session already has the `commandId` as its id,
/// `unavailable` with `harness_unavailable`, and `not_found` for an unknown session or an upload
/// this machine doesn't hold.
pub struct SessionsSend;

impl Method for SessionsSend {
    const NAME: &'static str = "sessions.send";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionSendParams;
    type Result = CommandReceipt;
}

/// `sessions.cancel`: stops turn `runId`; the turn then settles as stopped. Without `runId` it
/// stops whatever the session runs: its running turn, else the background work its agent left
/// running, which ends without a turn. Fails `conflict` with reason `stale_run` unless `runId` is
/// the session's running turn, or, without one, when the session runs neither. With `agents`, it
/// also stops what every attached session below it runs, and the reports of the agents it
/// stopped wait for the user's next turn in the session they go to, or at the tree's root
/// (D283); it then fails
/// `stale_run` only when nothing in that tree runs.
pub struct SessionsCancel;

impl Method for SessionsCancel {
    const NAME: &'static str = "sessions.cancel";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionCancelParams;
    type Result = CommandReceipt;
}

/// `sessions.approve`: allows or denies a permission request of turn `runId`. Fails `conflict`
/// with reason `stale_run` for another turn and `already_resolved` for a decided request.
pub struct SessionsApprove;

impl Method for SessionsApprove {
    const NAME: &'static str = "sessions.approve";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionApproveParams;
    type Result = CommandReceipt;
}

/// `sessions.answer`: answers or skips the question turn `runId` waits on. Fails `conflict` with
/// reason `stale_run` for another turn and `already_resolved` when the question isn't open.
pub struct SessionsAnswer;

impl Method for SessionsAnswer {
    const NAME: &'static str = "sessions.answer";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionAnswerParams;
    type Result = CommandReceipt;
}

/// `sessions.nativeAgents.stop`: stops execution `executionId` of the session's native subagent
/// `agentId`, and nothing else (D312). The user's only. Fails `not_found` with reason
/// `native_agent_not_found`, `unsupported` with `native_unsupported` when its profile has no Stop,
/// `unavailable` with `native_unavailable` when no process reaches it, and `conflict` with
/// `native_stale` unless that execution is the one it runs. The receipt is the admission; what the
/// harness made of it, and how the execution ended, follow in `Session.nativeAgents`.
pub struct SessionsNativeAgentsStop;

impl Method for SessionsNativeAgentsStop {
    const NAME: &'static str = "sessions.nativeAgents.stop";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionNativeStopParams;
    type Result = CommandReceipt;
}

/// `sessions.nativeAgents.message`: a message of the user's to a native subagent, with its
/// intent explicit: `steer` adds it to running execution `executionId` and never starts one,
/// `start` begins a new execution after ended execution `executionId` and never steers. Fails as
/// `sessions.nativeAgents.stop` does, with `native_unsupported` for an intent its profile lacks.
pub struct SessionsNativeAgentsMessage;

impl Method for SessionsNativeAgentsMessage {
    const NAME: &'static str = "sessions.nativeAgents.message";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionNativeMessageParams;
    type Result = CommandReceipt;
}

/// `sessions.nativeAgents.approve`: allows or denies the permission request `requestId` a native
/// subagent waits on, whether or not the session runs a turn. The user's only; the first answer
/// wins and a later one fails `conflict` with `already_resolved`.
pub struct SessionsNativeAgentsApprove;

impl Method for SessionsNativeAgentsApprove {
    const NAME: &'static str = "sessions.nativeAgents.approve";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionNativeApproveParams;
    type Result = CommandReceipt;
}

/// `sessions.nativeAgents.answer`: answers or skips the question `requestId` a native subagent
/// waits on, as `sessions.nativeAgents.approve` does a permission request.
pub struct SessionsNativeAgentsAnswer;

impl Method for SessionsNativeAgentsAnswer {
    const NAME: &'static str = "sessions.nativeAgents.answer";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionNativeAnswerParams;
    type Result = CommandReceipt;
}

/// `sessions.configure`: the session's model, its settings and runtime mode, and optionally its
/// harness and account, for the next turn; a running turn keeps what it started with and is
/// never stopped for it, and messages sent meanwhile wait for it to end (D243). A harness switch
/// relabels the title and starts a new conversation: after a turn was sent, the old one is kept
/// as the session's `handoff`, which the next turn hands to the new harness; picking the harness
/// a handoff came from before a turn is sent goes back to that conversation. While idle, a
/// harness or account change stops the harness process. Fails `unavailable` with reason
/// `harness_unavailable` for a harness this machine doesn't run, `bad_request` with
/// `model_harness_mismatch` or `model_missing` for a model as `sessions.create` refuses it, and
/// `busy` with `session_running` for an account change while the running turn uses that harness.
pub struct SessionsConfigure;

impl Method for SessionsConfigure {
    const NAME: &'static str = "sessions.configure";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionConfigureParams;
    type Result = CommandReceipt;
}

/// `sessions.setAgentMode`: what the session's agent may do through `minicode-cli` from its next
/// turn on (D237): `operator`, `orchestrate` or `off`. The session's running turn loses its CLI
/// access at once. Fails `bad_request` with reason `attached_session` for `operator` or
/// `orchestrate` on a child another session started, `invalid_params` for an unknown mode, and
/// `conflict` with `session_retiring` while a deletion retires it.
pub struct SessionsSetAgentMode;

impl Method for SessionsSetAgentMode {
    const NAME: &'static str = "sessions.setAgentMode";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionSetAgentModeParams;
    type Result = AgentModeReceipt;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionSetAgentModeParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    pub mode: AgentModeSetting,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// A mode change's receipt and the mode the session now has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentModeReceipt {
    #[serde(flatten)]
    pub receipt: CommandReceipt,
    pub agent_mode: AgentModeSetting,
}

pub struct SessionsAddObjective;

impl Method for SessionsAddObjective {
    const NAME: &'static str = "sessions.addObjective";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionAddObjectiveParams;
    type Result = CommandReceipt;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionAddObjectiveParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    pub text: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

pub struct SessionsUpdateObjective;

impl Method for SessionsUpdateObjective {
    const NAME: &'static str = "sessions.updateObjective";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionUpdateObjectiveParams;
    type Result = CommandReceipt;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionUpdateObjectiveParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    pub objective_id: String,
    pub text: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

pub struct SessionsRemoveObjective;

impl Method for SessionsRemoveObjective {
    const NAME: &'static str = "sessions.removeObjective";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionRemoveObjectiveParams;
    type Result = CommandReceipt;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionRemoveObjectiveParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    pub objective_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.draft`: saves a message for later as a draft user block, whose id is the
/// `commandId`; an empty session takes its title from it. Fails `busy` with `session_running`
/// while a turn runs and `conflict` with `draft_exists` when the session has a draft.
pub struct SessionsDraft;

impl Method for SessionsDraft {
    const NAME: &'static str = "sessions.draft";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionDraftParams;
    type Result = CommandReceipt;
}

/// `sessions.removeDraft`: removes a draft; the title stays. Fails `not_found` for a block that
/// isn't a draft of the session.
pub struct SessionsRemoveDraft;

impl Method for SessionsRemoveDraft {
    const NAME: &'static str = "sessions.removeDraft";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionRemoveDraftParams;
    type Result = CommandReceipt;
}

/// `sessions.compact`: a turn that compacts the harness's context, shown as the user block
/// `/compact`; drafts are removed. Fails as `sessions.send` does, and `unsupported` with reason
/// `compact_unsupported` for a harness that can't compact.
pub struct SessionsCompact;

impl Method for SessionsCompact {
    const NAME: &'static str = "sessions.compact";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionCompactParams;
    type Result = CommandReceipt;
}

/// `sessions.editLastTurn`: replaces the last user turn: the harness drops it from its
/// conversation, the transcript drops it and what followed, and the new text runs as a turn. When
/// the harness refuses, the transcript is restored and the turn fails with its reason. Fails as
/// `sessions.send` does, and `unsupported` with reason `rewind_unsupported` for a harness that
/// can't drop a turn or `nothing_to_edit` when the last turn can't be edited (a question or a
/// queue waits, the turn carries cards or context, or the conversation was handed over).
pub struct SessionsEditLastTurn;

impl Method for SessionsEditLastTurn {
    const NAME: &'static str = "sessions.editLastTurn";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionEditLastTurnParams;
    type Result = CommandReceipt;
}

/// `sessions.keepQuestionOpen`: keeps a question the harness would answer by itself at its
/// deadline waiting for the user. Fails `conflict` with `stale_run` for another turn,
/// `already_resolved` when the question isn't open, and `unsupported` with `no_timed_question`
/// when it has no deadline.
pub struct SessionsKeepQuestionOpen;

impl Method for SessionsKeepQuestionOpen {
    const NAME: &'static str = "sessions.keepQuestionOpen";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionKeepQuestionOpenParams;
    type Result = CommandReceipt;
}

/// `sessions.usageLimit.update`: dismisses the session's usage limit, or sets whether to continue
/// once it resets and when it resets; a reset time the harness reported is kept. Fails
/// `bad_request` when it changes nothing.
pub struct SessionsUsageLimitUpdate;

impl Method for SessionsUsageLimitUpdate {
    const NAME: &'static str = "sessions.usageLimit.update";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionUsageLimitUpdateParams;
    type Result = CommandReceipt;
}

/// `sessions.queue`: adds a message to the end of the session's queue, under the `commandId` as
/// its id. A Queue head waits until the whole turn settles. A Steer head may join a running turn
/// when the harness supports it; `followUp` overrides `sessions.followUpBehavior`. Entries stay
/// FIFO unless explicitly selected with `sessions.queue.steer`. While a turn still runs on a
/// harness the session has since switched from, all entries wait for that turn to settle.
pub struct SessionsQueue;

impl Method for SessionsQueue {
    const NAME: &'static str = "sessions.queue";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionQueueParams;
    type Result = CommandReceipt;
}

/// `sessions.queue.update`: replaces a queued message's text. Fails `not_found` for an id the
/// queue doesn't hold, `forbidden` with reason `queue_held` while another client holds it,
/// `unsupported` with reason `agent_message` for another session's message, `conflict` with
/// reason `queued_message_changed` when `expected` no longer matches the message, the message
/// as the machine has it in the error's `current`, and `bad_request` when it would leave neither
/// text nor attachments.
pub struct SessionsQueueUpdate;

impl Method for SessionsQueueUpdate {
    const NAME: &'static str = "sessions.queue.update";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionQueueUpdateParams;
    type Result = CommandReceipt;
}

/// `sessions.queue.remove`: removes a queued message. Fails as `sessions.queue.update` does,
/// `unsupported` with reason `agent_message` and `queued_message_changed` included.
pub struct SessionsQueueRemove;

impl Method for SessionsQueueRemove {
    const NAME: &'static str = "sessions.queue.remove";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionQueueRemoveParams;
    type Result = CommandReceipt;
}

pub struct SessionsQueueMove;

impl Method for SessionsQueueMove {
    const NAME: &'static str = "sessions.queue.move";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionQueueMoveParams;
    type Result = CommandReceipt;
}

/// `sessions.queue.hold`: the calling client holds a queued message while it edits it, as
/// `editingQueuedMessageId`; a held head isn't sent. A session has one hold at most, and it ends
/// on `sessions.queue.release`, when its message is steered or removed, or when the client
/// disconnects. Fails `unsupported` with reason `agent_message` for another session's message,
/// `forbidden` with reason `queue_held` while another client holds the queue, `forbidden` with
/// `client_required` without a client, and `not_found` for an id the queue doesn't hold.
pub struct SessionsQueueHold;

impl Method for SessionsQueueHold {
    const NAME: &'static str = "sessions.queue.hold";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionQueueEntryParams;
    type Result = CommandReceipt;
}

/// `sessions.queue.release`: ends the calling client's hold, and the head may go. Fails as
/// `sessions.queue.hold` does, and `bad_request` with reason `hold_mismatch` when the client holds
/// another message.
pub struct SessionsQueueRelease;

impl Method for SessionsQueueRelease {
    const NAME: &'static str = "sessions.queue.release";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionQueueEntryParams;
    type Result = CommandReceipt;
}

/// `sessions.queue.resume`: restarts a queue a stop paused, through a turn that asks the harness
/// to continue; the head goes once that turn ends. Fails `busy` with reason `queue_not_paused`
/// unless the session is idle with a paused, non-empty queue, and as `sessions.send` does.
pub struct SessionsQueueResume;

impl Method for SessionsQueueResume {
    const NAME: &'static str = "sessions.queue.resume";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionQueueResumeParams;
    type Result = CommandReceipt;
}

/// `sessions.queue.steer`: takes a queued message out of the queue and sends it into the running
/// turn, as `sessions.steer` does. Fails `not_found` for an id the queue doesn't hold,
/// `unsupported` with reason `agent_message` for another session's message, `forbidden` with
/// reason `queue_held` while another client holds it, and as `sessions.steer` does.
pub struct SessionsQueueSteer;

impl Method for SessionsQueueSteer {
    const NAME: &'static str = "sessions.queue.steer";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionQueueEntryParams;
    type Result = CommandReceipt;
}

/// `sessions.queue.forceSteer` (D274): moves a queued message to the queue's head and stops the
/// running turn, which then settles without pausing the queue, so the message goes as the next
/// turn. One the harness already took into the stopped turn is not sent again; one whose fate
/// the harness can't tell is never sent again (D214). Without a running turn, the message goes
/// at once, a paused queue going on. A second call while the stop is under way changes nothing.
/// Fails `not_found` for an id the queue doesn't hold, `unsupported` with reason
/// `agent_message` for another session's message, `forbidden` with reason `queue_held` while
/// another client holds it, and `busy` with reason `session_busy` while a queued message's
/// delivery is uncertain.
pub struct SessionsQueueForceSteer;

impl Method for SessionsQueueForceSteer {
    const NAME: &'static str = "sessions.queue.forceSteer";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionQueueEntryParams;
    type Result = CommandReceipt;
}

/// `sessions.reset` (D336): the user forgets the session's conversation for what comes next.
/// Its transcript stays and shows a notice of kind `reset`; the session's next turn starts a new
/// conversation of its harness, and no prompt, handoff, edit of the last turn or agent's read of
/// its own session reaches past that notice. Admitted only while the session is idle: otherwise
/// `busy` with reason `session_busy`, the message naming what it waits for. The session's
/// watchers hear of it as a passive notice. Agents can't reset a session.
pub struct SessionsReset;

impl Method for SessionsReset {
    const NAME: &'static str = "sessions.reset";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionResetParams;
    type Result = CommandReceipt;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionResetParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.fork`: creates a new top-level session carrying a copy of this session's
/// conversation, model, settings, runtime mode, instructions and working copy, titled
/// `<title> (fork)`. The original stays untouched, and attachments and generated images survive
/// deletion of either chat. Fails `unsupported` with reason `fork_unsupported` for apps that do
/// not support forking, `forbidden` with `user_only` for agent callers, `bad_request` with
/// `session_empty` for an empty chat or `ask_session` for an Ask session, `busy` with
/// `session_running`, `session_needs_input` or `session_sending` while a turn runs, an approval
/// or question waits, or a message sits in its Undo window, and `not_found` for an unknown
/// session.
pub struct SessionsFork;

impl Method for SessionsFork {
    const NAME: &'static str = "sessions.fork";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionForkParams;
    type Result = CommandReceipt;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionForkParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.undoSend` (D276): takes back a message in its Undo window (`Session.sending`)
/// before it goes, or clears one the machine refused. Nothing else of the session changes, its
/// `updatedAt` included. Fails `conflict` with reason `already_sent` once the window ended and the
/// message went, and `not_found` with reason `sending_message_not_found` for an id the session
/// never had in its window.
pub struct SessionsUndoSend;

impl Method for SessionsUndoSend {
    const NAME: &'static str = "sessions.undoSend";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionUndoSendParams;
    type Result = CommandReceipt;
}

/// `sessions.undoSend` params: the session and the `commandId` of the message to take back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionUndoSendParams {
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub message_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `sessions.steer`: sends a message into the running turn. Its user block, whose id is the
/// `commandId`, is saved at once; the harness gets steers one after another. One the harness
/// never receives before the turn ends goes back to the queue's head, its user block leaving the
/// transcript, and the queue sends it as the next turn; one whose delivery the harness can't
/// confirm shows as an error the turn goes on after. While a turn still runs on a harness the
/// session has since switched from, the message goes first in the queue and that turn is stopped
/// instead. Fails `unsupported` with reason `steer_unsupported` for a harness that takes no input
/// mid-turn, `conflict` with `not_running` for a caller other than the user without a running turn
/// (a user's message then starts the next turn, as `sessions.send`), `bad_request` for a message that
/// starts with an agent mode command, which starts a turn of its own, and `busy` with
/// `update_reserved` or `branch_switch_in_progress` and `conflict` with `block_id_in_use` as
/// `sessions.send` does.
pub struct SessionsSteer;

impl Method for SessionsSteer {
    const NAME: &'static str = "sessions.steer";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionSteerParams;
    type Result = CommandReceipt;
}

/// `sessions.update`: the session's title, archived flag, linked work item and the caller's
/// attributes; an absent field stays as it is and `linkedWorkItem: null` clears the link. The
/// session keeps its `updatedAt`, so the change doesn't reorder lists, and no patch starts a turn.
/// Answers with the session's summary at its new revision; a repeated `commandId` answers its
/// first result before `expectedRevision` is checked. Attribute keys are 1 to 64 bytes
/// (`session_attribute_key_bytes`) of `a-z 0-9 . _ -`, starting with a letter or digit; a
/// namespace holds at most 32 keys (`session_attribute_keys`), a string value at most 1,024 bytes
/// (`session_attribute_value_bytes`), and a session at most 8 namespaces
/// (`session_attribute_namespaces`) and 16,384 bytes of encoded attributes
/// (`session_attribute_bytes`). Fails `bad_request` for a session of another project, a patch
/// that changes no field, a blank title, a malformed attribute key, or a linked item that isn't
/// the GitHub issue or pull request its `url` names; `limit_exceeded` for a title over 200
/// characters (`session_title_chars`) or an attribute limit; `conflict` (`revision_mismatch`) for
/// another revision than `expectedRevision`; `not_found` for an unknown session or another app's.
pub struct SessionsUpdate;

impl Method for SessionsUpdate {
    const NAME: &'static str = "sessions.update";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionUpdateParams;
    type Result = SessionUpdateResult;
}

/// `sessions.markSeen`: records that a client showed the session now, by the daemon's clock, and
/// answers that time. The session keeps its `updatedAt`, and its list emits the change; a session
/// is finished and not yet seen while `updatedAt` is after its `seenAt`. Not a command: a repeat
/// only moves `seenAt` again. Fails `bad_request` for a session of another project and `not_found`
/// for an unknown session.
pub struct SessionsMarkSeen;

impl Method for SessionsMarkSeen {
    const NAME: &'static str = "sessions.markSeen";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = SessionMarkSeenParams;
    type Result = SessionMarkSeenResult;
}

/// `sessions.markSeen` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionMarkSeenParams {
    #[schemars(length(min = 1, max = 128))]
    pub project_id: String,
    #[schemars(length(min = 1, max = 128))]
    pub session_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionMarkSeenResult {
    /// In ms since the Unix epoch.
    pub seen_at: i64,
}

/// `sessions.delete`: stops the session and the attached sessions under it, deletes it with its
/// transcript and the uploads and images only it used, and detaches its attached children, which
/// stay. While it runs, commands to those sessions fail `conflict` with reason
/// `session_retiring`. Its subscriptions end `not_found` and the project's list drops it. Fails
/// `bad_request` for a session of another project, `not_found` for an unknown session, and
/// `internal` when a turn doesn't settle after its harness is stopped.
pub struct SessionsDelete;

impl Method for SessionsDelete {
    const NAME: &'static str = "sessions.delete";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = SessionDeleteParams;
    type Result = SessionDeleteResult;
}

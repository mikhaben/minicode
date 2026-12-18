//! Automations and reminders (task 7.2, `MC/src/shared/contracts/backend/automations.ts`): what
//! starts an automation (a local time schedule or an event from a work provider), its definition,
//! its runs, the methods that change them and the `automations` topic, and the reminders a
//! conversation can carry. Absent fields take MC's defaults. Every enum that can grow decodes an
//! unknown value as `unknown`. All of it is local to this machine and callable by the webview.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::sessions::{Actor, AgentModeSetting, LinkedWorkItem, RuntimeMode, TurnFallback};
use super::settings::FallbackModel;
use super::traits::{Attrs, Method, Topic, TopicKind};
use super::{AppId, HarnessId};

/// How often a time trigger runs, in the daemon's local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AutomationScheduleKind {
    /// Every hour at `minute`.
    Hourly,
    /// Every day at `time`.
    Daily,
    /// Monday to Friday at `time`.
    Weekdays,
    /// Every week on `dayOfWeek` at `time`.
    Weekly,
    /// When the trigger's `cron` expression matches.
    Cron,
    #[serde(other)]
    Unknown,
}

/// What starts an automation: a time schedule, or an event from one of the work providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AutomationTriggerKind {
    Time,
    Github,
    Gitlab,
    #[serde(other)]
    Unknown,
}

/// One trigger of an automation. A time trigger reads the schedule fields; an event trigger reads
/// `event` and the filters (`repos`, `repo`, `branch`, `actor`, `labels`, `ignoreBots`,
/// `ignoreDrafts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomationTrigger {
    #[serde(default)]
    pub id: String,
    pub kind: AutomationTriggerKind,
    /// The provider event an event trigger waits for.
    #[serde(default)]
    pub event: String,
    #[serde(default = "default_schedule_kind")]
    pub schedule_kind: AutomationScheduleKind,
    /// The minute of the hour an hourly trigger runs at, 0 to 59.
    #[serde(default)]
    pub minute: i64,
    /// `HH:MM`, 24-hour, the local time a daily, weekdays or weekly trigger runs at.
    #[serde(default = "default_time")]
    pub time: String,
    /// The day a weekly trigger runs on, 0 for Sunday to 6 for Saturday.
    #[serde(default = "default_day_of_week")]
    pub day_of_week: i64,
    /// The five-field expression a `cron` trigger runs on, in the machine's local time, at most 400
    /// bytes: `minute hour day month weekday`, with `*`, lists, ranges, steps and names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(default)]
    pub repos: Vec<String>,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub branch: String,
    /// Whose items count: `anyone`, the default, or one login, compared with the item's author
    /// ignoring case. An item whose author is unknown matches only `anyone`.
    #[serde(default = "default_actor")]
    pub actor: String,
    /// The event trigger's labels: an item with any one of them counts, ignoring case. Empty
    /// counts every item.
    #[serde(default)]
    pub labels: Vec<String>,
    /// An event trigger skips items the forge says a bot wrote; an item whose author is unknown
    /// still counts.
    #[serde(default)]
    pub ignore_bots: bool,
    /// An event trigger skips draft items. `draft_opened` and `issue_opened` refuse it.
    #[serde(default)]
    pub ignore_drafts: bool,
}

fn default_schedule_kind() -> AutomationScheduleKind {
    AutomationScheduleKind::Weekdays
}

fn default_time() -> String {
    "09:00".to_owned()
}

fn default_day_of_week() -> i64 {
    1
}

fn default_actor() -> String {
    "anyone".to_owned()
}

/// Where an automation's session works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AutomationWorkspaceMode {
    /// The project's own checkout.
    Current,
    /// A new worktree on an `mc/` branch for each new session.
    Worktree,
    /// The existing worktree `worktreeCwd`.
    Existing,
    #[serde(other)]
    Unknown,
}

/// Where a run stands. `waiting`, `pending` and `running` are unfinished; the rest are final.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AutomationRunStatus {
    /// An event run behind its automation's active limit, not launched until a slot frees.
    Waiting,
    Pending,
    Running,
    Succeeded,
    Failed,
    /// Missed beyond the grace period, or earlier occurrences the latest one replaced.
    Skipped,
    Cancelled,
    Interrupted,
    #[serde(other)]
    Unknown,
}

impl AutomationRunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            AutomationRunStatus::Waiting => "waiting",
            AutomationRunStatus::Pending => "pending",
            AutomationRunStatus::Running => "running",
            AutomationRunStatus::Succeeded => "succeeded",
            AutomationRunStatus::Failed => "failed",
            AutomationRunStatus::Skipped => "skipped",
            AutomationRunStatus::Cancelled => "cancelled",
            AutomationRunStatus::Interrupted => "interrupted",
            AutomationRunStatus::Unknown => "unknown",
        }
    }

    pub fn parse(raw: &str) -> AutomationRunStatus {
        match raw {
            "waiting" => AutomationRunStatus::Waiting,
            "pending" => AutomationRunStatus::Pending,
            "running" => AutomationRunStatus::Running,
            "succeeded" => AutomationRunStatus::Succeeded,
            "failed" => AutomationRunStatus::Failed,
            "skipped" => AutomationRunStatus::Skipped,
            "cancelled" => AutomationRunStatus::Cancelled,
            "interrupted" => AutomationRunStatus::Interrupted,
            _ => AutomationRunStatus::Unknown,
        }
    }
}

/// What started a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AutomationRunTrigger {
    Scheduled,
    Manual,
    Event,
    #[serde(other)]
    Unknown,
}

impl AutomationRunTrigger {
    pub fn as_str(self) -> &'static str {
        match self {
            AutomationRunTrigger::Scheduled => "scheduled",
            AutomationRunTrigger::Manual => "manual",
            AutomationRunTrigger::Event => "event",
            AutomationRunTrigger::Unknown => "unknown",
        }
    }
}

/// An automation as the user writes it (`AutomationUpsertSchema`). Every run of it in a session of
/// its own works with its `runtime_mode` (S51).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomationUpsert {
    /// 1 to 80 of `A-Z a-z 0-9 _ -`.
    pub id: String,
    /// At most 200 bytes.
    pub name: String,
    /// At most 256,000 characters, a session's prompt limit; with a target session, less the
    /// envelope a run delivered into it as a message adds.
    pub prompt: String,
    pub harness: HarnessId,
    pub model: String,
    #[serde(default)]
    pub model_settings: BTreeMap<String, String>,
    /// The project folder, or a `remote://` project on a connected machine.
    pub cwd: String,
    pub workspace_mode: AutomationWorkspaceMode,
    /// The existing worktree, with `workspaceMode: existing`; at most 1,000 bytes.
    #[serde(default)]
    pub worktree_cwd: String,
    /// The session folder new sessions go into; at most 80 bytes.
    #[serde(default)]
    pub session_folder_id: String,
    /// Send each run to the last run's session while it is idle in the same checkout.
    #[serde(default)]
    pub reuse_session: bool,
    /// What a run in a new chat or in a run session may do without asking; Full access when
    /// absent (S51). Direct delivery works with the target's own access.
    #[serde(default = "default_runtime_mode")]
    pub runtime_mode: RuntimeMode,
    #[serde(default = "default_trigger_kind")]
    pub trigger_kind: AutomationTriggerKind,
    #[serde(default)]
    pub trigger_event: String,
    pub schedule_kind: AutomationScheduleKind,
    pub minute: i64,
    pub time: String,
    pub day_of_week: i64,
    /// The first trigger's expression when it is a `cron` one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    /// 1 to 20 triggers.
    pub triggers: Vec<AutomationTrigger>,
    /// How late a scheduled run may still start, 0 to 43,200 minutes.
    pub missed_run_grace_minutes: i64,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// A session of the automation's app every run delivers into instead of a new chat (D422):
    /// the run works in its own run session attached below it, with this automation's settings,
    /// and the run session's final reply reaches it as this automation's message. When the run
    /// session can't be created or its first turn can't start, the prompt goes into the session
    /// itself, steering a running turn or starting one through its queue (D368). With it, `cwd`
    /// is that session's project folder on this machine, else `bad_request`. A new or changed
    /// target must be live; archiving or deleting it pauses the automation (D423).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_session_id: Option<String>,
    /// The commit-ish a `worktree` run's new branch starts at; absent, `HEAD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_base: Option<String>,
    /// The title of the sessions runs start, at most 200 characters (`session_title_chars`);
    /// absent, one from the automation's name, or the harness's name on an event run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The agent mode of the sessions runs start, `orchestrate` or `off`; absent, `orchestrate`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_mode: Option<AgentModeSetting>,
    /// The mascot of the sessions runs start, in the app's attributes: 1 to 32 of `a-z 0-9 -`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mascot: Option<String>,
    /// The session whose agent created it through `minicode-cli`. Only the daemon sets it for an
    /// agent; a client saving the automation sends back what it read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_session_id: Option<String>,
    /// The models its runs continue on, in order, when this model can't serve a turn: exactly
    /// this list, and none when it is empty. At most 5, each a model of its harness's catalog,
    /// else `bad_request` naming it. Absent when creating, a copy of the machine's
    /// `models.fallbacks` at that moment; absent when saving an existing automation, the list it
    /// holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_models: Option<Vec<FallbackModel>>,
}

fn default_trigger_kind() -> AutomationTriggerKind {
    AutomationTriggerKind::Time
}

fn default_enabled() -> bool {
    true
}

fn default_runtime_mode() -> RuntimeMode {
    RuntimeMode::FullAccess
}

/// A saved automation: its definition, when it was saved, and how its latest run went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Automation {
    #[serde(flatten)]
    pub definition: AutomationUpsert,
    /// The app that owns the automation and the sessions it starts (K1).
    pub app: AppId,
    /// The next scheduled run the daemon computed; absent when the automation is off or has no
    /// time trigger.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_status: Option<AutomationRunStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_session_id: Option<String>,
    /// The connected machine `lastSessionId` is on; absent for a session on this machine. A run
    /// reuses the last session only in the environment its definition names now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_session_environment_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    /// Where runs go when `targetSessionId` names a session: that session, its title and whether
    /// it is live, archived or deleted. Absent when every run starts a new session. The daemon
    /// reads it anew each time it answers the automation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_session: Option<AutomationTargetSession>,
    /// The latest failed or undelivered run nobody dismissed since its last success (D424).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<AutomationFailure>,
    /// Why the daemon paused it; absent when it runs, or when a person or an agent paused it.
    /// Enabling clears it (D423, D424).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_cause: Option<AutomationPauseCause>,
    /// Its failed runs since its last successful one or its last enabling; at 3 the daemon pauses
    /// it with `repeatedFailures` (D424). A run a daemon restart interrupted is a `failure` but
    /// neither counts nor resets it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub failed_in_a_row: u32,
    /// What it is doing now, which the daemon reads anew each time it answers the automation.
    #[serde(default)]
    pub status: AutomationStatus,
    /// One of its runs is pending or running now, whether it is enabled or not.
    #[serde(default, skip_serializing_if = "is_false")]
    pub run_in_progress: bool,
    /// The trouble it shows until someone resolves it, which the daemon reads anew each time it
    /// answers the automation; absent when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<AutomationIssue>,
}

/// An automation's undismissed failure, while its status is `failed` or `paused` after repeated
/// failures, or its lost target, while its status is `brokenDeleted` or `brokenArchived`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomationIssue {
    pub kind: AutomationIssueKind,
    /// When it arose, in ms since the Unix epoch: when the failed run ended, or when the target
    /// was archived or deleted. `automations.markIssueSeen` names the issue by it.
    pub at: i64,
    /// Nobody has marked it seen; a newer issue of the same automation is unseen again.
    pub unseen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AutomationIssueKind {
    Failure,
    LostTarget,
    #[serde(other)]
    Unknown,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// Why the daemon paused an automation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AutomationPauseCause {
    /// The session it delivers into was archived or deleted (D423).
    TargetLost,
    /// Three of its runs in a row failed (D424).
    RepeatedFailures,
    #[serde(other)]
    Unknown,
}

/// An automation's state as every app shows it (D424), the first that holds of: its target
/// deleted, its target archived, paused, enabled with a run in progress, enabled with an
/// undismissed failure, enabled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AutomationStatus {
    /// The session it delivers into was deleted: it can't run until it is retargeted.
    BrokenDeleted,
    /// The session it delivers into is archived: it can't run until it is retargeted or the
    /// session restored.
    BrokenArchived,
    /// Turned off; `pauseCause` says when the daemon did it.
    Paused,
    Running,
    /// Its latest run failed and nobody dismissed it.
    Failed,
    #[default]
    Ok,
    #[serde(other)]
    Unknown,
}

/// The occurrences a skipped run stands for: how many (more than this when `capped`), the first
/// and the last, in ms since the Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MissedRuns {
    pub count: u64,
    pub capped: bool,
    pub first: i64,
    pub last: i64,
}

/// One run of an automation (`AutomationRunSchema`). Times are ms since the Unix epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomationRun {
    pub id: String,
    pub automation_id: String,
    pub trigger: AutomationRunTrigger,
    /// The occurrence it runs for: the scheduled time, or when it was asked for.
    pub scheduled_for: i64,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<i64>,
    pub status: AutomationRunStatus,
    /// The connected machine a run of a `remote://` project launches on, fixed from the
    /// definition its launch read before anything happens there; absent for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The target session an agent's run was admitted for (D353): its launch fails when the
    /// automation no longer sends there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admitted_target: Option<String>,
    /// The id a targeted run's message waits under in its target session's queue once its
    /// `sessions.queue` committed (D352): the queue command's id, then the id of each turn or steer
    /// of it the harness never got, under which it went back to the queue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_as: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The event an event run claimed, once per automation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_kind: Option<AutomationTriggerKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    /// What the run sends; `automations.runs.list` leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_work_item: Option<LinkedWorkItem>,
    /// What a skipped run stands for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missed: Option<MissedRuns>,
    /// Each time the run's model couldn't serve its turn and its session continued on a fallback
    /// model, in order; the last `to` is the model that finished it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallbacks: Vec<TurnFallback>,
    /// How the run reached its destination, once its launch chose: absent before that, and for
    /// a run that never launched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<AutomationRunPath>,
    /// On a `direct` run, the id of its message in the target session's feed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// The session the run worked in or delivered into, with its title and state, which
    /// `automations.runs.list` reads anew on every answer; a deleted one keeps its last title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<AutomationTargetSession>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// How a run reached its destination (D422).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AutomationRunPath {
    /// It started or reused a session of its own, `sessionId`, for an automation without a
    /// target session.
    NewSession,
    /// It worked in its run session `sessionId`, attached below the target session, whose final
    /// reply reaches the target as the automation's message.
    RunSession,
    /// Its prompt went straight into the target session `sessionId`, as message `messageId`,
    /// because no run session could be created or start.
    Direct,
    #[serde(other)]
    Unknown,
}

/// The latest run of an automation that failed, or whose result couldn't be delivered, until a
/// later run succeeds or a client dismisses it (D424). Nothing of it reaches the target
/// session's agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomationFailure {
    pub run_id: String,
    /// When the run ended, in ms since the Unix epoch.
    pub at: i64,
    pub reason: String,
    /// The run's prompt never reached a session: no run session could start and the target
    /// session refused it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub undelivered: bool,
    /// The session the run worked in, when it had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

/// The session attribute namespace the automations module writes. A run session carries the
/// keys below, all text; clients keep a session carrying them out of the session list, reached
/// only through its run and its result message.
pub const AUTOMATION_ATTRIBUTES: &str = "module:automations";
/// The automation whose run session it is, in [`AUTOMATION_ATTRIBUTES`].
pub const RUN_AUTOMATION_ID: &str = "run.automation_id";
/// That automation's name when the run session was created, in [`AUTOMATION_ATTRIBUTES`].
pub const RUN_AUTOMATION_NAME: &str = "run.automation_name";

const PAUSED_ALERT: &str = "automation-paused:";

/// The id of the notification that says automation `automation_id` was paused at `at`. A client
/// opens that automation's page from it with [`paused_alert_automation`], since a pause whose
/// target was deleted has no session to open (N2).
pub fn paused_alert_id(automation_id: &str, at: i64) -> String {
    format!("{PAUSED_ALERT}{automation_id}:{at}")
}

/// The automation a [`paused_alert_id`] notification names; `None` for any other notification.
pub fn paused_alert_automation(notification_id: &str) -> Option<&str> {
    let rest = notification_id.strip_prefix(PAUSED_ALERT)?;
    let (automation_id, at) = rest.rsplit_once(':')?;
    (!automation_id.is_empty() && at.parse::<i64>().is_ok()).then_some(automation_id)
}

/// Where the session an automation delivers into stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AutomationTargetState {
    /// Runs deliver into it.
    Live,
    /// The automation is paused and can't run until it is retargeted or the session restored
    /// (D423).
    Archived,
    /// The automation is paused and can't run until it is retargeted (D423).
    Deleted,
    #[serde(other)]
    Unknown,
}

/// A session an automation delivers into or a run used, as it stands when it is read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomationTargetSession {
    pub session_id: String,
    /// Its title, the last one known for a deleted session; absent when the daemon never learned
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub state: AutomationTargetState,
    /// Who archived an archived session, when not the user: the daemon's auto-archive or an
    /// agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_by: Option<Actor>,
}

/// `{ok: true}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Acknowledged {
    pub ok: bool,
}

impl Acknowledged {
    pub fn ok() -> Acknowledged {
        Acknowledged { ok: true }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomationsUpsertParams {
    pub automation: AutomationUpsert,
    /// Refuse the save when the id no longer exists, so a stale edit cannot recreate it.
    #[serde(default)]
    pub must_exist: bool,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomationIdParams {
    pub id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `automations.upsert {automation}`: saves the automation and answers it as saved. A refused
/// definition is `bad_request` with MC's message, or `limit_exceeded` naming the limit.
pub struct AutomationsUpsert;

impl Method for AutomationsUpsert {
    const NAME: &'static str = "automations.upsert";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = AutomationsUpsertParams;
    type Result = Automation;
}

/// `automations.delete {id}`: deletes the automation with its runs and event claims.
pub struct AutomationsDelete;

impl Method for AutomationsDelete {
    const NAME: &'static str = "automations.delete";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = AutomationIdParams;
    type Result = Acknowledged;
}

/// `automations.runs.list {id}`: the automation's unfinished runs and newest 100 finished ones,
/// newest first, without their prompts.
pub struct AutomationsRunsList;

impl Method for AutomationsRunsList {
    const NAME: &'static str = "automations.runs.list";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = AutomationIdParams;
    type Result = Vec<AutomationRun>;
}

/// `automations.runNow {commandId, id}`: a manual run, answered once its session took the prompt
/// or the launch failed. A repeated `commandId` joins the same run; it never makes a second one.
pub struct AutomationsRunNow;

impl Method for AutomationsRunNow {
    const NAME: &'static str = "automations.runNow";
    const ATTRS: Attrs = Attrs::LOCAL_COMMAND;
    type Params = AutomationIdParams;
    type Result = AutomationRun;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomationsLinksParams {
    pub session_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// How an automation is linked to a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AutomationLinkRelation {
    /// The automation's runs deliver into the session.
    Delivers,
    /// The session's agent created the automation.
    Created,
    /// The automation started the session.
    Started,
    #[serde(other)]
    Unknown,
}

/// One automation linked to one session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomationLink {
    pub automation_id: String,
    pub name: String,
    /// Whether the automation runs; false when paused.
    pub enabled: bool,
    pub session_id: String,
    pub relation: AutomationLinkRelation,
    /// The automation's latest failure nobody dismissed (D424).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<AutomationFailure>,
}

/// `automations.links {sessionId}`: the app's automations linked to the session and to every
/// attached session below it, the sessions an archive or a delete of it also takes, each with how
/// it is linked; the session first, then its attached sessions depth first. An unknown session or
/// another app's has none.
pub struct AutomationsLinks;

impl Method for AutomationsLinks {
    const NAME: &'static str = "automations.links";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = AutomationsLinksParams;
    type Result = Vec<AutomationLink>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomationsGrantParams {
    /// The automation.
    pub id: String,
    /// A session the user started: neither an automation's nor an attached session.
    pub session_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `automations.grant {id, sessionId}`: lets the session's agent manage the automation from
/// `minicode-cli` (`automations get|save|run|runs|delete`) as its creator could, in Orchestrate
/// too. A session holds a grant for each automation it was given, as many as were named. An agent
/// can't grant one. A
/// session an automation started or an attached session is `bad_request`; a missing automation
/// or session is `not_found`.
pub struct AutomationsGrant;

impl Method for AutomationsGrant {
    const NAME: &'static str = "automations.grant";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = AutomationsGrantParams;
    type Result = Acknowledged;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomationsDismissFailureParams {
    /// The automation.
    pub id: String,
    /// The failed run the client showed.
    pub run_id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `automations.dismissFailure {id, runId}`: clears the automation's `failure` when it is still
/// run `runId`'s, so a dismissal can't hide a newer failure. A missing automation is `not_found`.
pub struct AutomationsDismissFailure;

impl Method for AutomationsDismissFailure {
    const NAME: &'static str = "automations.dismissFailure";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = AutomationsDismissFailureParams;
    type Result = Acknowledged;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutomationsMarkIssueSeenParams {
    /// The automation.
    pub id: String,
    /// The `issue.at` the client showed.
    pub at: i64,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `automations.markIssueSeen {id, at}`: marks the automation's issue that arose at `at` seen in
/// every app window and device, changing nothing else. A missing automation is `not_found`.
pub struct AutomationsMarkIssueSeen;

impl Method for AutomationsMarkIssueSeen {
    const NAME: &'static str = "automations.markIssueSeen";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = AutomationsMarkIssueSeenParams;
    type Result = Acknowledged;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AutomationsTopicParams {
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `automations`: the app's automations, most recently saved first, again after each change.
pub struct AutomationsTopic;

impl Topic for AutomationsTopic {
    const NAME: &'static str = "automations";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = AutomationsTopicParams;
    type Snapshot = Vec<Automation>;
    type Event = Vec<Automation>;
}

/// A conversation's reminder: when it is due and when it fired, with what the list shows of its
/// session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionReminder {
    pub session_id: String,
    pub due_at: i64,
    pub fired_at: Option<i64>,
    pub title: String,
    pub harness: HarnessId,
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemindersSetParams {
    pub session_id: String,
    pub due_at: i64,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemindersClearParams {
    pub session_id: String,
    /// Clears only the reminder due then, so an old banner can't clear a newer reminder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_due_at: Option<i64>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RemindersListParams {
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `reminders.list`: the reminders of the app's conversations, soonest first.
pub struct RemindersList;

impl Method for RemindersList {
    const NAME: &'static str = "reminders.list";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = RemindersListParams;
    type Result = Vec<SessionReminder>;
}

/// `reminders.set {sessionId, dueAt}`: sets or moves the conversation's reminder. A time not in
/// the future, or a conversation not saved or an Inbox Ask, is `bad_request`; a time past what the
/// daemon's time library represents is `limit_exceeded` (`reminder_due_at_ms`).
pub struct RemindersSet;

impl Method for RemindersSet {
    const NAME: &'static str = "reminders.set";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = RemindersSetParams;
    type Result = Acknowledged;
}

/// `reminders.clear {sessionId, expectedDueAt?}`: removes the conversation's reminder.
pub struct RemindersClear;

impl Method for RemindersClear {
    const NAME: &'static str = "reminders.clear";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = RemindersClearParams;
    type Result = Acknowledged;
}

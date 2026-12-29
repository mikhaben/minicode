//! Jobs: per-machine build and check queues, local command leases, and remote job mirroring.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::common::AppId;
use super::traits::{Attrs, Method, Topic, TopicKind};

/// Server capability advertised in `welcome.capabilities` when the daemon serves jobs.
pub const JOBS_CAPABILITY: &str = "jobs-v1";

/// `jobs.submit`: enqueue a local or remote job. Idempotent by `jobId`.
pub struct JobsSubmit;

impl Method for JobsSubmit {
    const NAME: &'static str = "jobs.submit";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = JobSubmitParams;
    type Result = JobSubmitResult;
}

/// `jobs.started`: report the started holder process identity for an admitted local job.
pub struct JobsStarted;

impl Method for JobsStarted {
    const NAME: &'static str = "jobs.started";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = JobStartedParams;
    type Result = JobStartedResult;
}

/// `jobs.finished`: report the final outcome of a local job. Accepted twice; the first wins.
pub struct JobsFinished;

impl Method for JobsFinished {
    const NAME: &'static str = "jobs.finished";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = JobFinishedParams;
    type Result = JobFinishedResult;
}

/// `jobs.stop`: cancel a queued job or ask a running job to stop.
pub struct JobsStop;

impl Method for JobsStop {
    const NAME: &'static str = "jobs.stop";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = JobStopParams;
    type Result = JobStopResult;
}

/// `jobs.list`: list jobs owned by the caller's app (or session subtree for an agent).
pub struct JobsList;

impl Method for JobsList {
    const NAME: &'static str = "jobs.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = JobsListParams;
    type Result = JobsListResult;
}

/// `jobs.get`: read one job by id.
pub struct JobsGet;

impl Method for JobsGet {
    const NAME: &'static str = "jobs.get";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = JobGetParams;
    type Result = JobGetResult;
}

/// `jobs.follow`: stream lifecycle events for one job (`queued`, `admitted`, `stop`, `ended`).
pub struct JobsFollowTopic;

impl Topic for JobsFollowTopic {
    const NAME: &'static str = "jobs.follow";
    const KIND: TopicKind = TopicKind::Stream;
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = JobFollowParams;
    type Snapshot = JobFollowEvent;
    type Event = JobFollowEvent;
}

/// `jobs.active`: value topic carrying slot capacity, running, queued and recent ended jobs.
pub struct JobsActiveTopic;

impl Topic for JobsActiveTopic {
    const NAME: &'static str = "jobs.active";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = JobsActiveParams;
    type Snapshot = JobsActiveState;
    type Event = JobsActiveState;
}

/// Which side of a job this daemon owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum JobRole {
    /// A local lease whose command runs under the caller's CLI process.
    Local,
    /// A remote job submitted from this machine and mirrored from its runner.
    Origin,
    /// A remote job executing on this machine on behalf of another machine.
    Runner,
    #[serde(other)]
    Unknown,
}

impl JobRole {
    pub fn as_str(self) -> &'static str {
        match self {
            JobRole::Local => "local",
            JobRole::Origin => "origin",
            JobRole::Runner => "runner",
            JobRole::Unknown => "unknown",
        }
    }
}

/// Current lifecycle state of a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum JobStatus {
    /// Snapshot or source transfer is in progress before queueing.
    Preparing,
    /// Waiting in the queue for a slot and locks.
    Queued,
    /// Admitted to a slot; waiting for the process to start.
    Starting,
    /// Command process is running.
    Running,
    /// Job has finished with an outcome.
    Ended,
    #[serde(other)]
    Unknown,
}

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            JobStatus::Preparing => "preparing",
            JobStatus::Queued => "queued",
            JobStatus::Starting => "starting",
            JobStatus::Running => "running",
            JobStatus::Ended => "ended",
            JobStatus::Unknown => "unknown",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(
            self,
            JobStatus::Preparing | JobStatus::Queued | JobStatus::Starting | JobStatus::Running
        )
    }

    pub fn holds_slot(self) -> bool {
        matches!(self, JobStatus::Starting | JobStatus::Running)
    }
}

/// Who or what requested a job to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum JobStopBy {
    User,
    Agent,
    Timeout,
    Battery,
    MaxWait,
    OwnerGone,
    #[serde(other)]
    Unknown,
}

impl JobStopBy {
    pub fn as_str(self) -> &'static str {
        match self {
            JobStopBy::User => "user",
            JobStopBy::Agent => "agent",
            JobStopBy::Timeout => "timeout",
            JobStopBy::Battery => "battery",
            JobStopBy::MaxWait => "maxWait",
            JobStopBy::OwnerGone => "ownerGone",
            JobStopBy::Unknown => "unknown",
        }
    }
}

/// Terminal outcome of an ended job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum JobOutcome {
    /// Command exited normally with `code`.
    Exited { code: i32 },
    /// Command was terminated by OS signal `signal`.
    Signaled { signal: i32 },
    /// Job was stopped before or during execution.
    Stopped { by: JobStopBy },
    /// Command failed to spawn.
    NotStarted { message: String },
    /// Owning daemon or CLI was lost before the result could be read.
    Lost { message: String },
    #[serde(other)]
    Unknown,
}

/// Live OS process identity: pid paired with its start timestamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProcessRef {
    pub pid: u32,
    pub started_at: String,
}

/// A collected output file produced by a remote job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobFileEntry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// Remote execution specification attached to `jobs.submit` when targeting another machine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct JobRemoteSpec {
    pub argv: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub collect: Vec<String>,
    pub fresh: bool,
    pub detach: bool,
}

/// One job record returned on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub seq: u64,
    pub role: JobRole,
    pub app: AppId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rel_dir: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_wait_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    pub status: JobStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_position: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<JobOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<ProcessRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<ProcessRef>,
    #[serde(default)]
    pub detached: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_requested: Option<JobStopBy>,
    #[serde(default)]
    pub log_bytes: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<JobFileEntry>,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobSubmitParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
    pub cwd: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_wait_ms: Option<u64>,
    pub owner: ProcessRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<JobRemoteSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobSubmitResult {
    pub job: Job,
    pub admitted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<u32>,
    pub ahead: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub idle_machines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobStartedParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
    pub pid: u32,
    pub started_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobStartedResult {
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobFinishedParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
    pub outcome: JobOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobFinishedResult {
    pub ok: bool,
    pub recorded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobStopParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<JobStopBy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobStopResult {
    pub job: Job,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct JobsListParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_ended: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobsListResult {
    pub jobs: Vec<Job>,
    #[serde(default)]
    pub slots: u32,
    #[serde(default)]
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery_blocked: Option<String>,
    #[serde(default)]
    pub update_reserved: bool,
    #[serde(default)]
    pub other_running: u32,
    #[serde(default)]
    pub other_queued: u32,
    pub other_apps_running: u32,
    pub other_apps_queued: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobGetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobGetResult {
    pub job: Job,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobFollowParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
}

/// One event emitted on the `jobs.follow` topic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum JobFollowEvent {
    #[serde(rename_all = "camelCase")]
    Queued {
        position: u32,
        ahead: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        idle_machines: Vec<String>,
    },
    Admitted,
    #[serde(rename_all = "camelCase")]
    Stop {
        by: JobStopBy,
        grace_ms: u64,
    },
    Ended {
        outcome: JobOutcome,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct JobsActiveParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// Battery reading carried by `jobs.active`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum JobBatteryState {
    Reading {
        percent: u8,
        charging: bool,
    },
    None,
    #[default]
    #[serde(other)]
    Unknown,
}

/// Snapshot and event payload of `jobs.active`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobsActiveState {
    pub slots: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots_configured: Option<u32>,
    pub paused: bool,
    pub running: Vec<Job>,
    pub queued: Vec<Job>,
    pub recent: Vec<Job>,
    pub other_apps_running: u32,
    pub other_apps_queued: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery_blocked: Option<String>,
    #[serde(default)]
    pub battery: JobBatteryState,
    pub update_reserved: bool,
    pub accept_remote: bool,
}

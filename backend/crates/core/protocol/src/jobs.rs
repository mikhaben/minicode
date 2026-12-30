//! Jobs: per-machine build and check queues, local command leases, and remote job mirroring.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::common::AppId;
use super::traits::{Attrs, Method, Topic, TopicKind};

pub use super::devices::*;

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

/// `jobs.log.append`: add output the command of a running local job wrote to the job's log.
/// Accepted only from the CLI that runs the job.
pub struct JobsLogAppend;

impl Method for JobsLogAppend {
    const NAME: &'static str = "jobs.log.append";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = JobLogAppendParams;
    type Result = JobLogAppendResult;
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

/// `jobs.source.have`: bridge-only runner query returning commits already in a mirror.
pub struct JobsSourceHave;

impl Method for JobsSourceHave {
    const NAME: &'static str = "jobs.source.have";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = JobSourceHaveParams;
    type Result = JobSourceHaveResult;
}

/// `jobs.start`: bridge-only runner method declaring a remote job before source transfer.
pub struct JobsStart;

impl Method for JobsStart {
    const NAME: &'static str = "jobs.start";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = JobStartParams;
    type Result = JobStartResult;
}

/// `jobs.source.put`: bridge-only runner chunk upload for bundle or include parts.
pub struct JobsSourcePut;

impl Method for JobsSourcePut {
    const NAME: &'static str = "jobs.source.put";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = JobSourcePutParams;
    type Result = JobSourcePutResult;
}

/// `jobs.ack`: bridge-only runner acknowledgement after origin stored result and files.
pub struct JobsAck;

impl Method for JobsAck {
    const NAME: &'static str = "jobs.ack";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = JobAckParams;
    type Result = JobAckResult;
}

/// `jobs.log`: stream combined stdout/stderr output chunks of a job from `offset`.
pub struct JobsLogTopic;

impl Topic for JobsLogTopic {
    const NAME: &'static str = "jobs.log";
    const KIND: TopicKind = TopicKind::Stream;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = JobLogParams;
    type Snapshot = JobLogChunk;
    type Event = JobLogChunk;
}

/// `jobs.log.read`: read the tail of a job's log, capped at 16 KiB.
pub struct JobsLogRead;

impl Method for JobsLogRead {
    const NAME: &'static str = "jobs.log.read";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = JobLogReadParams;
    type Result = JobLogReadResult;
}

/// `jobs.files.list`: list files collected from a finished remote job.
pub struct JobsFilesList;

impl Method for JobsFilesList {
    const NAME: &'static str = "jobs.files.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = JobFilesListParams;
    type Result = JobFilesListResult;
}

/// `jobs.files.get`: read a chunk of one collected file from a finished remote job.
pub struct JobsFilesGet;

impl Method for JobsFilesGet {
    const NAME: &'static str = "jobs.files.get";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = JobFilesGetParams;
    type Result = JobFilesGetResult;
}

/// `jobs.project.get`: read which remote machines a project allows for jobs.
pub struct JobsProjectGet;

impl Method for JobsProjectGet {
    const NAME: &'static str = "jobs.project.get";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = JobProjectGetParams;
    type Result = JobProjectResult;
}

/// `jobs.project.set`: set which remote machines a project allows for jobs (app and CLI only).
pub struct JobsProjectSet;

impl Method for JobsProjectSet {
    const NAME: &'static str = "jobs.project.set";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = JobProjectSetParams;
    type Result = JobProjectResult;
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
    pub inline_env: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub collect: Vec<String>,
    pub fresh: bool,
    pub detach: bool,
    #[serde(default)]
    pub keep_remote: bool,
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
    #[serde(default)]
    pub files_count: u32,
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
pub struct JobLogAppendParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
    /// Bytes the caller has already had stored. Sending the same chunk again stores nothing twice.
    pub offset: u64,
    /// At most 256 KiB before encoding.
    pub data_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobLogAppendResult {
    pub total_bytes: u64,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery_start_floor: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery_stop_floor: Option<u8>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_warnings: Vec<String>,
    /// How to reach the machine that ran the job, when the job failed there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_command: Option<String>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wait_reason: Option<String>,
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

/// Summary of one connected remote machine carried inside `jobs.active`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMachineJobsStatus {
    pub environment_id: String,
    pub name: String,
    pub online: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots: Option<u32>,
    pub running: u32,
    pub queued: u32,
    pub paused: bool,
    pub accept_remote: bool,
    #[serde(default)]
    pub battery: JobBatteryState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_contact_at: Option<i64>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery_start_floor: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery_stop_floor: Option<u8>,
    #[serde(default)]
    pub battery: JobBatteryState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_blocked_reason: Option<String>,
    pub update_reserved: bool,
    pub accept_remote: bool,
    #[serde(default)]
    pub accept_simulators: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remote_machines: Vec<RemoteMachineJobsStatus>,
}

/// Purpose of a source transfer to a remote runner: a queued job or a remote subagent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum JobPurpose {
    #[default]
    Job,
    Agent,
    #[serde(other)]
    Unknown,
}

/// Size and digest of one transfer part (the Git bundle or one included archive).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TransferPartMeta {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobSourceHaveParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub workspace_key: String,
    #[serde(default)]
    pub purpose: JobPurpose,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobSourceHaveResult {
    pub commits: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobStartParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
    #[serde(default)]
    pub purpose: JobPurpose,
    pub origin: String,
    pub workspace_key: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<TransferPartMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub includes: Vec<TransferPartMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collect: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_cwd: Option<String>,
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_wait_ms: Option<u64>,
    #[serde(default)]
    pub fresh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobStartResult {
    pub job: Job,
    pub accepted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobSourcePutParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
    pub part: String,
    pub offset: u64,
    pub bytes_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobSourcePutResult {
    pub committed_offset: u64,
    pub verified: bool,
    pub queued: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobAckParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobAckResult {
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobLogParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
    #[serde(default)]
    pub offset: u64,
}

/// One chunk emitted on `jobs.log`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobLogChunk {
    pub offset: u64,
    pub dropped_before: u64,
    pub data_base64: String,
    pub eof: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobLogReadParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail_lines: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobLogReadResult {
    pub text: String,
    pub dropped_before: u64,
    pub truncated: bool,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobFilesListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobFilesListResult {
    pub files: Vec<JobFileEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobFilesGetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub job_id: String,
    pub path: String,
    #[serde(default)]
    pub offset: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobFilesGetResult {
    pub offset: u64,
    pub bytes_base64: String,
    pub eof: bool,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobProjectGetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub project_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobProjectSetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub project_id: String,
    pub machines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobProjectResult {
    pub project_id: String,
    pub machines: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_files_dir: Option<String>,
}

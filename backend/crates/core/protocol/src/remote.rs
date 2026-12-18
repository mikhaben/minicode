//! Remote machines over SSH (task 8.3, D60, `MC/src/shared/contracts/backend/remote.ts:5-54`):
//! setting a machine up, keeping its bridge, and the prompts SSH asks while it connects. Every
//! name here runs only in the local environment; `ssh.askpass` only over the daemon's socket.
//!
//! Fields are camelCase and absent optionals are omitted, never `null`. Every enum that can grow
//! decodes a value from a newer peer as its `Unknown` variant (D63). No machine record carries a
//! token or a URL (D58, D60).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::backend::{BackendDescription, NoParams};
use super::frames::BuildStamp;
use super::traits::{Attrs, ClientRequestKind, Method, Topic, TopicKind};
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};

/// Where SSH connects: a host name, an address or a `~/.ssh/config` alias, with an optional
/// `user@`, and the SSH port when it isn't the configured one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshTarget {
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

/// Whether the daemon holds a live bridge to a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MachineConnection {
    /// No bridge: never opened since this daemon started, or closed.
    Offline,
    /// A bridge whose remote daemon said `welcome`.
    Connected,
    /// `machines.disconnect` closed it: no bridge opens until `machines.connect`, across
    /// restarts and desktop attaches.
    Disconnected,
    #[serde(other)]
    Unknown,
}

/// One saved machine and its connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub ssh: SshTarget,
    /// The remote daemon's environment id, which requests name in `env`.
    pub environment_id: String,
    /// The payload target the remote runs, such as `linux-x64`.
    pub target: String,
    /// When the machine was first saved, in milliseconds since the Unix epoch.
    pub created_at: i64,
    pub connection: MachineConnection,
    /// The remote's build while connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// The remote's protocol generation while connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<u32>,
    /// The remote's release version while connected, when its daemon says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Where the remote's build came from while connected, when its daemon says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<BuildStamp>,
    /// Why the daemon stopped reconnecting the machine on its own: it waits for a setup or a
    /// reconnect of it, or for a desktop to attach.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<MachineProblem>,
    /// When it was added, disconnected and connected again, newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<MachineEvent>,
}

/// One event of a machine's history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineEvent {
    pub event: MachineEventKind,
    /// Milliseconds since the Unix epoch.
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MachineEventKind {
    Added,
    Disconnected,
    Connected,
    #[serde(other)]
    Unknown,
}

impl MachineEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Disconnected => "disconnected",
            Self::Connected => "connected",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw {
            "added" => Self::Added,
            "disconnected" => Self::Disconnected,
            "connected" => Self::Connected,
            _ => Self::Unknown,
        }
    }
}

/// A failure a retry can't fix, which parks a machine's automatic reconnects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineProblem {
    pub kind: MachineProblemKind,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MachineProblemKind {
    /// SSH refused the login in batch mode.
    AuthRefused,
    /// SSH refused the machine's host key: unknown or changed.
    HostKeyRefused,
    /// The machine's daemon or bridge speaks another protocol generation.
    ProtocolMismatch,
    #[serde(other)]
    Unknown,
}

/// Where a setup is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SetupPhase {
    /// Reaching the machine and reading what it runs.
    Connecting,
    /// Sending this build to the machine.
    Uploading,
    /// Running `service install` there.
    Installing,
    /// Opening the bridge.
    Opening,
    /// Ended with the machine saved and connected.
    Done,
    /// Ended without a connected machine; `error` says why.
    Failed,
    #[serde(other)]
    Unknown,
}

/// How a setup that installed nothing new ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SetupOutcome {
    /// The remote daemon runs work, so its update waits; the machine is saved and connected on
    /// the build it runs, and `error` holds the remote's `busy`.
    UpdatePending,
    /// The remote daemon speaks another protocol generation; nothing is saved, and `error` holds
    /// the remote's `unsupported` naming both generations and the stop command to run there.
    ProtocolMismatch,
    #[serde(other)]
    Unknown,
}

/// The `ssh.setup` value: the setup's latest step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshSetupState {
    pub phase: SetupPhase,
    pub message: String,
    /// The machine, once saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<SetupOutcome>,
    /// Why it failed, or the remote error behind `outcome`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<BackendError>,
}

/// What a finished setup answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshSetupResult {
    pub machine_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<SetupOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshSetupRunParams {
    /// Names the setup's `ssh.setup` topic.
    pub job_id: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// The machine's name; blank takes the remote's host name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// `ssh.setup.run`: connects to a machine over SSH, installs or updates this build's login service
/// there, opens its bridge and saves it. The request stays in flight for the whole setup; its
/// `cancel` frame cancels it. One setup runs at a time, else `busy`. Fails `unsupported` for a
/// machine that isn't Linux or macOS or a build target this payload lacks, `interaction_required`
/// when a prompt goes unanswered, and with the remote's own error, code and reason kept, when its
/// `service install` refuses.
pub struct SshSetupRun;

impl Method for SshSetupRun {
    const NAME: &'static str = "ssh.setup.run";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = SshSetupRunParams;
    type Result = SshSetupResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineJobParams {
    pub id: String,
    pub job_id: String,
}

/// `machines.reconnect`: sets saved machine `id` up again, as `ssh.setup.run` does, keeping its
/// record. `not_found` for an unknown machine.
pub struct MachinesReconnect;

impl Method for MachinesReconnect {
    const NAME: &'static str = "machines.reconnect";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = MachineJobParams;
    type Result = SshSetupResult;
}

/// `machines.update`: the same setup as `machines.reconnect`. Every setup runs the remote's
/// `service install`, which updates it under its daemon's reservation when its build differs
/// (D167, D201).
pub struct MachinesUpdate;

impl Method for MachinesUpdate {
    const NAME: &'static str = "machines.update";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = MachineJobParams;
    type Result = SshSetupResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineIdParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachinesRemoved {
    pub removed: bool,
}

/// `machines.remove`: cancels a setup of the machine, closes its bridge and deletes its record;
/// nothing on the machine changes. `not_found` for an unknown machine. Socket only: the apps
/// disconnect a machine instead.
pub struct MachinesRemove;

impl Method for MachinesRemove {
    const NAME: &'static str = "machines.remove";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = MachineIdParams;
    type Result = MachinesRemoved;
}

/// `machines.disconnect`: closes machine `id`'s bridge, cancels its automatic attempt and its
/// setup and waits for them, and keeps it `disconnected`, its record kept, until
/// `machines.connect`. Answers the machine. `not_found` for an unknown machine.
pub struct MachinesDisconnect;

impl Method for MachinesDisconnect {
    const NAME: &'static str = "machines.disconnect";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = MachineIdParams;
    type Result = Machine;
}

/// `machines.connect`: lets machine `id` connect again: clears `disconnected` and its parked
/// problem, and its keeper dials at once. Answers the machine. `not_found` for an unknown
/// machine.
pub struct MachinesConnect;

impl Method for MachinesConnect {
    const NAME: &'static str = "machines.connect";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = MachineIdParams;
    type Result = Machine;
}

/// `machines.retry`: every machine whose automatic connection waits after a failed attempt tries
/// again now, its wait started over. Parked and disconnected machines stay as they are. Answers
/// `{}`.
pub struct MachinesRetry;

impl Method for MachinesRetry {
    const NAME: &'static str = "machines.retry";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = NoParams;
    type Result = NoParams;
}

/// What `machines.describe` answers: the machine and its daemon's own description.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineDescription {
    pub machine: Machine,
    /// The remote's `welcome.protocol`.
    pub protocol: u32,
    pub backend: BackendDescription,
}

/// `machines.describe`: asks connected machine `id`'s daemon for `backend.describe` over its
/// bridge. `not_found` for an unknown machine; `unavailable` with reason `machine_offline` when
/// it has no bridge.
pub struct MachinesDescribe;

impl Method for MachinesDescribe {
    const NAME: &'static str = "machines.describe";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = MachineIdParams;
    type Result = MachineDescription;
}

/// Its `Debug` shows nothing of the token.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshAskpassParams {
    /// The secret of the SSH run that started the helper.
    pub token: String,
    pub prompt: String,
    /// The prompt wants a yes-or-no answer.
    pub confirm: bool,
}

impl std::fmt::Debug for SshAskpassParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshAskpassParams")
            .field("token", &"<redacted>")
            .field("prompt", &self.prompt)
            .field("confirm", &self.confirm)
            .finish()
    }
}

/// Its `Debug` shows nothing of the answer, which may be a password.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshAnswer {
    pub answer: String,
}

impl std::fmt::Debug for SshAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshAnswer")
            .field("answer", &"<redacted>")
            .finish()
    }
}

/// `ssh.askpass`: what the `--ssh-askpass` helper SSH runs calls. A valid token asks the setup's
/// caller with `ssh.prompt`. Fails `forbidden` with reason `askpass_token` for a token no running
/// SSH holds, and with the prompt's own failure otherwise. Socket only.
pub struct SshAskpass;

impl Method for SshAskpass {
    const NAME: &'static str = "ssh.askpass";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = SshAskpassParams;
    type Result = SshAnswer;
}

/// `machines`: every saved machine, oldest first, with its connection; again after each change.
pub struct MachinesTopic;

impl Topic for MachinesTopic {
    const NAME: &'static str = "machines";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = NoParams;
    type Snapshot = Vec<Machine>;
    type Event = Vec<Machine>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshSetupTopicParams {
    pub job_id: String,
}

/// `ssh.setup {jobId}`: the setup's state, again after each step. Only the latest setup is kept;
/// an older job fails `not_found`, "Connection setup has expired" (`MC/host/modules/remote/
/// ssh.ts:364`), and a subscription it already had keeps the last state it saw.
pub struct SshSetupTopic;

impl Topic for SshSetupTopic {
    const NAME: &'static str = "ssh.setup";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = SshSetupTopicParams;
    type Snapshot = SshSetupState;
    type Event = SshSetupState;
}

/// What an SSH prompt asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PromptKind {
    Password,
    Passphrase,
    /// Trust a host key: the answer is `yes` or `no`.
    HostKey,
    Other,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshPromptParams {
    /// The setup's job; for a prompt relayed from a connected machine, a fresh id that only
    /// tells relayed prompts apart and names no setup here.
    pub job_id: String,
    pub kind: PromptKind,
    /// What SSH asks, as it worded it.
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    /// For a prompt a connected machine's own SSH raised, that machine as this daemon knows it,
    /// never as the machine names itself (D216).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<PromptRelay>,
}

/// The connected machine a relayed prompt came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PromptRelay {
    pub environment_id: String,
    pub name: String,
}

/// The longest answer to an SSH prompt, in bytes (`MC/host/modules/remote/ssh.ts:97-98`, from the
/// Rust desktop's `remote_ssh.rs:125`).
const SSH_ANSWER_BYTES: u64 = 8192;

/// `ssh.prompt`: a question SSH asks while a setup connects, put to the client that started the
/// setup, on the connection it started it on, for 120 s (`PROMPT_MS`, `MC/host/modules/remote/
/// ssh.ts:22`). The answer is one line of at most 8,192 bytes (`ssh_answer_bytes`); a host key is
/// answered `yes` or `no`. `client.respond` refuses any other answer and the prompt stays pending
/// (D205).
pub struct SshPrompt;

impl ClientRequestKind for SshPrompt {
    const NAME: &'static str = "ssh.prompt";
    type Params = SshPromptParams;
    type Result = SshAnswer;

    /// One line of at most [`SSH_ANSWER_BYTES`]; a host key's is `yes` or `no`
    /// (`MC/host/modules/remote/ssh.ts:94-100`).
    fn validate_result(params: &SshPromptParams, result: &SshAnswer) -> Result<(), BackendError> {
        let answer = &result.answer;
        let bytes = u64::try_from(answer.len()).unwrap_or(u64::MAX);
        if bytes > SSH_ANSWER_BYTES {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "ssh_answer_bytes",
                    limit: SSH_ANSWER_BYTES,
                    actual: bytes,
                },
                "The SSH prompt's answer is too long:",
            ));
        }
        let malformed = answer.contains(['\r', '\n', '\0'])
            || (params.kind == PromptKind::HostKey && answer != "yes" && answer != "no");
        if malformed {
            return Err(
                BackendError::new(ErrorCode::BadRequest, "Invalid SSH prompt response")
                    .with_reason("invalid_answer"),
            );
        }
        Ok(())
    }
}

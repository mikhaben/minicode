//! User terminals (part 3 task 4.6; behavior `MC/host/modules/terminals/`, D125).
//!
//! `terminals.create` starts a login shell on a PTY; the `terminal` topic carries its output as
//! binary frames and takes its input as binary frames; `terminals` lists the caller's app's
//! terminals, or every terminal for an app-less local administrator. A
//! terminal outlives the connections that watch it and ends with the daemon.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::AppId;
use super::traits::{Attrs, Method, Topic, TopicKind};
use minicode_kernel::error::BackendError;

/// `terminals.create`: starts the shell in `cwd` on a terminal of `cols` × `rows` and answers
/// with its id. A command (D87, D97): admission checks the size and takes the receipt, so a
/// repeated `commandId` joins the create in flight or replays its id and never starts a second
/// shell; the shell lookup and the spawn run after admission.
///
/// `cwd` is an absolute folder or one starting with `~`; one that isn't a folder starts the shell
/// in the home folder. `cols` and `rows` are at most 65535 (`limit_exceeded` naming
/// `terminal_cols` or `terminal_rows`) and at least 2 (a smaller value becomes 2). Without
/// `shell` the daemon starts the user's login shell. `env` is added to the shell's environment.
/// Fails `busy` with reason `update_reserved` while an update is reserved, `busy` while a
/// worktree removal holds the folder, and `unavailable` while the daemon stops.
pub struct TerminalsCreate;

impl Method for TerminalsCreate {
    const NAME: &'static str = "terminals.create";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = TerminalCreateParams;
    type Result = TerminalCreated;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalCreateParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub cwd: String,
    #[schemars(range(max = 65535))]
    pub cols: u32,
    #[schemars(range(max = 65535))]
    pub rows: u32,
    /// The shell's absolute path; the user's login shell when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    /// Added to the shell's environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalCreated {
    pub terminal_id: String,
}

/// `terminals.resize`: sets a running terminal's size, with `terminals.create`'s limits, and
/// answers with its summary. Fails `not_found` when the terminal isn't running.
pub struct TerminalsResize;

impl Method for TerminalsResize {
    const NAME: &'static str = "terminals.resize";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = TerminalResizeParams;
    type Result = TerminalSummary;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalResizeParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub terminal_id: String,
    #[schemars(range(max = 65535))]
    pub cols: u32,
    #[schemars(range(max = 65535))]
    pub rows: u32,
}

/// `terminals.kill`: closes a terminal. A running shell is hung up (SIGHUP, then SIGTERM, and
/// SIGKILL to whatever still runs 1 s later); its `exit` arrives on the `terminal` topic and it
/// leaves the list once it exited. An exited terminal leaves the list at once. A terminal no one
/// kills stays listed after its shell exits.
pub struct TerminalsKill;

impl Method for TerminalsKill {
    const NAME: &'static str = "terminals.kill";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = TerminalRef;
    type Result = TerminalKilled;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub terminal_id: String,
}

/// What a kill did. `reason` is absent when it began closing the shell or removed the exited
/// terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalKilled {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<TerminalKillReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerminalKillReason {
    /// No terminal has that id.
    UnknownTerminal,
    /// An earlier kill is still closing it.
    AlreadyStopping,
    #[serde(other)]
    Unknown,
}

/// `terminals.status`: whether the shell still runs, and the foreground program when it isn't
/// the shell itself.
pub struct TerminalsStatus;

impl Method for TerminalsStatus {
    const NAME: &'static str = "terminals.status";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = TerminalRef;
    type Result = TerminalStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalStatus {
    pub running: bool,
    /// The foreground job's program, an interpreter named by the script it runs (`node …/npm run
    /// build` is `npm`); absent while a shell is in front.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_process: Option<String>,
}

/// `terminals`: the caller's app's terminals, or every terminal for an app-less local
/// administrator, in creation order, whole in every item. Cursors are revisions
/// within this boot.
pub struct TerminalsTopic;

impl Topic for TerminalsTopic {
    const NAME: &'static str = "terminals";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = TerminalsParams;
    type Snapshot = TerminalList;
    type Event = TerminalList;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TerminalsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalList {
    pub terminals: Vec<TerminalSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSummary {
    pub terminal_id: String,
    /// The folder the shell started in, its real path.
    pub cwd: String,
    pub shell: String,
    pub cols: u16,
    pub rows: u16,
    pub running: bool,
}

/// `terminal {terminalId}`: one terminal's output and input (D125). Only for a client whose
/// `hello.features` holds both `binary` and `terminal-v1`; for any other the subscription ends
/// `failed`, and an unknown id ends it `not_found`.
///
/// A subscription without a cursor starts with a snapshot, then `replayBytes` bytes of replay
/// frames (`0x02`): the output the terminal keeps, its newest 2 MiB, without the queries a
/// reattaching emulator would answer again. Live output frames (`0x01`) follow from stream offset
/// `end`. Offsets count every byte the shell wrote, replayed or not. The cursor is the stream
/// offset of the next byte: a subscription with a cursor of this boot whose offset the terminal
/// still keeps gets a snapshot with no replay and output from that offset; any other cursor, and a
/// subscriber that fell more than the kept output behind, ends `gap` with no `resumeCursor`, and
/// the client subscribes again without one. After the shell's last output comes one `exit`
/// event; the subscription then stays open and quiet.
///
/// Input reaches the shell exactly once (D387). Only a subscription that names an `inputStream`
/// sends input; its snapshot carries the stream's `input` state. An input frame (`0x81`) is unit
/// `seq` of that stream: the terminal applies it only as the stream's next, `applied + 1`, and
/// answers every unit with an `inputAck` event; a unit already applied is answered and not
/// applied again. A reply frame (`0x82`, an emulator's automatic reply) stays outside the stream.
/// Each frame goes to the shell whole or not at all, and the subscription goes on after a
/// refusal: over 4 MiB in one frame (`terminal_write_bytes`), past the 4 MiB of input the shell
/// hasn't read yet (`terminal_input_pending_bytes`), or `not_found` once the shell stopped or
/// exited. A subscription without a stream only watches: its input is refused `bad_request` with
/// reason `input_stream_required`.
pub struct TerminalTopic;

impl Topic for TerminalTopic {
    const NAME: &'static str = "terminal";
    const KIND: TopicKind = TopicKind::Stream;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = TerminalTopicParams;
    type Snapshot = TerminalSnapshot;
    type Event = TerminalEvent;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalTopicParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub terminal_id: String,
    /// The client's input stream for this terminal: an id it chose at random, such as a UUID, and
    /// keeps for as long as it may resend that stream's units. At most 64 bytes
    /// (`limit_exceeded` naming `terminal_input_stream_bytes`); an empty one fails `bad_request`
    /// with reason `invalid_input_stream`. A terminal keeps 1024 streams; past that it forgets
    /// the least recently used one no subscription holds, and with all 1024 held the subscription
    /// fails `limit_exceeded` naming `terminal_input_streams`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 64))]
    pub input_stream: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSnapshot {
    pub cols: u16,
    pub rows: u16,
    /// Output older than what the terminal keeps was dropped.
    pub truncated: bool,
    /// Set when the shell exited and `end` is its last offset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<TerminalExit>,
    /// The stream offset live output continues from.
    pub end: u64,
    /// The bytes of replay frames that come before live output.
    #[serde(default)]
    pub replay_bytes: u64,
    /// The subscription's `inputStream` as the terminal knows it; absent when it named none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<TerminalInputState>,
}

/// One input stream of one terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInputState {
    /// Every unit through this sequence was applied; 0 before the first.
    pub applied: u64,
    /// The terminal had no record of the stream, so this subscription started it at 0. For a
    /// stream the client had a snapshot of before, the terminal forgot it: whether its unanswered
    /// units were applied is unknown.
    pub started: bool,
}

/// The terminal's answer to input unit `seq`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInputAck {
    pub seq: u64,
    /// Every unit of the stream through this sequence is applied, `seq` among them unless the
    /// same event carries `inputRefused`.
    pub applied: u64,
}

/// How the shell ended: its exit code, `128 + n` for a shell killed by signal `n`; both `null`
/// when it couldn't be observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalExit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

/// One event: the shell's `exit`, the answer to an input unit, or a frame refused whole with its
/// typed error.
///
/// A unit's answer is `inputAck`, with `inputRefused` when the unit was not applied: `conflict`
/// with reason `input_gap` when `seq` is past `applied + 1`, `limit_exceeded` naming
/// `terminal_input_pending_bytes`, or `not_found` once the shell stopped or exited. Answers
/// waiting to be sent coalesce into the latest, whose `applied` covers the earlier ones. A frame
/// refused before the terminal could admit it has `inputRefused` alone: over
/// `terminal_write_bytes`, `bad_request` with reason `input_stream_required` on a subscription that
/// named no `inputStream` or `input_sequence_invalid` for sequence 0, a reply refused by the
/// shell's input, or a forwarding link's refusal.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<TerminalExit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_refused: Option<BackendError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_ack: Option<TerminalInputAck>,
}

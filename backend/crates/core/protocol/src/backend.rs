//! The backend's own methods and topics: `backend.stop`, `backend.describe`, `backend.status`,
//! folder permissions, the update reservation, client documents, desktop focus, and client
//! requests (D80).
//!
//! Fields are camelCase and absent optionals are omitted, never `null`. Every enum that can grow
//! decodes a value from a newer peer as its `Unknown` variant (D63).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::common::{AppId, HarnessId, Namespace};
use super::sessions::RuntimeMode;
use super::traits::{Attrs, Method, Topic, TopicKind};
use minicode_kernel::error::BackendError;

fn is_false(value: &bool) -> bool {
    !*value
}

/// Params of a method or topic that takes none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NoParams {}

/// A lightweight local connection probe (CH1).
pub struct BackendPing;

impl Method for BackendPing {
    const NAME: &'static str = "backend.ping";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = NoParams;
    type Result = NoParams;
}

/// Stops the daemon: it answers `{}`, waits for the caller to leave (at most 10 s), then says
/// `bye {reason: "shutdown"}` to every connection and exits. Socket-only and never forwarded.
pub struct BackendStop;

impl Method for BackendStop {
    const NAME: &'static str = "backend.stop";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = BackendStopParams;
    type Result = BackendStopResult;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackendStopParams {}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackendStopResult {}

/// `backend.describe`: what this daemon is and where it runs.
pub struct BackendDescribe;

impl Method for BackendDescribe {
    const NAME: &'static str = "backend.describe";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NoParams;
    type Result = BackendDescription;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackendDescription {
    /// The same as `welcome.environmentId`; it stays with the database across restarts.
    pub environment_id: String,
    /// The same as `welcome.bootId`; it changes on every start.
    pub boot_id: String,
    pub build: String,
    pub namespace: Namespace,
    pub platform: Platform,
    /// The CPU architecture the daemon was built for, as Rust names it: `aarch64` or `x86_64`.
    pub arch: String,
    /// The same as `welcome.capabilities`, sorted.
    pub capabilities: Vec<String>,
    pub home_dir: String,
    /// The daemon's working directory, where a session without a project folder would start.
    pub default_cwd: String,
    /// The machine's host name, as `uname` reports it.
    pub host_name: String,
    /// The machine's Bonjour name, one lowercase DNS label ending in `.local`, which other
    /// machines on its network resolve; absent on a machine without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_host_name: Option<String>,
    /// The name `backend.identity.set` gave this machine; absent until one is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The icon `backend.identity.set` picked for this machine; absent until one is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Every harness this daemon runs, in id order, as its integration describes it.
    #[serde(default)]
    pub harnesses: Vec<HarnessInfo>,
}

/// What a harness offers, from its integration's descriptor, read without starting it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HarnessInfo {
    pub id: HarnessId,
    pub display_name: String,
    /// The runtime modes it enforces as named, in display order.
    pub access_modes: Vec<RuntimeMode>,
    /// For each other runtime mode, the mode that applies instead.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub access_fallbacks: Vec<AccessFallback>,
    pub capabilities: HarnessCapabilities,
    /// What a turn's config changes on the running process instead of restarting it.
    pub in_place: HarnessInPlace,
}

/// A runtime mode the harness doesn't enforce (`from`) and the one that applies (`to`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AccessFallback {
    pub from: RuntimeMode,
    pub to: RuntimeMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HarnessCapabilities {
    /// A running turn takes more input.
    pub steer: bool,
    /// It compacts its context on request.
    pub compact: bool,
    /// It drops its last turn on request; not a file rollback.
    pub rewind: bool,
    /// It lists native commands.
    pub native_commands: bool,
    /// Its CLI handles `/name` itself.
    pub raw_slash_commands: bool,
    /// A turn is rewound by the id the harness gave it.
    pub rewind_by_turn_id: bool,
    /// Its children may run the user's own hooks.
    pub user_hooks: bool,
    /// It has built-in subagent tools a launch can turn off.
    pub builtin_subagents: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HarnessInPlace {
    pub model: bool,
    pub model_settings: bool,
    pub runtime_mode: bool,
    pub instructions: bool,
}

/// `backend.identity.set`: names this machine and picks its icon, kept with its database and
/// published on `backend.status`; the environment id never changes. Each field changes only when
/// given: `name` or `clearName`, `icon` or `clearIcon`. A name is trimmed and fails `bad_request`
/// with reason `invalid_name` when blank, when it holds a control character, or with both `name`
/// and `clearName`, and `limit_exceeded` (reason `invalid_name`, `name_chars`) past 100
/// characters. An icon is 1 to 32 of `a-z 0-9 -`, else `bad_request` with reason
/// `invalid_icon`, as with both `icon` and `clearIcon`. Answers the identity now saved.
pub struct BackendIdentitySet;

impl Method for BackendIdentitySet {
    const NAME: &'static str = "backend.identity.set";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = BackendIdentityParams;
    type Result = BackendIdentity;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackendIdentityParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_name: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub clear_icon: bool,
}

/// A machine's name and icon, each absent until set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackendIdentity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Darwin,
    Linux,
    #[serde(other)]
    Unknown,
}

/// `backend.status`: the daemon's state and the work an update would wait for. Each event is the
/// whole new value, sent only when it differs from the last one.
pub struct BackendStatusTopic;

impl Topic for BackendStatusTopic {
    const NAME: &'static str = "backend.status";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NoParams;
    type Snapshot = BackendStatus;
    type Event = BackendStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackendStatus {
    pub state: BackendState,
    pub boot_id: String,
    /// When this boot started, in milliseconds since the Unix epoch.
    pub started_at: i64,
    pub running: RunningWork,
    /// Whether `backend.reserveUpdate` holds new work back.
    pub update_reserved: bool,
    /// The machine's name, as `backend.describe` has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The machine's icon, as `backend.describe` has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Free space on the volume holding the machine's home folder, absent while it can't be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<MachineStorage>,
}

/// A machine's free space and its level. `availableBytes` and `totalBytes` are rounded down to a
/// multiple of 64 MiB; `level` comes from the exact reading: `low` below `lowBytes`, `critical` below
/// `criticalBytes`, each kept until the space is 10% past its threshold. At `critical` the machine
/// refuses new worktrees, automation runs, agent-started sessions and uploads with `unavailable`,
/// reason `storage_full`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineStorage {
    pub level: StorageLevel,
    pub available_bytes: u64,
    pub total_bytes: u64,
    pub low_bytes: u64,
    pub critical_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum StorageLevel {
    Ok,
    Low,
    Critical,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum BackendState {
    Running,
    #[serde(other)]
    Unknown,
}

/// Running work per kind, and their sum. Each kind counts the larger of its live work and the work
/// its store records as running. `kinds` holds every kind with running work by its name; it is
/// absent when nothing runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunningWork {
    pub total: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kinds: BTreeMap<String, u32>,
}

/// `backend.permissions.get`: whether this machine's system lets the daemon read every protected
/// folder. Reading never asks the system anything that could show a prompt.
pub struct BackendPermissionsGet;

impl Method for BackendPermissionsGet {
    const NAME: &'static str = "backend.permissions.get";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NoParams;
    type Result = PermissionsReport;
}

/// `backend.permissions`: the report of `backend.permissions.get`, read again on each subscribe,
/// since nothing tells the daemon when the user turns Full Disk Access on or off.
pub struct BackendPermissionsTopic;

impl Topic for BackendPermissionsTopic {
    const NAME: &'static str = "backend.permissions";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NoParams;
    type Snapshot = PermissionsReport;
    type Event = PermissionsReport;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PermissionsReport {
    /// As `backend.describe` spells it.
    pub platform: Platform,
    /// The absolute path of the running daemon's executable; on macOS it is inside the
    /// `Minicode.app` that the grants belong to.
    pub executable: String,
    /// Whether the daemon has Full Disk Access; macOS only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_disk_access: Option<FullDiskAccess>,
    /// The name System Settings lists the daemon under, which holds its Full Disk Access: its app
    /// bundle's name, `Minicode` when signed as the desktop app and `Minicode Host` when signed
    /// ad hoc (D281). Absent when it runs as a bare executable, listed by its file name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listed_as: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FullDiskAccess {
    On,
    Off,
    /// The daemon couldn't tell.
    #[serde(other)]
    Unknown,
}

/// `backend.reserveUpdate`: keeps new work out while an update installs, unless work runs or an
/// update is already reserved; both decline with a `reason`. Socket-only and never forwarded.
pub struct BackendReserveUpdate;

impl Method for BackendReserveUpdate {
    const NAME: &'static str = "backend.reserveUpdate";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = ReserveUpdateParams;
    type Result = ReserveUpdateResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReserveUpdateParams {
    /// The build the update installs: 64 lowercase hex digits.
    #[schemars(pattern(r"^[0-9a-f]{64}$"))]
    pub build_id: String,
}

/// `{reserved: true}`, or `{reserved: false, reason, running, holders}` with the work counted when
/// it declined and each live piece of it by kind and label (D297).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReserveUpdateResult {
    pub reserved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<ReserveDeclined>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<RunningWork>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holders: Vec<WorkHolder>,
}

/// One piece of running work an update waits for: its kind and the label it was admitted with,
/// such as a session's or a terminal's id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkHolder {
    pub kind: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReserveDeclined {
    RunningWork,
    AlreadyReserved,
    #[serde(other)]
    Unknown,
}

/// `backend.releaseUpdate`: drops the reservation, so new work starts again. Releasing none
/// succeeds too. Socket-only and never forwarded.
pub struct BackendReleaseUpdate;

impl Method for BackendReleaseUpdate {
    const NAME: &'static str = "backend.releaseUpdate";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = NoParams;
    type Result = ReleaseUpdateResult;
}

/// Always `{released: true}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReleaseUpdateResult {
    pub released: bool,
}

/// `client.document.get`: a JSON document clients share by key, such as `workspace.snapshot`.
pub struct ClientDocumentGet;

impl Method for ClientDocumentGet {
    const NAME: &'static str = "client.document.get";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = ClientDocumentKey;
    type Result = ClientDocument;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClientDocumentKey {
    #[schemars(length(min = 1))]
    pub key: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// A document and when it was last written. A key nobody wrote has `value: null` and no
/// `updatedAt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClientDocument {
    pub key: String,
    pub value: Value,
    /// Milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
}

/// `client.document.set`: replaces a whole document and answers it as stored. A document of any
/// key is at most 2,000,000 bytes of JSON (`limit_exceeded`, `client_document_bytes`), and
/// `workspace.snapshot` must be a JSON object (`bad_request`, reason `not_an_object`); a refused
/// write leaves the stored document as it was. With `ifAbsent`, an existing document is returned
/// unchanged without publishing a topic event.
pub struct ClientDocumentSet;

impl Method for ClientDocumentSet {
    const NAME: &'static str = "client.document.set";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = ClientDocumentSetParams;
    type Result = ClientDocument;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClientDocumentSetParams {
    #[schemars(length(min = 1))]
    pub key: String,
    pub value: Value,
    #[serde(default, skip_serializing_if = "is_false")]
    pub if_absent: bool,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `client.document.update`: sets one entry of an object document, or deletes it when `value` is
/// `null`, and answers the whole document as stored. Two clients that edit different entries
/// never overwrite each other. A document that doesn't exist starts as `{}`; one that isn't an
/// object fails `bad_request`, reason `not_an_object`. `workspace.snapshot`'s size rule applies to
/// the result.
pub struct ClientDocumentUpdate;

impl Method for ClientDocumentUpdate {
    const NAME: &'static str = "client.document.update";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = ClientDocumentUpdateParams;
    type Result = ClientDocument;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClientDocumentUpdateParams {
    #[schemars(length(min = 1))]
    pub key: String,
    pub entry: String,
    /// The entry's new value; `null` deletes it.
    pub value: Value,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `client.document`: one document, whole, again on each change.
pub struct ClientDocumentTopic;

impl Topic for ClientDocumentTopic {
    const NAME: &'static str = "client.document";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = ClientDocumentKey;
    type Snapshot = ClientDocument;
    type Event = ClientDocument;
}

/// `client.focus`: a desktop reports that `window` has focus. Client requests for the focused
/// desktop go to the desktop that reported last. Any other kind of client is declined with reason
/// `not_desktop`.
pub struct ClientFocus;

impl Method for ClientFocus {
    const NAME: &'static str = "client.focus";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = ClientFocusParams;
    type Result = ClientFocusResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClientFocusParams {
    pub window: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClientFocusResult {
    pub focused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<FocusDeclined>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FocusDeclined {
    NotDesktop,
    #[serde(other)]
    Unknown,
}

/// `client.requests`: the requests the daemon puts to the subscribing client (D80), whole, again
/// on each change. A request stays until its client answers it with `client.respond` or it
/// expires; it survives a disconnect and shows again when the same client id reconnects.
pub struct ClientRequestsTopic;

impl Topic for ClientRequestsTopic {
    const NAME: &'static str = "client.requests";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = NoParams;
    type Snapshot = PendingClientRequests;
    type Event = PendingClientRequests;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PendingClientRequests {
    /// Oldest first.
    pub requests: Vec<PendingClientRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingClientRequest {
    pub request_id: String,
    /// A name of the schema's `clientRequests` table, which gives `params` and the result.
    pub kind: String,
    pub params: Value,
    /// Milliseconds since the Unix epoch after which the request fails `timeout`.
    pub expires_at: i64,
}

/// `client.respond`: answers one request of the caller's `client.requests`, with the kind's result
/// or an error. A request that isn't the caller's, was answered, or expired fails `not_found`,
/// reason `unknown_request`; a result that doesn't fit the kind fails `bad_request`, reason
/// `invalid_result`, and the request stays open.
pub struct ClientRespond;

impl Method for ClientRespond {
    const NAME: &'static str = "client.respond";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = ClientRespondParams;
    type Result = ClientRespondResult;
}

/// The request's id, and either its `result` or an `error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClientRespondParams {
    pub request_id: String,
    #[serde(flatten)]
    pub reply: ClientReply,
}

/// `result` or `error`, as the request's kind defines them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ClientReply {
    Result(Value),
    Error(BackendError),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClientRespondResult {}

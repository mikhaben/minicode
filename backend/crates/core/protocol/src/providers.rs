//! Harness CLIs on this machine: which binary runs each harness and its version, whether a newer
//! release is out, and running a CLI's own updater (`MC/host/modules/harness-updates/
//! {index.ts:12-71,service.ts}`, `MC/host/modules/sessions/child-backend.ts:142-153`). Each acts
//! on this machine's CLIs, so none is forwarded to another environment. A `provider` this daemon
//! doesn't know fails `bad_request` with reason `unknown_harness`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::common::HarnessId;
use super::traits::{Attrs, Method};

/// `providers.inspect`: the binary that runs `provider` and the version it reports. Without
/// `binaryPath` the binary is the one sessions run: the `providers.binaryPaths` choice, else the
/// one found on the login `PATH`. A blank `binaryPath` asks for the one found on `PATH` whatever
/// the setting says, and a path asks about that file without saving it. A path that fails its
/// checks (absolute, named as the harness, executable, an `x.y.z` version that for Claude and
/// Codex names the harness, Pi's own marker or RPC help) fails `bad_request` with reason
/// `harness_binary_invalid`, or `limit_exceeded` (`probe_output_bytes`) when it prints too much;
/// a harness found nowhere fails `unavailable` with `harness_not_installed`. A binary that runs
/// but reports no version answers with `error` instead of `version`.
pub struct ProvidersInspect;

impl Method for ProvidersInspect {
    const NAME: &'static str = "providers.inspect";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProvidersInspectParams;
    type Result = ProviderBinary;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersInspectParams {
    pub provider: HarnessId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
}

/// A harness binary and what its `--version` said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderBinary {
    /// The absolute path that runs.
    pub path: String,
    /// The `--version` output, trimmed, when it names an `x.y.z` version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Why there is no version: the probe failed, or its output names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The folder the CLI keeps its login, settings and history in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_folder: Option<String>,
}

/// `providers.setDataFolder`: sets the data folder of Claude, Codex or Pi, `null` back to the
/// CLI's own. Refused `conflict` `folder_in_use`, naming the count, while a process the daemon
/// started uses the current folder, and `accounts_recovering` while an interrupted account
/// operation is unsettled; a new folder must pass `providers.inspectFolder`. OpenCode's folder
/// can't be set (`folder_fixed`).
pub struct ProvidersSetDataFolder;

impl Method for ProvidersSetDataFolder {
    const NAME: &'static str = "providers.setDataFolder";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProvidersSetDataFolderParams;
    type Result = ProviderDataFolder;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersSetDataFolderParams {
    pub harness: HarnessId,
    /// Absolute or `~/…`, 1 to 4096 characters; `null` for the CLI's own folder.
    pub path: Option<String>,
}

/// A CLI's data folder now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderDataFolder {
    pub path: String,
    /// Nothing moves the CLI off its own default folder.
    pub native: bool,
}

/// `providers.inspectFolder`: whether `path` looks like `harness`'s data folder, without saving
/// anything: the marker files found in it, or why it isn't one.
pub struct ProvidersInspectFolder;

impl Method for ProvidersInspectFolder {
    const NAME: &'static str = "providers.inspectFolder";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProvidersInspectFolderParams;
    type Result = FolderInspection;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProvidersInspectFolderParams {
    pub harness: HarnessId,
    pub path: String,
}

/// What a folder holds: `path` normalized, the CLI's marker files `found` in it, and `error` when
/// it can't be the CLI's folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FolderInspection {
    pub path: String,
    pub found: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<FolderProblem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FolderProblem {
    NotFound,
    NotADirectory,
    NoMarkers,
    #[serde(other)]
    Unknown,
}

/// `providers.update.check`: whether this caller runs the launch's update check. The first caller
/// gets `claimed: true`; every later one gets `false` until the last desktop client detaches, so
/// windows of one app launch check once between them.
pub struct ProvidersUpdateCheck;

impl Method for ProvidersUpdateCheck {
    const NAME: &'static str = "providers.update.check";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProvidersUpdateCheckParams;
    type Result = UpdateClaim;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProvidersUpdateCheckParams {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateClaim {
    pub claimed: bool,
}

/// `providers.update.latest`: the newest release of `provider`'s CLI, its npm package's `latest`
/// version. Fails `unavailable` with reason `registry_unavailable` when the registry can't be
/// asked, doesn't answer within 10 s or names no version.
pub struct ProvidersUpdateLatest;

impl Method for ProvidersUpdateLatest {
    const NAME: &'static str = "providers.update.latest";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = ProviderParams;
    type Result = LatestVersion;
}

/// Names one harness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderParams {
    pub provider: HarnessId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LatestVersion {
    pub version: String,
}

/// `providers.update.run`: runs `provider`'s own updater (`claude update`, `codex update`,
/// `opencode upgrade`, `pi update --self`) on the binary `providers.inspect` reports without a
/// `binaryPath`, never one looked up by name, and answers with that binary inspected again once
/// the updater exits 0. It is admitted at once and answers when the updater ends, so later
/// commands on the connection don't wait for it. The same `commandId` joins the update still
/// running, and afterwards answers its result again for the daemon's lifetime. Fails
/// `unavailable` with reason `update_failed` and the last line the updater printed (stderr first,
/// else stdout, else "Update failed") when it exits otherwise, which a retry runs again; and
/// `timeout` with reason `update_timed_out`, `uncertain`, when it runs past 300 s
/// (`update_ms=300000`) and is stopped. A harness that isn't installed fails as
/// `providers.inspect` does.
pub struct ProvidersUpdateRun;

impl Method for ProvidersUpdateRun {
    const NAME: &'static str = "providers.update.run";
    const ATTRS: Attrs = Attrs::COMMAND;
    type Params = ProviderParams;
    type Result = ProviderBinary;
}

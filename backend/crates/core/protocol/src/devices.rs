//! Remote and local simulator device leases and actions (`minicode-cli devices`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::common::AppId;
use super::traits::{Attrs, Method};

/// `devices.list`: list available simulators on this machine or on another connected machine.
pub struct DevicesList;

impl Method for DevicesList {
    const NAME: &'static str = "devices.list";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = DeviceListParams;
    type Result = DeviceListResult;
}

/// `devices.open`: acquire an exclusive handle to an existing simulator (never creates one).
pub struct DevicesOpen;

impl Method for DevicesOpen {
    const NAME: &'static str = "devices.open";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = DeviceOpenParams;
    type Result = DeviceOpenResult;
}

/// `devices.action`: run one checked UI, screenshot, tree or install action on an open device.
pub struct DevicesAction;

impl Method for DevicesAction {
    const NAME: &'static str = "devices.action";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = DeviceActionParams;
    type Result = DeviceActionResult;
}

/// `devices.close`: release an open simulator handle (shuts it down only if `open` booted it).
pub struct DevicesClose;

impl Method for DevicesClose {
    const NAME: &'static str = "devices.close";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = DeviceCloseParams;
    type Result = DeviceCloseResult;
}

/// `devices.active`: list currently open simulator handles on this machine and connected runners.
pub struct DevicesActive;

impl Method for DevicesActive {
    const NAME: &'static str = "devices.active";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = DeviceActiveParams;
    type Result = DeviceActiveResult;
}

/// `devices.runner.list`: bridge-only simulator listing on a remote runner.
pub struct DevicesRunnerList;

impl Method for DevicesRunnerList {
    const NAME: &'static str = "devices.runner.list";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = DeviceRunnerListParams;
    type Result = DeviceListResult;
}

/// `devices.runner.open`: bridge-only exclusive simulator open on a remote runner.
pub struct DevicesRunnerOpen;

impl Method for DevicesRunnerOpen {
    const NAME: &'static str = "devices.runner.open";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = DeviceRunnerOpenParams;
    type Result = DeviceOpenResult;
}

/// `devices.runner.action`: bridge-only action on an open simulator handle on a remote runner.
pub struct DevicesRunnerAction;

impl Method for DevicesRunnerAction {
    const NAME: &'static str = "devices.runner.action";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = DeviceRunnerActionParams;
    type Result = DeviceActionResult;
}

/// `devices.runner.close`: bridge-only release of an open simulator handle on a remote runner.
pub struct DevicesRunnerClose;

impl Method for DevicesRunnerClose {
    const NAME: &'static str = "devices.runner.close";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = DeviceRunnerCloseParams;
    type Result = DeviceCloseResult;
}

/// `devices.runner.active`: bridge-only active simulator status on a remote runner.
pub struct DevicesRunnerActive;

impl Method for DevicesRunnerActive {
    const NAME: &'static str = "devices.runner.active";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = DeviceActiveParams;
    type Result = DeviceActiveResult;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub udid: String,
    pub name: String,
    pub runtime: String,
    pub state: String,
    pub booted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLeaseInfo {
    pub handle: String,
    pub udid: String,
    pub name: String,
    pub runtime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_name: Option<String>,
    pub session_id: String,
    pub booted_by_us: bool,
    pub opened_at: i64,
    pub last_activity_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceListResult {
    pub devices: Vec<DeviceInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<DeviceLeaseInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceOpenParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub udid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceOpenResult {
    pub device: String,
    pub info: DeviceLeaseInfo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DeviceActionKind {
    Screenshot,
    Tap {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y: Option<f64>,
    },
    Press {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y: Option<f64>,
        #[serde(rename = "holdMs")]
        hold_ms: u64,
    },
    Type {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        text: String,
    },
    Swipe {
        #[serde(rename = "fromX")]
        from_x: f64,
        #[serde(rename = "fromY")]
        from_y: f64,
        #[serde(rename = "toX")]
        to_x: f64,
        #[serde(rename = "toY")]
        to_y: f64,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "durationMs"
        )]
        duration_ms: Option<u64>,
    },
    Tree,
    Install {
        #[serde(rename = "jobId")]
        job_id: String,
        path: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "appBundleId"
        )]
        app_bundle_id: Option<String>,
    },
    Launch {
        #[serde(rename = "appBundleId")]
        app_bundle_id: String,
        #[serde(default)]
        relaunch: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceActionParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub device: String,
    pub action: DeviceActionKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceActionResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub png_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCloseParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub device: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCloseResult {
    pub closed: bool,
    pub shut_down: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceActiveParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceActiveResult {
    pub devices: Vec<DeviceLeaseInfo>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRunnerListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRunnerOpenParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub origin_env: String,
    pub session_id: String,
    pub udid: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRunnerActionParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub origin_env: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub device: String,
    pub action: DeviceActionKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRunnerCloseParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub origin_env: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub device: String,
}

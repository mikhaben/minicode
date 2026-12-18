//! `auth.ticket`: the single-use credential the webview presents on the loopback port (root §3.2).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::AppId;
use super::backend::NoParams;
use super::traits::{Attrs, Method, Topic, TopicKind};

/// Mints a ticket for one webview upgrade. Socket-only: a process that can reach the socket hands
/// the ticket to the webview.
pub struct AuthTicket;

impl Method for AuthTicket {
    const NAME: &'static str = "auth.ticket";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = AuthTicketParams;
    type Result = WebviewTicket;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AuthTicketParams {}

/// The webview offers it as `Sec-WebSocket-Protocol: minicode.1, ticket.<ticket>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WebviewTicket {
    /// 32 random bytes in base64url without padding. Redeemable once.
    pub ticket: String,
    /// Milliseconds since the Unix epoch after which the ticket is refused.
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairRequest {
    pub code: String,
    pub device: DeviceInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub name: String,
    pub kind: DeviceKind,
    /// The app the device's connections act for, kept with the device (D323).
    pub app: AppId,
    /// The device's own stable key: pairing again with it replaces the device it paired before and
    /// continues its history. 22 to 64 of `A-Z a-z 0-9 _ -`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The device's icon id, as `auth.devices.update` takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// When the device last changed its name or icon, in milliseconds since the Unix epoch
    /// (D252); the pairing time when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    Desktop,
    Mobile,
    Web,
    #[serde(other)]
    Unknown,
}

impl DeviceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Mobile => "mobile",
            Self::Web => "web",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairResponse {
    pub device_id: String,
    pub device_token: String,
    pub environment_id: String,
    /// The machine's identity, as `backend.describe` has it, so the device names it at once.
    pub host_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

pub struct AuthPairingCreate;

impl Method for AuthPairingCreate {
    const NAME: &'static str = "auth.pairing.create";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = PairingCreateParams;
    type Result = PairingCreated;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PairingCreateParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailscale: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PairingCreated {
    pub code: String,
    pub expires_at: i64,
    pub link: String,
    /// `link` as a QR code; absent when it doesn't fit one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qr: Option<PairingQr>,
}

/// A QR code's modules: `size` rows of `size` characters, `1` dark and `0` light, row after row
/// from the top left, without the quiet zone, which a client draws (4 modules each side).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PairingQr {
    pub size: u16,
    pub modules: String,
}

pub struct AuthDevicesList;

impl Method for AuthDevicesList {
    const NAME: &'static str = "auth.devices.list";
    const ATTRS: Attrs = Attrs::SOCKET_LOCAL;
    type Params = NoParams;
    type Result = DevicesListed;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DevicesListed {
    pub devices: Vec<DeviceView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    pub device_id: String,
    pub name: String,
    pub kind: DeviceKind,
    /// The app the device's connections act for.
    pub app: AppId,
    pub created_at: i64,
    pub last_seen_at: i64,
    /// The icon id `auth.devices.update` picked for the device; absent until one is set, when
    /// clients show their default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// When the device expires unless it is seen again: 90 days after `lastSeenAt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    /// Its pairing history, newest first, at most 50 events; one history per device key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<DeviceEvent>,
    /// A connection the device authenticated is open.
    #[serde(default, skip_serializing_if = "is_false")]
    pub online: bool,
    /// The app version of the device's latest `hello`; absent when it named none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    /// Where the app of the device's latest `hello` was built from; absent when it named none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_stamp: Option<crate::frames::BuildStamp>,
    /// The protocol generation of the device's latest `hello`, refused or not. One that differs
    /// from this daemon's means the device can't connect until one side updates (D383).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_protocol: Option<u32>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One event of a device's pairing history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceEvent {
    pub event: DeviceEventKind,
    /// Who disconnected it: the device itself, or this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<DeviceActor>,
    /// Milliseconds since the Unix epoch.
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DeviceEventKind {
    Paired,
    Disconnected,
    Expired,
    #[serde(other)]
    Unknown,
}

impl DeviceEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Paired => "paired",
            Self::Disconnected => "disconnected",
            Self::Expired => "expired",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw {
            "paired" => Self::Paired,
            "disconnected" => Self::Disconnected,
            "expired" => Self::Expired,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DeviceActor {
    Machine,
    Device,
    #[serde(other)]
    Unknown,
}

impl DeviceActor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Machine => "machine",
            Self::Device => "device",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw {
            "machine" => Self::Machine,
            "device" => Self::Device,
            _ => Self::Unknown,
        }
    }
}

/// `auth.devices`: the paired devices as `auth.devices.list` has them, again after each pairing,
/// update, disconnect or expiry, and when a device's first connection opens or its last one
/// closes.
pub struct AuthDevicesTopic;

impl Topic for AuthDevicesTopic {
    const NAME: &'static str = "auth.devices";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = NoParams;
    type Snapshot = DevicesListed;
    type Event = DevicesListed;
}

pub struct AuthDevicesRevoke;

impl Method for AuthDevicesRevoke {
    const NAME: &'static str = "auth.devices.revoke";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = DeviceRevokeParams;
    type Result = NoParams;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRevokeParams {
    pub device_id: String,
}

/// `auth.devices.update`: renames a paired device or picks its icon; a field the call leaves out
/// stays as it is, and a call needs at least one (`bad_request`, reason `nothing_to_update`).
/// A device connection may change only its own device (`forbidden`, reason `other_device`); the
/// machine's own connections may change any. The change is stamped with the machine's time, and
/// the device adopts it when it next connects (D252). A name is trimmed and fails `bad_request` with
/// reason `invalid_device_name` when blank or holding a control character, and
/// `limit_exceeded` (reason `invalid_device_name`, `device_name_chars`) past 64 characters. An
/// icon is 1 to 32 of `a-z 0-9 -`, else `bad_request` with reason `invalid_icon`. An unknown
/// device fails `not_found` with reason `unknown_device`. Answers the name and icon now saved.
pub struct AuthDevicesUpdate;

impl Method for AuthDevicesUpdate {
    const NAME: &'static str = "auth.devices.update";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = DeviceUpdateParams;
    type Result = DeviceIdentity;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceUpdateParams {
    pub device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// A paired device's name and icon; the icon is absent until one is set. `updatedAt` is when
/// either last changed, in milliseconds since the Unix epoch, and the newer of two wins (D252).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceIdentity {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub updated_at: i64,
}

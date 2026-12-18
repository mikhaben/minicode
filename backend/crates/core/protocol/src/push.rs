//! Phone alerts (`docs/plans/2026-10-06-rust-backend.md`, D361): each phone registers its Expo push
//! token on every machine it pairs with, and the machine tells Expo when a session finishes or
//! needs the user. `push.status` never carries a token. The machine's own switch is the
//! `notifications.push` setting.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::backend::NoParams;
use super::common::AppId;
use super::traits::{Attrs, Method};

/// The reason of the refusal of a caller that isn't a paired phone.
pub const PUSH_PHONE_ONLY: &str = "push_phone_only";

/// What alerts a phone (D362). A missing field means on, so a build that doesn't send them gets
/// every alert.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PushAlerts {
    /// An approval or a question waits on the user.
    pub attention: bool,
    /// A session's turn finished or failed.
    pub finished: bool,
    /// A session an automation launched finished or failed.
    pub automations: bool,
}

impl Default for PushAlerts {
    fn default() -> PushAlerts {
        PushAlerts {
            attention: true,
            finished: true,
            automations: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PushRegisterParams {
    /// `ExponentPushToken[...]` or `ExpoPushToken[...]`, at most 256 bytes.
    pub token: String,
    #[serde(default)]
    pub alerts: PushAlerts,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PushRegistration {}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PushStatusParams {
    /// The app the call acts for; absent, the connection's own, and every app for a connection
    /// with none (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// One phone registered on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PushPhone {
    pub device_id: String,
    pub name: String,
    pub app: AppId,
    /// When it last registered, in milliseconds since the Unix epoch.
    pub updated_at: i64,
    #[serde(default)]
    pub alerts: PushAlerts,
    /// The error code of Expo's last refusal to alert it; absent once an alert went through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PushStatusResult {
    pub phones: Vec<PushPhone>,
}

/// `push.register {token, alerts?}`: this phone's token for its app on this machine and what alerts
/// it, replacing what it had. A caller that isn't a paired phone is refused `forbidden` with [`PUSH_PHONE_ONLY`].
pub struct PushRegister;

impl Method for PushRegister {
    const NAME: &'static str = "push.register";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = PushRegisterParams;
    type Result = PushRegistration;
}

/// `push.unregister {}`: this phone gets no more alerts from this machine. A caller that isn't a
/// paired phone is refused as `push.register` refuses it.
pub struct PushUnregister;

impl Method for PushUnregister {
    const NAME: &'static str = "push.unregister";
    const ATTRS: Attrs = Attrs::LOCAL;
    type Params = NoParams;
    type Result = PushRegistration;
}

/// `push.status {app?}`: the phones registered on this machine.
pub struct PushStatus;

impl Method for PushStatus {
    const NAME: &'static str = "push.status";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = PushStatusParams;
    type Result = PushStatusResult;
}

//! Text frames: one JSON object per WebSocket text message, tagged by `t`, fields in camelCase
//! (root §3.3). Decoders ignore unknown fields (D63).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::auth::DeviceIdentity;
use super::common::{AppId, ClientKind, Namespace};
use minicode_kernel::error::BackendError;

fn empty_params() -> Value {
    serde_json::json!({})
}

/// A frame the client sends. The first one is always `hello`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "t", rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum ClientFrame {
    Hello(Hello),
    Req {
        id: u64,
        method: String,
        #[serde(default = "empty_params")]
        params: Value,
        /// Required by `command` methods, which replay the stored result for a repeated id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command_id: Option<String>,
        /// The environment that runs it; absent means this daemon's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        env: Option<String>,
        /// The digest of the result the client holds, or the empty string to ask for one; only
        /// `backend.describe` and `models.list` served here read it (`value-unchanged-v1`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        have: Option<String>,
    },
    /// Cancels the request `id` while it is still in flight.
    Cancel {
        id: u64,
    },
    Sub {
        id: u64,
        topic: String,
        params: Value,
        /// Resume from this cursor; the server answers with a delta or a snapshot, its choice.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        env: Option<String>,
        /// The digest of the value the client holds, or the empty string to ask for one; only a
        /// `value` topic served here reads it (`value-unchanged-v1`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        have: Option<String>,
    },
    Unsub {
        id: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    /// The protocol generation the client speaks.
    pub protocol: u32,
    pub client: HelloClient,
    /// An agent's per-turn grant (D237); the connection is then limited to `agent.call`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<String>,
    /// Client opt-ins such as `binary`. The server sends no frame kind, encoding or topic shape
    /// the client didn't opt into (D82).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dial: Option<Dial>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Dial {
    pub attempt: u32,
    pub waited_ms: u64,
}

/// Who is connecting. `id` names the client across its reconnects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HelloClient {
    pub id: String,
    pub kind: ClientKind,
    pub name: String,
    /// The app the client is; required of desktop, web and mobile clients (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    /// A paired device's own name and icon. A connection its device token opened keeps the
    /// newer of this and the machine's record, and `welcome.device` answers the one kept (D252).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceIdentity>,
    /// The app's release version. A connection its device token opened records this, `stamp` and
    /// `protocol` on the device, also when it is refused for its generation (D383).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Where the app was built from; none outside a git checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<BuildStamp>,
}

/// A frame the server sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "t", rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum ServerFrame {
    Welcome(Welcome),
    /// The answer to request `id`: `ok` with the result, or `err`.
    Res {
        id: u64,
        #[serde(flatten)]
        outcome: Outcome,
        /// The result's digest, for a request that sent `have`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        digest: Option<String>,
        /// The result's digest equals the request's `have`: `ok` is null, and the client keeps
        /// the result it holds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unchanged: Option<bool>,
    },
    /// The first item of subscription `id`.
    Snap {
        id: u64,
        data: Value,
        cursor: String,
        /// The data's digest, for a subscription that sent `have`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        digest: Option<String>,
        /// The data's digest equals the subscription's `have`: `data` is null, and the client
        /// keeps the value it holds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unchanged: Option<bool>,
    },
    Evt {
        id: u64,
        data: Value,
        cursor: String,
        /// The data's digest, for a subscription that sent `have`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        digest: Option<String>,
    },
    /// Subscription `id` ended; it may be resumed from `resumeCursor`.
    End {
        id: u64,
        reason: EndReason,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume_cursor: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<BackendError>,
    },
    /// One piece of a server frame too large for one message.
    Part(Part),
    /// Sent before the server closes the connection.
    Bye {
        reason: ByeReason,
        message: String,
        /// The protocol generations the server speaks.
        supported: Vec<u32>,
    },
}

impl ServerFrame {
    /// The `res` of request `id`, without `digest` or `unchanged`.
    pub fn res(id: u64, outcome: Outcome) -> ServerFrame {
        ServerFrame::Res {
            id,
            outcome,
            digest: None,
            unchanged: None,
        }
    }

    /// The `snap` of subscription `id`, without `digest` or `unchanged`.
    pub fn snap(id: u64, data: Value, cursor: String) -> ServerFrame {
        ServerFrame::Snap {
            id,
            data,
            cursor,
            digest: None,
            unchanged: None,
        }
    }

    /// An `evt` of subscription `id`, without `digest`.
    pub fn evt(id: u64, data: Value, cursor: String) -> ServerFrame {
        ServerFrame::Evt {
            id,
            data,
            cursor,
            digest: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Welcome {
    pub protocol: u32,
    /// New on every start of the daemon.
    pub boot_id: String,
    /// Stable for the daemon's data dir; requests and subscriptions name it in `env`.
    pub environment_id: String,
    pub namespace: Namespace,
    pub build: String,
    /// Every registered method, sorted.
    pub methods: Vec<String>,
    /// Every registered topic, sorted.
    pub topics: Vec<String>,
    pub capabilities: Vec<String>,
    /// The paired device's name and icon as this machine keeps them, for a connection its device
    /// token opened (D252).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceIdentity>,
    /// The daemon's id for this connection in its log, unique within `bootId` (D254).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    /// The release version of the daemon's payload; a development run has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Where the daemon's payload was built from; none for a development run or a payload built
    /// outside a git checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<BuildStamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan: Option<Box<LanRoute>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LanRoute {
    pub host: String,
    pub port: u16,
    pub cert_sha256: String,
}

/// A build's commit: its committer time in Unix seconds, its hash, and whether the tree it was
/// built from had uncommitted changes to tracked files. Builds of one release version are
/// ordered by `committedAt`; `dirty` is for display only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildStamp {
    pub committed_at: i64,
    pub commit: String,
    pub dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Ok(Value),
    Err(BackendError),
}

/// One of `count` pieces of the serialized frame `of`. Without `id` the pieces come back to back.
/// A connection that opted into [`super::GATEWAY_STREAM`] gets `id`, the request or subscription
/// the frame belongs to, and pieces of frames with other ids may come between them; a whole `res`
/// or `end` for that id drops a frame not yet complete (D208).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    pub of: u64,
    pub index: u32,
    pub count: u32,
    pub chunk: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    Unsubscribed,
    NotFound,
    Forbidden,
    /// The subscriber fell more than its queue budget behind.
    Overflow,
    /// The cursor can't be resumed: a stream offset no longer retained, or another boot's cursor.
    Gap,
    EnvironmentOffline,
    LimitExceeded,
    Failed,
    Shutdown,
    #[serde(other)]
    Unknown,
}

impl EndReason {
    /// The reason as the wire spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            EndReason::Unsubscribed => "unsubscribed",
            EndReason::NotFound => "not_found",
            EndReason::Forbidden => "forbidden",
            EndReason::Overflow => "overflow",
            EndReason::Gap => "gap",
            EndReason::EnvironmentOffline => "environment_offline",
            EndReason::LimitExceeded => "limit_exceeded",
            EndReason::Failed => "failed",
            EndReason::Shutdown => "shutdown",
            EndReason::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ByeReason {
    ProtocolMismatch,
    /// Any other frame before `hello`, invalid client identity fields, or a hello over its size
    /// limit. Retrying the same hello can't succeed.
    HelloRequired,
    /// No `hello` arrived within the daemon's hello timeout, as when the client was suspended
    /// right after the upgrade. A client may connect again at once.
    HelloTimeout,
    DuplicateHello,
    DuplicateClient,
    /// Another connection of the same principal took over this client id (CH6).
    Replaced,
    InvalidFrame,
    LimitExceeded,
    /// `hello.grant` was refused: no agent turn holds it, it came over the webview's port, or an
    /// agent client brought none (D237).
    GrantRefused,
    Shutdown,
    /// The owner revoked this connection's device token. Re-pair before connecting again.
    Revoked,
    /// No inbound frame, a ping's pong included, for 30 s, and either no application data is
    /// waiting or the socket accepted no outbound byte for 30 s (CH8's two-signal rule).
    /// A client may connect again at once.
    Unresponsive,
    #[serde(other)]
    Unknown,
}

impl ByeReason {
    /// The reason as the wire spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            ByeReason::ProtocolMismatch => "protocol_mismatch",
            ByeReason::HelloRequired => "hello_required",
            ByeReason::HelloTimeout => "hello_timeout",
            ByeReason::DuplicateHello => "duplicate_hello",
            ByeReason::DuplicateClient => "duplicate_client",
            ByeReason::Replaced => "replaced",
            ByeReason::InvalidFrame => "invalid_frame",
            ByeReason::LimitExceeded => "limit_exceeded",
            ByeReason::GrantRefused => "grant_refused",
            ByeReason::Shutdown => "shutdown",
            ByeReason::Revoked => "revoked",
            ByeReason::Unresponsive => "unresponsive",
            ByeReason::Unknown => "unknown",
        }
    }
}

/// The `protocol` of a `hello` frame, read before the rest of it, so a hello of another
/// generation, whose other fields may differ, still gets `bye protocol_mismatch`. `None` when
/// `text` isn't a hello with an integer `protocol`.
pub fn hello_protocol(text: &str) -> Option<u32> {
    #[derive(Deserialize)]
    struct Probe {
        t: String,
        protocol: u32,
    }
    serde_json::from_str::<Probe>(text)
        .ok()
        .filter(|probe| probe.t == "hello")
        .map(|probe| probe.protocol)
}

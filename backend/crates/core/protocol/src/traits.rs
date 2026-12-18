//! Marker types name each method, topic and client request with its wire types and attributes.
//! The schema export and the module registry read the same constants (D92).

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use minicode_kernel::error::BackendError;

/// A type that crosses the wire: it serializes, deserializes and has a JSON Schema.
pub trait Wire: Serialize + DeserializeOwned + JsonSchema + Send + 'static {}

impl<T: Serialize + DeserializeOwned + JsonSchema + Send + 'static> Wire for T {}

/// Who may call a method or open a topic, and how a call is admitted (root §3.2, §3.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Attrs {
    /// Callable by the webview over the ticketed loopback port.
    pub webview: bool,
    /// Forwardable by the gateway to a remote environment.
    pub remote: bool,
    /// Takes `commandId` and is admitted in arrival order on its connection (D53, D87, D97).
    pub command: bool,
}

impl Attrs {
    /// Callable by the webview and forwardable to a remote environment.
    pub const SHARED: Self = Self {
        webview: true,
        remote: true,
        command: false,
    };

    /// Callable by the webview, never forwarded.
    pub const LOCAL: Self = Self {
        webview: true,
        remote: false,
        command: false,
    };

    /// A forwardable webview command, admitted in connection order with a command id.
    pub const COMMAND: Self = Self {
        webview: true,
        remote: true,
        command: true,
    };

    /// A webview command that is never forwarded.
    pub const LOCAL_COMMAND: Self = Self {
        webview: true,
        remote: false,
        command: true,
    };

    /// Only callable by a process on the socket, never forwarded.
    pub const SOCKET_LOCAL: Self = Self {
        webview: false,
        remote: false,
        command: false,
    };
}

/// How a topic's items relate to each other (root §3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TopicKind {
    /// Each item is the whole new value.
    Value,
    /// A snapshot, then the changes since the last cursor.
    Delta,
    /// Offset-addressed output.
    Stream,
}

/// A request a client sends in a `req` frame.
pub trait Method: 'static {
    const NAME: &'static str;
    const ATTRS: Attrs;
    type Params: Wire;
    type Result: Wire;
}

/// A subscription a client opens with a `sub` frame.
pub trait Topic: 'static {
    const NAME: &'static str;
    const KIND: TopicKind;
    const ATTRS: Attrs;
    type Params: Wire;
    type Snapshot: Wire;
    type Event: Wire;
}

/// A request the server puts to a client through the `client.requests` topic (D80).
pub trait ClientRequestKind: 'static {
    const NAME: &'static str;
    type Params: Wire;
    type Result: Wire;

    /// Refuses a result that decodes but doesn't answer the request it was put with, with the
    /// kind's own typed error; `client.respond` then fails with it and the request stays pending
    /// (D205). Every result that decodes fits by default.
    fn validate_result(_params: &Self::Params, _result: &Self::Result) -> Result<(), BackendError> {
        Ok(())
    }
}
